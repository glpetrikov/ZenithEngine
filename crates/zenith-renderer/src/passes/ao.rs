//! `zenith.ao`: ambient occlusion by horizon search (GTAO) on the depth and the
//! normal of the G-buffer.
//!
//! It darkens the HDR picture where the surroundings hide the sky, and keeps
//! the occlusion itself in the output `ao` (one channel, 1 is open), which
//! later stages turn into specular occlusion.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	inputs::CameraData,
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The format of the occlusion.
pub const AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

#[derive(Default)]
struct AoTextures {
	raw: Scratch,
}

pub struct Ao {
	radius: f32,
	falloff: f32,
	intensity: f32,
	power: f32,
	slices: i64,
	steps: i64,
	pass: Steps,
}

impl Default for Ao {
	fn default() -> Self {
		Self {
			radius: 0.6,
			falloff: 0.6,
			intensity: 1.0,
			power: 1.5,
			slices: 3,
			steps: 6,
			pass: Steps::default(),
		}
	}
}

impl RenderPass for Ao {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.ao", "Ambient Occlusion", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("normal", SlotKind::Color))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.output(OutputDesc::create("ao", SlotKind::Color, TextureDesc::view(AO_FORMAT)))
			.param(
				ParamDesc::float("radius", 0.6)
					.range(0.05, 8.0)
					.tooltip("How far from a surface things hide the light, in meters"),
			)
			.param(
				ParamDesc::float("falloff", 0.6)
					.range(0.05, 1.0)
					.tooltip("The share of the radius over which the effect fades out"),
			)
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 1.0)
					.tooltip("How much of the occlusion is applied to the picture"),
			)
			.param(
				ParamDesc::float("power", 1.5)
					.range(0.5, 6.0)
					.tooltip("Higher makes the shadows in corners darker"),
			)
			.param(
				ParamDesc::int("slices", 3)
					.range(1.0, 8.0)
					.tooltip("Directions searched around each pixel"),
			)
			.param(
				ParamDesc::int("steps", 6)
					.range(2.0, 16.0)
					.tooltip("Samples on each side of a direction"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.radius = params.float("radius").unwrap_or(0.6).clamp(0.01, 64.0);
		self.falloff = params.float("falloff").unwrap_or(0.6).clamp(0.05, 1.0);
		self.intensity = params.float("intensity").unwrap_or(1.0).clamp(0.0, 1.0);
		self.power = params.float("power").unwrap_or(1.5).clamp(0.1, 16.0);
		self.slices = params.int("slices").unwrap_or(3).clamp(1, 8);
		self.steps = params.int("steps").unwrap_or(6).clamp(2, 16);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::AO).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::AO)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // a few steps
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pass.clear();
		let (Some(hdr), Some(depth), Some(normal), Some(ao), Some(camera), Some(size)) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("depth").cloned(),
			ctx.texture("normal").cloned(),
			ctx.texture("ao").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("hdr"),
		) else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let raw = ctx.view_state::<AoTextures>().raw.view(device, AO_FORMAT, size);
		let numbers = [
			[self.radius, self.falloff, self.intensity, self.power],
			[self.slices as f32, self.steps as f32, 0.0, 0.0],
		];
		let uniform = In::Uniform(&camera.buffer);
		let mut steps = std::mem::take(&mut self.pass);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::AO,
				entry: "gtao",
				format: AO_FORMAT,
				inputs: &[In::Color(&normal), In::Color(&normal), In::Depth(&depth), uniform],
				params: &numbers,
				additive: false,
			},
			Target::View(raw.clone(), false),
		) && steps.add(
			ctx,
			&StepDesc {
				shader: shaders::AO,
				entry: "blur",
				format: AO_FORMAT,
				inputs: &[In::Color(&raw), In::Color(&raw), In::Depth(&depth), uniform],
				params: &numbers,
				additive: false,
			},
			Target::Slot("ao"),
		) && steps.add(
			ctx,
			&StepDesc {
				shader: shaders::AO,
				entry: "apply",
				format: HDR,
				inputs: &[In::Color(&hdr), In::Color(&ao), In::Depth(&depth), uniform],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.pass = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.pass.run(ctx, "ao")
	}
}
