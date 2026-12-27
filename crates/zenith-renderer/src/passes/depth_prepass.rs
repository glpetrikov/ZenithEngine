//! `zenith.depth_prepass`: draws the depth of the opaque and masked meshes
//! first, and with it the thin G-buffer: `normal`, `velocity`, `entity_id` and
//! `gloss`.
//!
//! The pass that shades the meshes (`zenith.opaque`) is linked to the depth
//! and draws only the front-most pixel of each, so a pixel is lit once. An
//! output that no node reads is not made: a graph pays for the parts of the
//! G-buffer it uses.
//!
//! - `normal` (`Rgb10a2Unorm`): the normal of the surface in view space, in an
//!   octahedron in the first two channels, the roughness in the third.
//! - `velocity` (`Rg16Float`): how far the pixel moved since the last frame, in
//!   0..1 units of the picture.
//! - `entity_id` (`Rg16Uint`, which multisamples where a 32 bit format does
//!   not): the number of the entity plus 1 in two halves of 16 bits (read as
//!   one little-endian number it is the number), 0 where there is none.
//! - `gloss` (`Rgb10a2Unorm`): like `normal`, but with the normal map and the
//!   roughness of the textures: for `zenith.reflections`.
//!
//! The G-buffer is made with the samples of the MSAA setting, like the depth.

use bevy_ecs::entity::Entity;
use zenith_error::{ZResult, ZenithError};

use super::{
	inputs::{CameraData, MeshesData},
	scene::draw_batch,
};
use crate::{
	assets::AssetId,
	cache::{GpuCache, GpuMesh, LayoutId, PipelineId, PipelineKey, PosedMesh},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind, TextureDesc, pass::data,
	},
	prepare::{CameraUniform, Fade, InstanceData},
	shaders,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The normal and the roughness.
pub const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb10a2Unorm;
pub const VELOCITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
pub const ENTITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;

/// The fragment entries of `depth_prepass.wesl`, by which targets are made.
const ENTRIES: [&str; 16] = [
	"fs_0", "fs_1", "fs_2", "fs_3", "fs_4", "fs_5", "fs_6", "fs_7", "fs_8", "fs_9", "fs_10", "fs_11", "fs_12", "fs_13",
	"fs_14", "fs_15",
];
/// The outputs that are only made when they are read, in the order of the
/// targets.
const LAZY: [(&str, wgpu::TextureFormat); 4] = [
	("normal", NORMAL_FORMAT),
	("velocity", VELOCITY_FORMAT),
	("entity_id", ENTITY_FORMAT),
	("gloss", NORMAL_FORMAT),
];

/// How [`PrepassItems`] are drawn.
pub(super) struct PrepassDraw {
	/// The layout of group 0.
	pub layout: LayoutId,
	/// The fragment entry of `depth_prepass.wesl`.
	pub entry: &'static str,
	pub targets: Vec<Option<wgpu::ColorTargetState>>,
	pub depth_stencil: Option<wgpu::DepthStencilState>,
	pub samples: u32,
	/// The entry says how the pixels moved.
	pub moves: bool,
}

struct DrawItem {
	pipeline: PipelineId,
	/// The place of the batch in the list.
	batch: usize,
	mesh: AssetId,
	/// The part of the mesh ([`GpuMesh::part`]).
	submeshes: std::ops::Range<u32>,
	/// See [`MeshBatch::posed`](crate::prepare::MeshBatch).
	posed: Option<Entity>,
	material: AssetId,
	instances: std::ops::Range<u32>,
}

/// The meshes of a list, drawn with `depth_prepass.wesl`.
#[derive(Default)]
pub(super) struct PrepassItems(Vec<DrawItem>);

impl PrepassItems {
	pub(super) fn clear(&mut self) {
		self.0.clear();
	}

	pub(super) const fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Finds the pipelines of `meshes`.
	pub(super) fn prepare(&mut self, ctx: &mut PrepareContext<'_>, meshes: &MeshesData, draw: &PrepassDraw) {
		self.0.clear();
		let Some(shader) = ctx.cache.named_shader(shaders::DEPTH_PREPASS) else {
			return;
		};
		// A model whose pose changes says where its vertices were the frame
		// before, which only the velocity asks for. One whose pose stays moves
		// as a whole, like all the others.
		let material_layout = ctx.cache.material_layout();
		for (index, batch) in meshes.list.batches.iter().enumerate() {
			let Some(material) = ctx.cache.material(batch.material) else {
				continue;
			};
			if ctx.cache.mesh(batch.mesh).is_none() {
				continue;
			}
			let double_sided = material.double_sided;
			let posed = draw.moves
				&& batch
					.posed
					.and_then(|entity| ctx.cache.posed(entity))
					.is_some_and(PosedMesh::is_moving);
			let mut conditions = Vec::new();
			if posed {
				conditions.push(("posed", true));
			}
			if batch.fade != Fade::Whole {
				conditions.push(("fade", true));
			}
			let shader = if conditions.is_empty() {
				shader
			} else {
				let Some(shader) = ctx.cache.named_shader_with(shaders::DEPTH_PREPASS, &conditions) else {
					continue;
				};
				shader
			};
			let vertex_buffers = if posed {
				vec![GpuMesh::SHAPE_LAYOUT, InstanceData::LAYOUT, PosedMesh::BEFORE_LAYOUT]
			} else {
				vec![GpuMesh::LAYOUT, InstanceData::LAYOUT]
			};
			let key = PipelineKey {
				layouts: vec![draw.layout, material_layout],
				vertex_buffers,
				fragment_entry: Some(draw.entry),
				targets: draw.targets.clone(),
				depth_stencil: draw.depth_stencil.clone(),
				primitive: wgpu::PrimitiveState {
					cull_mode: (!double_sided).then_some(wgpu::Face::Back),
					..wgpu::PrimitiveState::default()
				},
				multisample: wgpu::MultisampleState {
					count: draw.samples,
					..wgpu::MultisampleState::default()
				},
				..PipelineKey::new(shader, DEPTH_FORMAT)
			};
			let pipeline = ctx.cache.pipeline(&key);
			self.0.push(DrawItem {
				pipeline,
				batch: index,
				mesh: batch.mesh,
				submeshes: batch.submeshes.clone(),
				posed: batch.posed,
				material: batch.material,
				instances: batch.instances.clone(),
			});
		}
	}

