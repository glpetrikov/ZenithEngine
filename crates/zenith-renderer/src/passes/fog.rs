//! `zenith.fog`: exponential height fog, thickest at a base height and thinner
//! above it, on the HDR picture and the depth.
//!
//! The fog has a color of its own, or the color of the sky in the direction of
//! each pixel (`sky_color`): far things melt into the sky behind them, and the
//! fog follows the sky when that changes.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::{CameraData, EnvironmentData},
	sky::default_sky,
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	prepare::PreparedViews,
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub struct Fog {
	color: [f32; 3],
	density: f32,
	height_falloff: f32,
	base_height: f32,
	start_distance: f32,
	max_opacity: f32,
	sky_amount: f32,
	sky_distance: f32,
	sky_color: f32,
	sky_intensity: f32,
	sky_blur: f32,
	/// The sky of a view with no picture.
	default_sky: Option<wgpu::TextureView>,
	steps: Steps,
}

impl Default for Fog {
	fn default() -> Self {
		Self {
			color: [0.6, 0.7, 0.8],
			density: 0.02,
			height_falloff: 0.2,
			base_height: 0.0,
			start_distance: 0.0,
			max_opacity: 1.0,
			sky_amount: 0.5,
			sky_distance: 2000.0,
			sky_color: 0.0,
			sky_intensity: 1.0,
			sky_blur: 0.4,
			default_sky: None,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Fog {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.fog", "Height Fog", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(ParamDesc::color("color", [0.6, 0.7, 0.8, 1.0]).tooltip("The color of the fog (linear)"))
			.param(
				ParamDesc::float("density", 0.02)
					.range(0.0, 2.0)
					.tooltip("How thick the fog is at the base height, per meter"),
			)
			.param(
				ParamDesc::float("height_falloff", 0.2)
					.range(0.0, 4.0)
					.tooltip("How fast the fog thins out upward, per meter; 0 is the same at every height"),
			)
			.param(
				ParamDesc::float("base_height", 0.0)
					.range(-10000.0, 10000.0)
					.tooltip("The height (world y) where the fog is thickest"),
			)
			.param(
				ParamDesc::float("start_distance", 0.0)
					.range(0.0, 10000.0)
					.tooltip("Nothing is fogged nearer than this"),
			)
			.param(
				ParamDesc::float("max_opacity", 1.0)
					.range(0.0, 1.0)
					.tooltip("The most of a pixel the fog can cover"),
			)
			.param(
				ParamDesc::float("sky_fog", 0.5)
					.range(0.0, 1.0)
					.tooltip("How much the sky is fogged: the haze at the horizon"),
			)
			.param(
				ParamDesc::float("sky_distance", 2000.0)
					.range(1.0, 100_000.0)
					.tooltip("How far away the sky is taken to be"),
			)
			.param(
				ParamDesc::float("sky_color", 0.0)
					.range(0.0, 1.0)
					.tooltip("0: the fog has its color. 1: it has the color of the sky behind it"),
			)
			.param(
				ParamDesc::float("sky_intensity", 1.0)
					.range(0.0, 16.0)
					.tooltip("The strength of the color of the sky: as in the sky node"),
			)
			.param(
				ParamDesc::float("sky_blur", 0.4)
					.range(0.0, 1.0)
					.tooltip("How blurred the sky is in the fog: 0 shows its clouds, 1 only a few soft colors"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let [r, g, b, _] = params.vec4("color").unwrap_or([0.6, 0.7, 0.8, 1.0]);
		self.color = [r, g, b];
		self.density = params.float("density").unwrap_or(0.02).max(0.0);
		self.height_falloff = params.float("height_falloff").unwrap_or(0.2).max(0.0);
		self.base_height = params.float("base_height").unwrap_or(0.0);
		self.start_distance = params.float("start_distance").unwrap_or(0.0).max(0.0);
		self.max_opacity = params.float("max_opacity").unwrap_or(1.0).clamp(0.0, 1.0);
		self.sky_amount = params.float("sky_fog").unwrap_or(0.5).clamp(0.0, 1.0);
		self.sky_distance = params.float("sky_distance").unwrap_or(2000.0).max(1.0);
		self.sky_color = params.float("sky_color").unwrap_or(0.0).clamp(0.0, 1.0);
		self.sky_intensity = params.float("sky_intensity").unwrap_or(1.0).max(0.0);
		self.sky_blur = params.float("sky_blur").unwrap_or(0.4).clamp(0.0, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::FOG).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::FOG)));
		}
		self.default_sky = Some(default_sky(ctx.device, ctx.queue, 1.0));
		Ok(())
	}

	// The height of the camera, to the precision of a shader; a few mip levels.
	#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let (Some(hdr), Some(depth), Some(camera)) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
		) else {
			return PassAction::Skip;
		};
		let camera_height = ctx
			.world
			.get_resource::<PreparedViews>()
			.and_then(|views| views.get(ctx.view.key))
			.map_or(0.0, |view| view.position.y as f32);
		// The sky, its strength and the mip level it is read at. While it is
		// not loaded the fog has its own color.
		let environment = ctx.data::<EnvironmentData>("environment").cloned();
		let sky = environment.filter(|_| self.sky_color > 0.0).and_then(|environment| {
			let picture = match (environment.texture, &self.default_sky) {
				(Some(texture), _) => texture,
				(None, Some(sky)) if environment.default_sky => return Some((sky.clone(), environment.intensity, 0.0)),
				_ => return None,
			};
			// The last level that is of use has two rows: the sky and the
			// ground.
			let last = environment.mip_levels.saturating_sub(3) as f32;
			Some((picture, environment.intensity, (self.sky_blur * last).round()))
		});
		let (sky, sky_numbers) = match sky {
			Some((sky, intensity, level)) => (sky, [self.sky_color, intensity * self.sky_intensity, level, 0.0]),
			// Something has to be bound.
			None => (hdr.clone(), [0.0; 4]),
		};
		let [r, g, b] = self.color;
		let numbers = [
			[r, g, b, self.max_opacity],
			[self.density, self.height_falloff, self.base_height, camera_height],
			[self.start_distance, self.sky_amount, self.sky_distance, 0.0],
			sky_numbers,
		];
		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::FOG,
				entry: "fs_main",
				format: FORMAT,
				inputs: &[
					In::Color(&hdr),
					In::Depth(&depth),
					In::Uniform(&camera.buffer),
					In::Color(&sky),
				],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "fog")
	}
}
