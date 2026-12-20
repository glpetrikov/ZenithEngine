//! `zenith.outline`: a frame around the entities in [`Outlined`], after the
//! tone mapping.
//!
//! It reads `entity_id` (after `zenith.resolve`, one sample a pixel) and draws
//! into `color`, which goes through. A pixel gets the color of the frame where
//! it is not a selected entity itself and a selected one is within `width`
//! pixels: the frame is outside the object and does not cover it. The width is
//! in pixels of the target; the picture of ids may be scaled (the setting
//! `render_scale`), and the radius is scaled with it. With nothing selected
//! the node does nothing.

use bytemuck::{Pod, Zeroable};
use zenith_error::{ZResult, ZenithError};

use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind,
	},
	pick::Outlined,
	shaders,
};

/// `#ff8a00`, as sRGB.
const DEFAULT_COLOR: [f32; 4] = [1.0, 138.0 / 255.0, 0.0, 1.0];

/// `Params` of `outline.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Params {
	color: [f32; 4],
	viewport: [f32; 4],
	texture: [f32; 4],
	counts: [u32; 4],
}

/// What a view keeps: its buffers.
#[derive(Default)]
struct ViewBuffers {
	params: Option<wgpu::Buffer>,
	ids: Option<(wgpu::Buffer, u64)>,
}

/// sRGB to linear, for a target that encodes what is written.
fn linear(value: f32) -> f32 {
	if value <= 0.04045 {
		value / 12.92
	} else {
		((value + 0.055) / 1.055).powf(2.4)
	}
}

pub struct SelectionOutline {
	color: [f32; 4],
	width: f32,
	layout: Option<LayoutId>,
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
}

impl Default for SelectionOutline {
	fn default() -> Self {
		Self {
			color: DEFAULT_COLOR,
			width: 2.0,
			layout: None,
			pipeline: None,
			group: None,
		}
	}
}

impl RenderPass for SelectionOutline {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.outline", "Outline", PassCategory::Post)
			.input(InputDesc::read("entity_id", SlotKind::Color).optional())
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
			.param(ParamDesc::color("color", DEFAULT_COLOR).tooltip("The color of the frame (sRGB)"))
			.param(
				ParamDesc::float("width", 2.0)
					.range(0.5, 32.0)
					.tooltip("The width of the frame in pixels of the target"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.color = params.vec4("color").unwrap_or(DEFAULT_COLOR);
		self.width = params.float("width").unwrap_or(2.0).clamp(0.5, 32.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty,
			count: None,
		};
		self.layout = Some(ctx.cache.layout(&[
			entry(
				0,
				wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
				},
			),
			entry(
				1,
				wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Uint,
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
			),
			entry(
				2,
				wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Storage { read_only: true },
					has_dynamic_offset: false,
					min_binding_size: wgpu::BufferSize::new(4),
				},
			),
		]));
		if ctx.cache.named_shader(shaders::OUTLINE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::OUTLINE)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes of a picture are far below 2^24
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pipeline = None;
		self.group = None;
		// Nothing selected: nothing is recorded, nothing is made.
		let mut ids: Vec<u32> = ctx.world.get_resource::<Outlined>().map_or_else(Vec::new, |outlined| {
			outlined.0.iter().map(|entity| entity.index_u32() + 1).collect()
		});
		if ids.is_empty() {
			return PassAction::Skip;
		}
		ids.sort_unstable();
		ids.dedup();
		let (Some(layout_id), Some(shader), Some(entity), Some((tex_w, tex_h))) = (
			self.layout,
			ctx.cache.named_shader(shaders::OUTLINE),
			ctx.texture("entity_id").cloned(),
			ctx.texture_size("entity_id"),
		) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Skip;
		};
		let [x, y, width, height] = ctx.view.viewport_pixels();
		// The picture may be bigger or smaller than the view: the radius is in
		// pixels of the target.
		let scale = tex_w as f32 / width.max(1) as f32;
		let format = ctx.view.target_format;
		let color = if format.is_srgb() {
			[
				linear(self.color[0]),
				linear(self.color[1]),
				linear(self.color[2]),
				self.color[3],
			]
		} else {
			self.color
		};
		let params = Params {
			color,
			viewport: [x as f32, y as f32, width as f32, height as f32],
			texture: [tex_w as f32, tex_h as f32, self.width * scale, 0.0],
			counts: [u32::try_from(ids.len()).unwrap_or(u32::MAX), 0, 0, 0],
		};
		let device = ctx.device;
		let queue = ctx.queue;
		let needed = ids.len() as u64 * 4;
		let state = ctx.view_state::<ViewBuffers>();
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
		let ids_buffer = match &state.ids {
			Some((buffer, size)) if *size >= needed => buffer.clone(),
			_ => {
				let size = needed.next_power_of_two().max(64);
				let buffer = device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Outlined"),
					size,
					usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				});
				state.ids = Some((buffer.clone(), size));
				buffer
			}
		};
		queue.write_buffer(&params_buffer, 0, bytemuck::bytes_of(&params));
		queue.write_buffer(&ids_buffer, 0, bytemuck::cast_slice(&ids));
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: params_buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&entity),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: ids_buffer.as_entire_binding(),
				},
			],
		));
		let key = PipelineKey {
			layouts: vec![layout_id],
			..PipelineKey::new(shader, format)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass("outline", &[("color", wgpu::Color::BLACK)], None)
			.ok_or_else(|| ZenithError::Other("outline: the target is not bound".into()))?;
		let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) else {
			return Ok(());
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.draw(0..3, 0..1);
		Ok(())
	}
}
