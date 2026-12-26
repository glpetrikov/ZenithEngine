//! `zenith.aerial_perspective`: the air of `zenith.atmosphere` between the eye
//! and what is far away: mountains get pale and blue, and red in the evening.
//!
//! A small 3D texture along the camera (32 cells on a side) holds the light the
//! air sends up to each depth and what it leaves of the light behind it; the
//! picture is drawn through it by its depth. The sky has its air already.

use zenith_error::{ZResult, ZenithError};

use super::{
	atmosphere::AtmosphereData,
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::CameraData,
	light_probes::entries,
};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const CELLS: u8 = 32;

/// What a view keeps between frames.
#[derive(Default)]
struct ViewAerial {
	volume: Option<wgpu::TextureView>,
	reach: Option<wgpu::Buffer>,
}

pub struct AerialPerspective {
	/// Kilometers.
	distance: f32,
	distance_scale: f32,
	layout: Option<LayoutId>,
	/// The compute step; `None`: there is no atmosphere.
	work: Option<(ComputePipelineId, wgpu::BindGroup)>,
	steps: Steps,
}

impl Default for AerialPerspective {
	fn default() -> Self {
		Self {
			distance: 32.0,
			distance_scale: 1.0,
			layout: None,
			work: None,
			steps: Steps::default(),
		}
	}
}

fn layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
	let uniform = wgpu::BindingType::Buffer {
		ty: wgpu::BufferBindingType::Uniform,
		has_dynamic_offset: false,
		min_binding_size: None,
	};
	let read = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Float { filterable: true },
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	};
	let written = wgpu::BindingType::StorageTexture {
		access: wgpu::StorageTextureAccess::WriteOnly,
		format: FORMAT,
		view_dimension: wgpu::TextureViewDimension::D3,
	};
	let filter = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
	(0..)
		.zip([uniform, uniform, uniform, filter, read, read, written])
		.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		})
		.collect()
}

impl RenderPass for AerialPerspective {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.aerial_perspective", "Aerial Perspective", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("atmosphere", SlotKind::data(data::ATMOSPHERE)))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("distance", 32.0)
					.range(0.1, 500.0)
					.tooltip("How far the air is worked out, in kilometers; past it there is no more of it"),
			)
			.param(
				ParamDesc::float("distance_scale", 1.0)
					.range(0.0, 1000.0)
					.tooltip("How many meters of air a meter counts for: more makes a small world look large"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.distance = params.float("distance").unwrap_or(32.0).clamp(0.1, 500.0);
		self.distance_scale = params.float("distance_scale").unwrap_or(1.0).clamp(0.0, 1000.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::AERIAL).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::AERIAL)));
		}
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		self.work = self.prepare_work(ctx, &mut steps);
		self.steps = steps;
		if self.steps.is_empty() {
			PassAction::Skip
		} else {
			PassAction::Run
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		if let Some((pipeline, group)) = &self.work
			&& let Some(pipeline) = ctx.cache.get_compute_pipeline(*pipeline)
		{
			let mut pass = ctx.begin_compute_pass("aerial perspective");
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, group, &[]);
			let groups = u32::from(CELLS).div_ceil(8);
			pass.dispatch_workgroups(groups, groups, 1);
		}
		self.steps.run(ctx, "aerial perspective")
	}
}

impl AerialPerspective {
	fn prepare_work(
		&self,
		ctx: &mut PrepareContext<'_>,
		steps: &mut Steps,
	) -> Option<(ComputePipelineId, wgpu::BindGroup)> {
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let air = ctx.data::<AtmosphereData>("atmosphere").cloned();
		let hdr = ctx.texture("hdr").cloned()?;
		let depth = ctx.texture("depth").cloned()?;
		let device = ctx.device;
		let state = ctx.view_state::<ViewAerial>();
		let volume = state
			.volume
			.get_or_insert_with(|| {
				let side = u32::from(CELLS);
				device
					.create_texture(&wgpu::TextureDescriptor {
						label: Some("Zenith Aerial Perspective"),
						size: wgpu::Extent3d {
							width: side,
							height: side,
							depth_or_array_layers: side,
						},
						mip_level_count: 1,
						sample_count: 1,
						dimension: wgpu::TextureDimension::D3,
						format: FORMAT,
						usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
						view_formats: &[],
					})
					.create_view(&wgpu::TextureViewDescriptor::default())
			})
			.clone();
		let reach = state
			.reach
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Aerial Reach"),
					size: 16,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		// Without an atmosphere the picture goes through as it is: a world with
		// no sun is no reason to lose it.
		let scale = if air.is_some() {
			self.distance_scale / 1000.0
		} else {
			0.0
		};
		let numbers = [self.distance, scale, f32::from(CELLS), 0.0];
		ctx.queue.write_buffer(&reach, 0, bytemuck::bytes_of(&numbers));

		let layout_id = self.layout?;
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let shader = ctx.cache.named_shader(shaders::AERIAL)?;
		let pipeline = ctx.cache.compute_pipeline(&ComputeKey {
			shader,
			entry: "fill",
			layouts: vec![layout_id],
		});
		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::AERIAL,
				entry: "apply",
				format: FORMAT,
				inputs: &[
					In::Color(&hdr),
					In::Depth(&depth),
					In::Volume(&volume),
					In::Uniform(&camera.buffer),
				],
				params: &[numbers],
				additive: false,
			},
			Target::Slot("color"),
		);
		let air = air.filter(|_| ok)?;
		let view = wgpu::BindingResource::TextureView;
		let group = ctx.bind_group(
			&layout,
			&entries([
				air.uniform.as_entire_binding(),
				camera.buffer.as_entire_binding(),
				reach.as_entire_binding(),
				wgpu::BindingResource::Sampler(&sampler),
				view(&air.way_out),
				view(&air.scattered),
				view(&volume),
			]),
		);
		Some((pipeline, group))
	}
}
