//! `zenith.light_heatmap`: a debug view of the grid of lights.
//!
//! It is drawn over `color`. Each pixel with geometry gets the color of the
//! number of lights its cell holds; see `light_heatmap.wesl`. It is in no graph
//! of the engine: add it after the tone mapping, with `depth` from
//! `zenith.resolve`.

use bytemuck::{Pod, Zeroable};
use zenith_error::{ZResult, ZenithError};

use super::inputs::{CameraData, LightsData};
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind,
	},
	prepare::cluster::{depth_range, grid_fits, slice_scale},
	shaders,
};

const MODES: [&str; 2] = ["heat", "counts"];

/// `Params` of `light_heatmap.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Params {
	viewport: [f32; 4],
	grid: [f32; 4],
	scale: [f32; 4],
}

#[derive(Default)]
struct ViewBuffer(Option<wgpu::Buffer>);

pub struct LightHeatmap {
	full: f32,
	mode: u32,
	layout: Option<LayoutId>,
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
}

impl Default for LightHeatmap {
	fn default() -> Self {
		Self {
			full: 64.0,
			mode: 0,
			layout: None,
			pipeline: None,
			group: None,
		}
	}
}

impl RenderPass for LightHeatmap {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.light_heatmap", "Light Heat Map", PassCategory::Post)
			.input(InputDesc::read("light_grid", SlotKind::Buffer))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
			.param(ParamDesc::enumeration("mode", &MODES, "heat"))
			.param(
				ParamDesc::float("full", 64.0)
					.range(1.0, 65536.0)
					.tooltip("The number of lights in a cell that is drawn red"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.full = params.float("full").unwrap_or(64.0).max(1.0);
		self.mode = u32::from(params.str("mode") == Some("counts"));
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty,
			count: None,
		};
		let buffer = |ty| wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: None,
		};
		let storage = wgpu::BufferBindingType::Storage { read_only: true };
		self.layout = Some(ctx.cache.layout(&[
			entry(0, buffer(wgpu::BufferBindingType::Uniform)),
			entry(1, buffer(wgpu::BufferBindingType::Uniform)),
			entry(2, buffer(storage)),
			entry(3, buffer(storage)),
			entry(
				4,
				wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Depth,
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
			),
		]));
		if ctx.cache.named_shader(shaders::LIGHT_HEATMAP).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::LIGHT_HEATMAP)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes and counts are far below 2^24
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pipeline = None;
		self.group = None;
		let (Some(layout_id), Some(shader), Some(camera), Some(lights), Some(grid), Some(depth), Some(size)) = (
			self.layout,
			ctx.cache.named_shader(shaders::LIGHT_HEATMAP),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.data::<LightsData>("lights").cloned(),
			ctx.buffer("light_grid").cloned(),
			ctx.texture("depth").cloned(),
			ctx.texture_size("depth"),
		) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Skip;
		};
		// A grid with no room for the lights was not filled: nothing to show.
		if !grid_fits(grid.size(), lights.count) {
			return PassAction::Skip;
		}
		let [x, y, width, height] = ctx.view.viewport_pixels();
		let (near, far) = (camera.uniform.viewport[2], camera.uniform.viewport[3]);
		let params = Params {
			viewport: [x as f32, y as f32, width as f32, height as f32],
			grid: [
				size.0 as f32,
				size.1 as f32,
				depth_range(near, far).0,
				slice_scale(near, far),
			],
			scale: [self.full, self.mode as f32, lights.count as f32, 0.0],
		};
		let device = ctx.device;
		let buffer = ctx
			.view_state::<ViewBuffer>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Light Heat Map"),
					size: size_of::<Params>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&params));
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: camera.buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: grid.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: lights.lights.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 4,
					resource: wgpu::BindingResource::TextureView(&depth),
				},
			],
		));
		let key = PipelineKey {
			layouts: vec![layout_id],
			..PipelineKey::new(shader, ctx.view.target_format)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass("light heat map", &[("color", wgpu::Color::BLACK)], None)
			.ok_or_else(|| ZenithError::Other("light heat map: the target is not bound".into()))?;
		let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) else {
			return Ok(());
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.draw(0..3, 0..1);
		Ok(())
	}
}