	/// Records them. Group 0 is set.
	pub(super) fn draw(&self, cache: &GpuCache, pass: &mut wgpu::RenderPass<'_>, meshes: &MeshesData) {
		let Some(instances) = meshes.instances.as_ref() else {
			return;
		};
		for item in &self.0 {
			let (Some(pipeline), Some(mesh), Some(material)) = (
				cache.get_pipeline(item.pipeline),
				cache.mesh(item.mesh),
				cache.material(item.material),
			) else {
				continue;
			};
			pass.set_pipeline(pipeline);
			pass.set_bind_group(1, &material.bind_group, &[]);
			cache.bind_mesh(pass, mesh, item.posed);
			if let Some(posed) = item.posed.and_then(|entity| cache.posed(entity)) {
				// Nothing reads it but the shader of the poses.
				pass.set_vertex_buffer(2, posed.before.slice(..));
			}
			draw_batch(
				pass,
				mesh.drawn(&item.submeshes),
				instances,
				item.batch,
				&item.instances,
				meshes.indirect.as_ref(),
			);
		}
	}
}

#[derive(Default)]
pub struct DepthPrepass {
	camera_layout: Option<LayoutId>,
	group: Option<wgpu::BindGroup>,
	items: PrepassItems,
	/// Which of [`LAZY`] are made.
	bound: [bool; 4],
}

impl RenderPass for DepthPrepass {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.depth_prepass", "Depth Pre-pass", PassCategory::Geometry)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			.output(OutputDesc::create(
				"depth",
				SlotKind::Depth,
				TextureDesc::DEPTH.with_msaa(),
			))
			.output(OutputDesc::create(
				"normal",
				SlotKind::Color,
				TextureDesc::view(NORMAL_FORMAT).with_msaa().with_lazy(),
			))
			.output(OutputDesc::create(
				"velocity",
				SlotKind::Color,
				TextureDesc::view(VELOCITY_FORMAT).with_msaa().with_lazy(),
			))
			.output(OutputDesc::create(
				"entity_id",
				SlotKind::Color,
				TextureDesc::view(ENTITY_FORMAT).with_msaa().with_lazy(),
			))
			.output(OutputDesc::create(
				"gloss",
				SlotKind::Color,
				TextureDesc::view(NORMAL_FORMAT).with_msaa().with_lazy(),
			))
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.camera_layout = Some(ctx.cache.layout(&[wgpu::BindGroupLayoutEntry {
			binding: 0,
			visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
			ty: wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size_of::<CameraUniform>() as u64),
			},
			count: None,
		}]));
		if ctx.cache.named_shader(shaders::DEPTH_PREPASS).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DEPTH_PREPASS)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.items.clear();
		self.group = None;
		let (Some(meshes), Some(camera), Some(layout_id)) = (
			ctx.data::<MeshesData>("meshes").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			self.camera_layout,
		) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Skip;
		};
		let Some(samples) = ctx.texture_samples("depth") else {
			return PassAction::Skip;
		};
		self.bound = LAZY.map(|(slot, _)| ctx.texture(slot).is_some());
		let mut targets = Vec::new();
		let mut entry = 0;
		for (bit, (bound, (_, format))) in self.bound.into_iter().zip(LAZY).enumerate() {
			if bound {
				targets.push(Some(format.into()));
				entry |= 1 << bit;
			}
		}
		let entry = ENTRIES[entry];
		self.group = Some(ctx.bind_group(
			&layout,
			&[wgpu::BindGroupEntry {
				binding: 0,
				resource: camera.buffer.as_entire_binding(),
			}],
		));
		self.items.prepare(
			ctx,
			&meshes,
			&PrepassDraw {
				layout: layout_id,
				entry,
				targets,
				depth_stencil: Some(wgpu::DepthStencilState {
					format: DEPTH_FORMAT,
					depth_write_enabled: Some(true),
					depth_compare: Some(crate::depth::COMPARE_STRICT),
					stencil: wgpu::StencilState::default(),
					bias: wgpu::DepthBiasState::default(),
				}),
				samples,
				moves: self.bound[1],
			},
		);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let meshes = ctx.data::<MeshesData>("meshes");
		let clear = wgpu::Color::TRANSPARENT;
		let mut colors: Vec<(&str, wgpu::Color)> = Vec::new();
		for (bound, slot) in self.bound.into_iter().zip(LAZY.map(|(slot, _)| slot)) {
			if bound {
				colors.push((slot, clear));
			}
		}
		let mut pass = ctx
			.begin_render_pass("depth pre-pass", &colors, Some("depth"))
			.ok_or_else(|| ZenithError::Other("the depth pre-pass: a texture is not bound".into()))?;
		let (Some(group), Some(meshes)) = (&self.group, meshes) else {
			return Ok(());
		};
		pass.set_bind_group(0, group, &[]);
		self.items.draw(cache, &mut pass, meshes);
		Ok(())
	}
}
