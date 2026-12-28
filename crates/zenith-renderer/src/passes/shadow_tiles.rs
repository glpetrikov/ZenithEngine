//! What the passes that draw shadow maps share.
//!
//! A map is cut into squares, one
//! for each view of a light (a cascade of the sun, a spot light, a side of a
//! point light), and [`Casters`] draws the meshes into them.

use bevy_ecs::entity::Entity;
use glam::{Mat4, Vec3};
use zenith_error::{ZResult, ZenithError};

use super::inputs::MeshesData;
use crate::{
	assets::{AssetId, json::BlendMode},
	cache::{GpuMaterial, GpuMesh, LayoutId, PipelineId, PipelineKey},
	graph::{ExecContext, InitContext, PrepareContext},
	prepare::{Fade, InstanceData, culling::Frustum},
	shaders,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A square of a shadow map, as the shaders read it (`ShadowTile` of
/// `common.wesl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShadowTile {
	/// The space relative to the camera to the clip space of the square.
	pub view_proj: [[f32; 4]; 4],
	/// The corner of the square in the map and its size, in 0..1.
	pub rect: [f32; 4],
	/// What it holds depends on the light, see `common.wesl`.
	pub params: [f32; 4],
}

/// A square to draw.
#[derive(Clone, Copy, Debug)]
pub struct CasterView {
	pub view_proj: Mat4,
	/// The corner and the side, in texels.
	pub at: [u32; 2],
	pub side: u32,
	/// The light is far away: what is in front of the near plane still casts a
	/// shadow, from the plane.
	pub directional: bool,
	/// The place and the range of the light: what is farther casts nothing.
	pub reach: Option<(Vec3, f32)>,
}

/// `Light` of `shadow.wesl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CasterUniform {
	view_proj: [[f32; 4]; 4],
	/// x: 1 for a directional light; the way to it, or the place of a lamp.
	params: [f32; 4],
}

/// What a view keeps between frames: the buffer of its matrices, and the one
/// the shaders read the squares from (for the pass that has one).
#[derive(Default)]
pub struct TileBuffers {
	matrices: Option<wgpu::Buffer>,
	pub tiles: Option<wgpu::Buffer>,
}

/// `buffer`, made again if it is too small for `size` bytes.
pub fn grown(
	buffer: &mut Option<wgpu::Buffer>,
	device: &wgpu::Device,
	label: &str,
	size: u64,
	usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
	match buffer {
		Some(buffer) if buffer.size() >= size => buffer.clone(),
		_ => buffer
			.insert(device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size: size.next_power_of_two(),
				usage: usage | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}))
			.clone(),
	}
}

/// The runs of `instances` whose sphere touches the box of the light, and is in
/// its `reach`. An instance without bounds (a radius below 0) is kept.
pub(super) fn lit_ranges(
	frustum: &Frustum,
	reach: Option<(Vec3, f32)>,
	spheres: &[[f32; 4]],
	instances: &std::ops::Range<u32>,
) -> Vec<std::ops::Range<u32>> {
	let mut ranges = Vec::new();
	let mut start = None;
	for index in instances.clone() {
		let lit = spheres.get(index as usize).is_none_or(|&[x, y, z, radius]| {
			let center = Vec3::new(x, y, z);
			radius < 0.0
				|| (reach.is_none_or(|(light, range)| light.distance(center) <= range + radius)
					&& frustum.intersects_box(center, Vec3::splat(radius)))
		});
		match (lit, start) {
			(true, None) => start = Some(index),
			(false, Some(from)) => {
				ranges.push(from..index);
				start = None;
			}
			_ => {}
		}
	}
	if let Some(from) = start {
		ranges.push(from..instances.end);
	}
	ranges
}

struct Item {
	mesh: AssetId,
	/// The part of the mesh ([`GpuMesh::part`]).
	submeshes: std::ops::Range<u32>,
	/// See [`MeshBatch::posed`](crate::prepare::MeshBatch).
	posed: Option<Entity>,
	/// The material, if its texture cuts holes in the mesh.
	masked: Option<AssetId>,
	/// It goes over to another level of detail.
	fades: bool,
	/// Light goes through it: it is of the `glass` slot, and `masked` is its
	/// material.
	glass: bool,
	instances: std::ops::Range<u32>,
}

struct DrawnTile {
	view: CasterView,
	offset: u32,
	items: Vec<Item>,
}

/// Draws the casters of the `meshes` slot into the squares of a shadow map.
#[derive(Default)]
pub struct Casters {
	layout: Option<LayoutId>,
	// The pass of one view is prepared and recorded before the next view's.
	pipeline: Option<PipelineId>,
	/// The one that leaves out the holes of a masked material.
	masked_pipeline: Option<PipelineId>,
	/// The two for what goes over to another level of detail.
	fading: [Option<PipelineId>; 2],
	/// The one for what light goes through.
	glass_pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
	tiles: Vec<DrawnTile>,
}

const fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 1] {
	[wgpu::BindGroupLayoutEntry {
		binding: 0,
		visibility: wgpu::ShaderStages::VERTEX,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: true,
			min_binding_size: wgpu::BufferSize::new(size_of::<CasterUniform>() as u64),
		},
		count: None,
	}]
}

impl Casters {
	/// # Errors
	/// There is no shadow shader.
	pub fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		if ctx.cache.named_shader(shaders::SHADOW).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::SHADOW)));
		}
		Ok(())
	}

	/// Finds the casters of each of `views`, by their light and not by the
	/// camera: a model behind the camera still shades what is seen. Gives how
	/// many instances cast a shadow in at least one of them; `None`: there is
	/// nothing to draw with.
	#[allow(clippy::cast_possible_truncation)] // a few squares of 256 bytes
	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>, views: &[CasterView]) -> Option<u32> {
		self.pipeline = None;
		self.masked_pipeline = None;
		self.fading = [None; 2];
		self.glass_pipeline = None;
		self.group = None;
		self.tiles.clear();
		let meshes = ctx.data::<MeshesData>("meshes").cloned()?;
		let shader = ctx.cache.named_shader(shaders::SHADOW)?;
		let layout_id = self.layout?;
		let layout = ctx.cache.get_layout(layout_id).cloned()?;

		let stride = (size_of::<CasterUniform>() as u32)
			.next_multiple_of(ctx.device.limits().min_uniform_buffer_offset_alignment.max(16));
		let mut bytes = vec![0_u8; stride as usize * views.len().max(1)];
		for (view, bytes) in views.iter().zip(bytes.chunks_mut(stride as usize)) {
			// The depth grows toward a light that is far away.
			let light = view
				.reach
				.map_or_else(|| view.view_proj.row(2).truncate().normalize_or_zero(), |(at, _)| at);
			let uniform = CasterUniform {
				view_proj: view.view_proj.to_cols_array_2d(),
				params: [f32::from(u8::from(view.directional)), light.x, light.y, light.z],
			};
			bytes[..size_of::<CasterUniform>()].copy_from_slice(bytemuck::bytes_of(&uniform));
		}
		let device = ctx.device;
		let buffer = grown(
			&mut ctx.view_state::<TileBuffers>().matrices,
			device,
			"Zenith Shadow",
			bytes.len() as u64,
			wgpu::BufferUsages::UNIFORM,
		);
		ctx.queue.write_buffer(&buffer, 0, &bytes);
		self.group = Some(ctx.bind_group(
			&layout,
			&[wgpu::BindGroupEntry {
				binding: 0,
				resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
					buffer: &buffer,
					offset: 0,
					size: wgpu::BufferSize::new(size_of::<CasterUniform>() as u64),
				}),
			}],
		));
		let key = PipelineKey {
			layouts: vec![layout_id],
			vertex_buffers: vec![GpuMesh::LAYOUT, InstanceData::LAYOUT],
			fragment_entry: None,
			targets: Vec::new(),
			depth_stencil: Some(wgpu::DepthStencilState {
				format: DEPTH_FORMAT,
				depth_write_enabled: Some(true),
				depth_compare: Some(crate::depth::COMPARE_STRICT),
				stencil: wgpu::StencilState::default(),
				bias: wgpu::DepthBiasState {
					constant: -2,
					slope_scale: -2.0,
					clamp: 0.0,
				},
			}),
			..PipelineKey::new(shader, DEPTH_FORMAT)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		let masked_key = PipelineKey {
			vertex_entry: "vs_masked",
			fragment_entry: Some("fs_masked"),
			layouts: vec![layout_id, ctx.cache.material_layout()],
			..key.clone()
		};
		self.masked_pipeline = Some(ctx.cache.pipeline(&masked_key));
		// Glass with a shadow, if there is any.
		let glass = ctx.data::<MeshesData>("glass").cloned().filter(|glass| {
			glass.list.batches.iter().any(|batch| {
				let material = ctx.cache.material(batch.material);
				material.is_some_and(GpuMaterial::is_shading_glass)
			})
		});
		if glass.is_some() {
			self.glass_pipeline = Some(ctx.cache.pipeline(&PipelineKey {
				vertex_entry: "vs_glass",
				fragment_entry: Some("fs_glass"),
				..masked_key.clone()
			}));
		}
		if meshes.list.batches.iter().any(|batch| batch.fade != Fade::Whole) {
			let keys = [
				PipelineKey {
					vertex_entry: "vs_fading",
					fragment_entry: Some("fs_fading"),
					..key
				},
				PipelineKey {
					vertex_entry: "vs_masked_fading",
					fragment_entry: Some("fs_masked_fading"),
					..masked_key
				},
			];
			self.fading = keys.map(|key| Some(ctx.cache.pipeline(&key)));
		}

		let mut cast = vec![false; meshes.spheres.len()];
		for (view, offset) in views.iter().zip((0..).step_by(stride as usize)) {
			let mut frustum = Frustum::from_view_proj(view.view_proj);
			if view.directional {
				frustum = frustum.without_near();
			}
			let mut items = Vec::new();
			for batch in &meshes.list.batches {
				if ctx.cache.mesh(batch.mesh).is_none() {
					continue;
				}
				// A material that is not loaded yet is drawn solid.
				let masked = ctx
					.cache
					.material(batch.material)
					.is_some_and(|material| material.blend == BlendMode::Mask)
					.then_some(batch.material);
				for instances in lit_ranges(&frustum, view.reach, &meshes.spheres, &batch.instances) {
					let range = instances.start as usize..instances.end as usize;
					if let Some(cast) = cast.get_mut(range) {
						cast.fill(true);
					}
					items.push(Item {
						mesh: batch.mesh,
						submeshes: batch.submeshes.clone(),
						posed: batch.posed,
						masked,
						fades: batch.fade != Fade::Whole,
						glass: false,
						instances,
					});
				}
			}
			for (glass, batch) in glass
				.iter()
				.flat_map(|glass| glass.list.batches.iter().map(move |b| (glass, b)))
			{
				let material = ctx.cache.material(batch.material);
				if ctx.cache.mesh(batch.mesh).is_none() || !material.is_some_and(GpuMaterial::is_shading_glass) {
					continue;
				}
				for instances in lit_ranges(&frustum, view.reach, &glass.spheres, &batch.instances) {
					items.push(Item {
						mesh: batch.mesh,
						submeshes: batch.submeshes.clone(),
						posed: batch.posed,
						masked: Some(batch.material),
						fades: false,
						glass: true,
						instances,
					});
				}
			}
			self.tiles.push(DrawnTile {
				view: *view,
				offset,
				items,
			});
		}
		Some(cast.iter().filter(|cast| **cast).count() as u32)
	}

	/// Draws into the depth `slot`.
	///
	/// # Errors
	/// The slot is not bound.
	#[allow(clippy::cast_precision_loss)] // texels
	pub fn exec(&self, ctx: &mut ExecContext<'_>, label: &str, slot: &str) -> ZResult<()> {
		let cache = ctx.cache;
		// The glass is another list of the same instances.
		let instances = ctx
			.data::<MeshesData>("meshes")
			.and_then(|meshes| meshes.instances.as_ref());
		let mut pass = ctx
			.begin_render_pass(label, &[], Some(slot))
			.ok_or_else(|| ZenithError::Other(format!("{label}: the map is not bound")))?;
		let (Some(pipeline), Some(masked_pipeline), Some(group), Some(instances)) = (
			self.pipeline.and_then(|id| cache.get_pipeline(id)),
			self.masked_pipeline.and_then(|id| cache.get_pipeline(id)),
			&self.group,
			instances,
		) else {
			return Ok(());
		};
		// Without holes and with them, and the same for what fades.
		let fading = self.fading.map(|id| id.and_then(|id| cache.get_pipeline(id)));
		let kinds = [
			pipeline,
			masked_pipeline,
			fading[0].unwrap_or(pipeline),
			fading[1].unwrap_or(masked_pipeline),
		];
		let glass = self.glass_pipeline.and_then(|id| cache.get_pipeline(id));
		let mut last = usize::MAX;
		pass.set_vertex_buffer(1, instances.slice(..));
		for tile in &self.tiles {
			let ([x, y], side) = (tile.view.at, tile.view.side);
			pass.set_viewport(x as f32, y as f32, side as f32, side as f32, 0.0, 1.0);
			pass.set_scissor_rect(x, y, side, side);
			pass.set_bind_group(0, group, &[tile.offset]);
			for item in &tile.items {
				let Some(mesh) = cache.mesh(item.mesh) else {
					continue;
				};
				let material = item.masked.and_then(|material| cache.material(material));
				let kind = if item.glass {
					kinds.len()
				} else {
					usize::from(material.is_some()) + 2 * usize::from(item.fades)
				};
				if kind != last {
					let Some(pipeline) = kinds.get(kind).copied().or(glass) else {
						continue;
					};
					last = kind;
					pass.set_pipeline(pipeline);
				}
				if let Some(material) = material {
					pass.set_bind_group(1, &material.bind_group, &[]);
				}
				cache.bind_mesh(&mut pass, mesh, item.posed);
				for submesh in mesh.drawn(&item.submeshes) {
					pass.draw_indexed(submesh.indices.clone(), submesh.base_vertex, item.instances.clone());
				}
			}
		}
		Ok(())
	}
}
