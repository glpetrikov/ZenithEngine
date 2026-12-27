//! `zenith.outline`: a frame around the entities in [`Outlined`], after the
//! tone mapping.
//!
//! The selected models are drawn once more into a mask with no depth test, so
//! the frame goes around all of a thing, also where something stands in front
//! of it; `depth` (after `zenith.resolve`, one sample a pixel) tells which
//! parts are seen, and around the others the frame is weaker (`hidden`). Then a
//! pixel of `color`, which goes through, gets the color of the frame where it
//! is not a selected entity itself and one is within `width` pixels: the frame
//! is outside the object and does not cover it.
//!
//! The width is in pixels of a screen at 100 percent: it is multiplied by
//! [`DisplayScale`], which the host sets. The mask has the size of `depth`,
//! which may be scaled (the setting `render_scale`), and the radius is scaled
//! with it. With nothing selected the node does nothing, and only the part of
//! the picture around the selected models is looked at.

use bevy_ecs::entity::Entity;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::{editor::box_corners, fullscreen::Scratch, inputs::CameraData, scene::draw_batch};
use crate::{
	assets::AssetId,
	cache::{GpuMesh, LayoutId, PipelineId, PipelineKey},
	extract::ExtractedMeshes,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind,
	},
	pick::Outlined,
	prepare::{CameraUniform, DrawLists, InstanceData, PreparedViews, draw_lists::Standing},
	shaders,
	targets::DisplayScale,
};

/// `#ff8a00`, as sRGB.
const DEFAULT_COLOR: [f32; 4] = [1.0, 138.0 / 255.0, 0.0, 1.0];
const DEFAULT_WIDTH: f32 = 3.0;
const DEFAULT_HIDDEN: f32 = 0.35;
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The widest frame in texels of the mask: every pixel near a selected thing
/// looks at a square of twice this a side.
const MAX_RADIUS: f32 = 32.0;

/// `Params` of `outline.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Params {
	color: [f32; 4],
	viewport: [f32; 4],
	mask: [f32; 4],
}

/// What a view keeps.
#[derive(Default)]
struct ViewState {
	params: Option<wgpu::Buffer>,
	mask: Scratch,
}

/// A selected model in the mask.
struct DrawItem {
	pipeline: PipelineId,
	mesh: AssetId,
	submeshes: std::ops::Range<u32>,
	/// See [`MeshBatch::posed`](crate::prepare::MeshBatch).
	posed: Option<Entity>,
	material: AssetId,
	instance: u32,
}

/// sRGB to linear, for a target that encodes what is written.
fn linear(value: f32) -> f32 {
	if value <= 0.04045 {
		value / 12.92
	} else {
		((value + 0.055) / 1.055).powf(2.4)
	}
}

/// The part of a viewport (x, y, width, height in pixels) that `corners` (in
/// clip space) cover, with `margin` pixels around it. All of it when one is
/// behind the camera, `None` when they are all outside.
#[allow(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::cast_precision_loss
)]
fn covered(corners: impl IntoIterator<Item = glam::Vec4>, viewport: [u32; 4], margin: f32) -> Option<[u32; 4]> {
	let [x, y, width, height] = viewport;
	let size = glam::Vec2::new(width as f32, height as f32);
	let (mut low, mut high) = (glam::Vec2::INFINITY, glam::Vec2::NEG_INFINITY);
	for corner in corners {
		if corner.w <= 1e-4 {
			return Some(viewport);
		}
		let ndc = glam::Vec2::new(corner.x, -corner.y) / corner.w;
		let pixel = (ndc * 0.5 + 0.5) * size;
		low = low.min(pixel);
		high = high.max(pixel);
	}
	let low = (low - margin).floor().clamp(glam::Vec2::ZERO, size);
	let high = (high + margin).ceil().clamp(glam::Vec2::ZERO, size);
	let area = high - low;
	(area.x >= 1.0 && area.y >= 1.0).then(|| [x + low.x as u32, y + low.y as u32, area.x as u32, area.y as u32])
}

