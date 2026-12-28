//! `zenith.auto_exposure`: how bright the picture is, and the exposure that
//! follows it over time.
//!
//! It reads the HDR picture and publishes the data `exposure`, which
//! `zenith.tonemap` multiplies its own exposure by. Without the node the
//! exposure is the `ev100` of the tonemap. A world without any light and
//! without an environment is not measured.

use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	clock::FrameClock,
	extract::{ExtractedLights, ExtractedViews},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	shaders,
	units::REFERENCE_EV100,
};

const BINS: u64 = 256;
/// The darkest and the brightest luminance told apart, in EV: from a hundredth
/// of a nit to more than a picture holds.
const MIN_LOG: f32 = -22.0;
const LOG_RANGE: f32 = 38.0;

/// An [`ExposureData`] that changes nothing.
pub(super) fn buffer_of_one(device: &wgpu::Device) -> wgpu::Buffer {
	device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
		label: Some("Zenith Exposure"),
		contents: bytemuck::cast_slice(&[1.0_f32, 0.0, 0.0, 0.0]),
		usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
	})
}

/// The range of the exposure if the graph does not say.
const MIN_EV100: f32 = 0.0;
const MAX_EV100: f32 = 18.0;

/// The data `exposure`: a buffer whose first number is the multiplier.
#[derive(Clone, Debug)]
pub struct ExposureData(pub wgpu::Buffer);

#[derive(Default)]
struct ViewExposure {
	buffers: Option<(wgpu::Buffer, wgpu::Buffer, wgpu::Buffer)>,
	/// When the last frame was, by the `FrameClock`.
	last: Option<f64>,
}

pub struct AutoExposure {
	compensation: f32,
	min_ev100: f32,
	max_ev100: f32,
	speed_up: f32,
	speed_down: f32,
	low: f32,
	high: f32,
	layout: Option<LayoutId>,
	pipelines: Option<(ComputePipelineId, ComputePipelineId)>,
	group: Option<(wgpu::BindGroup, u32, u32)>,
}

impl Default for AutoExposure {
	fn default() -> Self {
		Self {
			compensation: 0.0,
			min_ev100: MIN_EV100,
			max_ev100: MAX_EV100,
			speed_up: 3.0,
			speed_down: 1.0,
			low: 0.4,
			high: 0.05,
			layout: None,
			pipelines: None,
			group: None,
		}
	}
}

