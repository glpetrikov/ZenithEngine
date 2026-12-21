//! `zenith.fog`: exponential height fog, thickest at a base height and thinner
//! above it, on the HDR picture and the depth.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::CameraData,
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
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::FOG).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::FOG)));
		}
		Ok(())
	}

	#[allow(clippy::cast_possible_truncation)] // the height of the camera, to the precision of a shader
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
		let [r, g, b] = self.color;
		let numbers = [
			[r, g, b, self.max_opacity],
			[self.density, self.height_falloff, self.base_height, camera_height],
			[self.start_distance, self.sky_amount, self.sky_distance, 0.0],
		];
		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::FOG,
				entry: "fs_main",
				format: FORMAT,
				inputs: &[In::Color(&hdr), In::Depth(&depth), In::Uniform(&camera.buffer)],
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