pub struct SelectionOutline {
	color: [f32; 4],
	width: f32,
	hidden: f32,
	mask_layout: Option<LayoutId>,
	layout: Option<LayoutId>,
	pipeline: Option<PipelineId>,
	mask_group: Option<wgpu::BindGroup>,
	group: Option<wgpu::BindGroup>,
	mask: Option<wgpu::TextureView>,
	instances: Option<wgpu::Buffer>,
	items: Vec<DrawItem>,
	/// The part of the target the frame can be in.
	area: [u32; 4],
}

impl Default for SelectionOutline {
	fn default() -> Self {
		Self {
			color: DEFAULT_COLOR,
			width: DEFAULT_WIDTH,
			hidden: DEFAULT_HIDDEN,
			mask_layout: None,
			layout: None,
			pipeline: None,
			mask_group: None,
			group: None,
			mask: None,
			instances: None,
			items: Vec::new(),
			area: [0; 4],
		}
	}
}

impl SelectionOutline {
	/// The selected models as instances, and their corners in clip space.
	fn collect(
		&mut self,
		ctx: &mut PrepareContext<'_>,
		mask_layout: LayoutId,
		shader: crate::cache::ShaderId,
	) -> (Vec<InstanceData>, Vec<glam::Vec4>) {
		let mut instances = Vec::new();
		let mut corners = Vec::new();
		let (Some(outlined), Some(meshes), Some(view)) = (
			ctx.world.get_resource::<Outlined>(),
			ctx.world.get_resource::<ExtractedMeshes>(),
			ctx.world
				.get_resource::<PreparedViews>()
				.and_then(|views| views.get(ctx.view.key)),
		) else {
			return (instances, corners);
		};
		let view_proj = Mat4::from_cols_array_2d(&view.uniform.view_proj);
		let material_layout = ctx.cache.material_layout();
		for model in meshes.0.iter().filter(|mesh| outlined.0.contains(&mesh.entity)) {
			let Some(mesh) = ctx.cache.mesh(model.mesh) else {
				continue;
			};
			let place = Standing {
				position: model.position,
				linear: model.linear,
			};
			let matrix = view_proj * InstanceData::model_matrix(place, view.position);
			let posed = ctx.cache.posed(model.entity);
			let bounds = posed.map_or(mesh.bounds, |posed| posed.bounds);
			let posed = posed.map(|_| model.entity);
			let (min, max) = (Vec3::from(bounds.0), Vec3::from(bounds.1));
			let level = ctx
				.world
				.get_resource::<DrawLists>()
				.map_or(0, |lists| lists.level(ctx.view.key, model.entity));
			let parts: Vec<_> = mesh
				.parts
				.iter()
				.filter(|part| part.levels.contains(&level))
				.map(|part| {
					let runs = mesh.by_material(part, |submesh| model.material_of(submesh));
					(part.origin, runs)
				})
				.collect();
			corners.extend(box_corners(min, max).map(|corner| matrix * corner.extend(1.0)));
			let key = |double_sided: bool| PipelineKey {
				layouts: vec![mask_layout, material_layout],
				vertex_buffers: vec![GpuMesh::LAYOUT, InstanceData::LAYOUT],
				targets: vec![Some(wgpu::ColorTargetState {
					format: MASK_FORMAT,
					blend: Some(wgpu::BlendState {
						color: wgpu::BlendComponent {
							src_factor: wgpu::BlendFactor::One,
							dst_factor: wgpu::BlendFactor::One,
							operation: wgpu::BlendOperation::Max,
						},
						alpha: wgpu::BlendComponent::REPLACE,
					}),
					write_mask: wgpu::ColorWrites::ALL,
				})],
				primitive: wgpu::PrimitiveState {
					cull_mode: (!double_sided).then_some(wgpu::Face::Back),
					..wgpu::PrimitiveState::default()
				},
				..PipelineKey::new(shader, MASK_FORMAT)
			};
			for (origin, runs) in parts {
				for (material, submeshes) in runs {
					let Some(double_sided) = ctx.cache.material(material).map(|material| material.double_sided) else {
						continue;
					};
					self.items.push(DrawItem {
						pipeline: ctx.cache.pipeline(&key(double_sided)),
						mesh: model.mesh,
						submeshes,
						posed,
						material,
						instance: u32::try_from(instances.len()).unwrap_or(u32::MAX),
					});
				}
				instances.push(InstanceData::of(
					model.entity,
					place.part(origin),
					view.position,
					None,
					view.position,
				));
			}
		}
		(instances, corners)
	}