impl RenderPass for AutoExposure {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.auto_exposure", "Auto Exposure", PassCategory::Compute)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.output(OutputDesc::data("exposure", data::EXPOSURE))
			.param(
				ParamDesc::float("compensation", 0.0)
					.range(-8.0, 8.0)
					.tooltip("Brighter or darker than the automatic exposure, in EV"),
			)
			.param(
				ParamDesc::float("min_ev100", MIN_EV100)
					.range(-10.0, 24.0)
					.tooltip("It goes no farther down in the dark, in EV100: 0 is a night with a few lamps"),
			)
			.param(
				ParamDesc::float("max_ev100", MAX_EV100)
					.range(-10.0, 24.0)
					.tooltip("And no farther up in the light: 15 is a sunny day"),
			)
			.param(
				ParamDesc::float("speed_up", 3.0)
					.range(0.0, 1000.0)
					.tooltip("How fast it follows a brighter picture"),
			)
			.param(
				ParamDesc::float("speed_down", 1.0)
					.range(0.0, 1000.0)
					.tooltip("How fast it follows a darker one"),
			)
			.param(
				ParamDesc::float("low", 0.4)
					.range(0.0, 0.9)
					.tooltip("The share of the darkest pixels left out"),
			)
			.param(
				ParamDesc::float("high", 0.05)
					.range(0.0, 0.9)
					.tooltip("The share of the brightest pixels left out"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		self.compensation = float("compensation", 0.0);
		self.min_ev100 = float("min_ev100", MIN_EV100);
		self.max_ev100 = float("max_ev100", MAX_EV100).max(self.min_ev100);
		self.speed_up = float("speed_up", 3.0).max(0.0);
		self.speed_down = float("speed_down", 1.0).max(0.0);
		self.low = float("low", 0.4).clamp(0.0, 0.9);
		self.high = float("high", 0.05).clamp(0.0, 0.9);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let Some(shader) = ctx.cache.named_shader(shaders::AUTO_EXPOSURE) else {
			return Err(ZenithError::Other(format!("no shader {}", shaders::AUTO_EXPOSURE)));
		};
		let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		};
		let buffer = |ty| wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: None,
		};
		let storage = wgpu::BufferBindingType::Storage { read_only: false };
		let layout = ctx.cache.layout(&[
			entry(0, buffer(wgpu::BufferBindingType::Uniform)),
			entry(
				1,
				wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Float { filterable: true },
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
			),
			entry(2, buffer(storage)),
			entry(3, buffer(storage)),
		]);
		self.layout = Some(layout);
		let mut pipeline = |entry| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout],
			})
		};
		self.pipelines = Some((pipeline("build"), pipeline("adapt")));
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.group = None;
		// Without a light there is nothing to measure: the colors of a 2D game
		// and the one an empty world is cleared with stay as they are.
		let key = ctx.view.key;
		let world = ctx.world;
		let views = world.get_resource::<ExtractedViews>();
		let lit = views.is_some_and(|views| {
			views
				.0
				.iter()
				.any(|view| view.key() == key && view.environment.is_some())
		}) || world
			.get_resource::<ExtractedLights>()
			.is_some_and(|lights| !lights.is_empty());
		if !lit {
			return PassAction::Skip;
		}
		let (Some(layout), Some(hdr), Some((width, height))) = (
			self.layout.and_then(|layout| ctx.cache.get_layout(layout).cloned()),
			ctx.texture("hdr").cloned(),
			ctx.texture_size("hdr"),
		) else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let now = FrameClock::now(world);
		let state = ctx.view_state::<ViewExposure>();
		let dt = state.last.map_or(0.0, |last| ((now - last) as f32).clamp(0.0, 0.5));
		state.last = Some(now);
		let (params, histogram, exposure) = state
			.buffers
			.get_or_insert_with(|| {
				let buffer = |label, size, usage| {
					device.create_buffer(&wgpu::BufferDescriptor {
						label: Some(label),
						size,
						usage,
						mapped_at_creation: false,
					})
				};
				// An exposure of 1 until the first measure.
				let exposure = buffer_of_one(device);
				(
					buffer(
						"Zenith Exposure Parameters",
						48,
						wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					),
					buffer("Zenith Histogram", BINS * 4, wgpu::BufferUsages::STORAGE),
					exposure,
				)
			})
			.clone();
		let numbers: [[f32; 4]; 3] = [
			[MIN_LOG, LOG_RANGE, width as f32, height as f32],
			[
				self.compensation,
				REFERENCE_EV100 - self.max_ev100,
				REFERENCE_EV100 - self.min_ev100,
				dt,
			],
			[self.speed_up, self.speed_down, self.low, self.high],
		];
		ctx.queue.write_buffer(&params, 0, bytemuck::cast_slice(&numbers));
		let group = ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: params.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&hdr),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: histogram.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: exposure.as_entire_binding(),
				},
			],
		);
		self.group = Some((group, width.div_ceil(16), height.div_ceil(16)));
		ctx.set_data("exposure", ExposureData(exposure));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let (Some((group, x, y)), Some((build, adapt))) = (&self.group, self.pipelines) else {
			return Ok(());
		};
		let cache = ctx.cache;
		let (Some(build), Some(adapt)) = (cache.get_compute_pipeline(build), cache.get_compute_pipeline(adapt)) else {
			return Ok(());
		};
		let mut pass = ctx.begin_compute_pass("auto exposure");
		pass.set_bind_group(0, group, &[]);
		pass.set_pipeline(build);
		pass.dispatch_workgroups(*x, *y, 1);
		pass.set_pipeline(adapt);
		pass.dispatch_workgroups(1, 1, 1);
		Ok(())
	}
}