	/// Draws the selected models into the mask.
	fn draw_mask(&self, ctx: &mut ExecContext<'_>) {
		let cache = ctx.cache;
		let (Some(view), Some(group), Some(instances)) = (&self.mask, &self.mask_group, &self.instances) else {
			return;
		};
		let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("outline mask"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations {
					load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
					store: wgpu::StoreOp::Store,
				},
			})],
			depth_stencil_attachment: None,
			occlusion_query_set: None,
			timestamp_writes: None,
			multiview_mask: None,
		});
		pass.set_bind_group(0, group, &[]);
		for item in &self.items {
			let (Some(pipeline), Some(mesh), Some(material)) = (
				cache.get_pipeline(item.pipeline),
				cache.mesh(item.mesh),
				cache.material(item.material),
			) else {
				continue;
			};
			pass.set_pipeline(pipeline);
			pass.set_bind_group(1, &material.bind_group, &[]);
			cache.bind_mesh(&mut pass, mesh, item.posed);
			let range = item.instance..item.instance + 1;
			draw_batch(&mut pass, mesh.drawn(&item.submeshes), instances, 0, &range, None);
		}
	}
}

impl RenderPass for SelectionOutline {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.outline", "Outline", PassCategory::Post)
			.input(InputDesc::read("depth", SlotKind::Depth).optional())
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
			.param(ParamDesc::color("color", DEFAULT_COLOR).tooltip("The color of the frame (sRGB)"))
			.param(
				ParamDesc::float("width", DEFAULT_WIDTH)
					.range(0.5, 32.0)
					.tooltip("The width of the frame in pixels of a screen at 100 percent"),
			)
			.param(
				ParamDesc::float("hidden", DEFAULT_HIDDEN)
					.range(0.0, 1.0)
					.tooltip("How strong the frame is around what is behind something else (0: not drawn)"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.color = params.vec4("color").unwrap_or(DEFAULT_COLOR);
		self.width = params.float("width").unwrap_or(DEFAULT_WIDTH).clamp(0.5, 32.0);
		self.hidden = params.float("hidden").unwrap_or(DEFAULT_HIDDEN).clamp(0.0, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty,
			count: None,
		};
		let uniform = |size: usize| wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(size as u64),
		};
		let texture = |sample_type| wgpu::BindingType::Texture {
			sample_type,
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: false,
		};
		self.mask_layout = Some(ctx.cache.layout(&[
			entry(
				0,
				wgpu::ShaderStages::VERTEX_FRAGMENT,
				uniform(size_of::<CameraUniform>()),
			),
			entry(1, wgpu::ShaderStages::FRAGMENT, texture(wgpu::TextureSampleType::Depth)),
		]));
		self.layout = Some(ctx.cache.layout(&[
			entry(0, wgpu::ShaderStages::FRAGMENT, uniform(size_of::<Params>())),
			entry(
				1,
				wgpu::ShaderStages::FRAGMENT,
				texture(wgpu::TextureSampleType::Float { filterable: false }),
			),
		]));
		for name in [shaders::OUTLINE, shaders::OUTLINE_MASK] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes of a picture are far below 2^24
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.items.clear();
		self.pipeline = None;
		// Nothing selected: nothing is recorded, nothing is made.
		if ctx
			.world
			.get_resource::<Outlined>()
			.is_none_or(|outlined| outlined.0.is_empty())
		{
			return PassAction::Skip;
		}
		// The parts that are seen are found from one depth a pixel.
		if ctx.texture_samples("depth") != Some(1) {
			return PassAction::Skip;
		}
		let (Some(mask_layout_id), Some(layout_id), Some(mask_shader), Some(shader)) = (
			self.mask_layout,
			self.layout,
			ctx.cache.named_shader(shaders::OUTLINE_MASK),
			ctx.cache.named_shader(shaders::OUTLINE),
		) else {
			return PassAction::Skip;
		};
		let (Some(depth), Some(size), Some(camera), Some(mask_layout), Some(layout)) = (
			ctx.texture("depth").cloned(),
			ctx.texture_size("depth"),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.cache.get_layout(mask_layout_id).cloned(),
			ctx.cache.get_layout(layout_id).cloned(),
		) else {
			return PassAction::Skip;
		};
		let display = ctx
			.world
			.get_resource::<DisplayScale>()
			.map_or(1.0, |scale| scale.0.clamp(0.25, 8.0));
		let width = self.width * display;
		let viewport = ctx.view.viewport_pixels();
		let (instances, corners) = self.collect(ctx, mask_layout_id, mask_shader);
		if instances.is_empty() {
			return PassAction::Skip;
		}
		let Some(area) = covered(corners, viewport, width + 2.0) else {
			return PassAction::Skip;
		};
		self.area = area;

		let viewport = viewport.map(|side| side as f32);
		// The mask may be bigger or smaller than the view: the radius is in
		// pixels of the target.
		let radius = (width * size.0 as f32 / viewport[2].max(1.0)).min(MAX_RADIUS);
		let format = ctx.view.target_format;
		let [r, g, b, a] = self.color;
		let params = Params {
			color: if format.is_srgb() {
				[linear(r), linear(g), linear(b), a]
			} else {
				self.color
			},
			viewport,
			mask: [size.0 as f32, size.1 as f32, radius, self.hidden],
		};
		let device = ctx.device;
		let queue = ctx.queue;
		self.instances = Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Outlined"),
			contents: bytemuck::cast_slice(&instances),
			usage: wgpu::BufferUsages::VERTEX,
		}));
		let state = ctx.view_state::<ViewState>();
		let mask = state.mask.view(device, MASK_FORMAT, size);
		let params_buffer = state
			.params
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Outline"),
					size: size_of::<Params>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		queue.write_buffer(&params_buffer, 0, bytemuck::bytes_of(&params));
		self.mask_group = Some(ctx.bind_group(
			&mask_layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: camera.buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&depth),
				},
			],
		));
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: params_buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&mask),
				},
			],
		));
		self.mask = Some(mask);
		let key = PipelineKey {
			layouts: vec![layout_id],
			targets: vec![Some(wgpu::ColorTargetState {
				format,
				blend: Some(wgpu::BlendState::ALPHA_BLENDING),
				write_mask: wgpu::ColorWrites::ALL,
			})],
			..PipelineKey::new(shader, format)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.draw_mask(ctx);
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass("outline", &[("color", wgpu::Color::BLACK)], None)
			.ok_or_else(|| ZenithError::Other("outline: the target is not bound".into()))?;
		let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) else {
			return Ok(());
		};
		let [x, y, width, height] = self.area;
		pass.set_scissor_rect(x, y, width, height);
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.draw(0..3, 0..1);
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use glam::Vec4;

	use super::*;

	const VIEW: [u32; 4] = [10, 20, 100, 50];

	#[test]
	fn the_part_around_a_model_has_a_margin_and_stays_in_the_view() {
		let middle = [Vec4::new(-0.1, -0.2, 0.5, 1.0), Vec4::new(0.1, 0.2, 0.5, 1.0)];
		assert_eq!(covered(middle, VIEW, 2.0), Some([10 + 43, 20 + 18, 14, 14]));
		let wide = [Vec4::new(-3.0, -3.0, 0.5, 1.0), Vec4::new(3.0, 3.0, 0.5, 1.0)];
		assert_eq!(covered(wide, VIEW, 2.0), Some(VIEW));
	}

	#[test]
	fn nothing_is_covered_outside_the_view_and_all_of_it_behind_the_camera() {
		let aside = [Vec4::new(2.0, 0.0, 0.5, 1.0), Vec4::new(3.0, 0.1, 0.5, 1.0)];
		assert_eq!(covered(aside, VIEW, 2.0), None);
		let around = [Vec4::new(0.0, 0.0, 0.5, 1.0), Vec4::new(0.0, 0.0, 0.5, -1.0)];
		assert_eq!(covered(around, VIEW, 2.0), Some(VIEW));
	}
}
