//! `zenith.motion_blur`: smears the picture along the motion of each pixel.
//!
//! It reads the same `velocity` of the G-buffer as TAA does (`zenith.resolve`
//! gives it as `resolved_velocity`): how far each pixel moved on the screen
//! since the last frame, in units of the picture. The sky is moved by the turn
//! of the camera.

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

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

const SQUARES: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

/// The longest motion of each square of pixels, and of its surroundings.
#[derive(Default)]
struct SquareTextures {
	tile: Scratch,
	spread: Scratch,
}

pub struct MotionBlur {
	shutter: f32,
	max_blur: f32,
	samples: f32,
	steps: Steps,
}

impl Default for MotionBlur {
	fn default() -> Self {
		Self {
			shutter: 0.5,
			max_blur: 32.0,
			samples: 12.0,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for MotionBlur {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.motion_blur", "Motion Blur", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("velocity", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("shutter", 0.5)
					.range(0.0, 2.0)
					.tooltip("How much of the frame the shutter is open: 0.5 is a 180 degree shutter"),
			)
			.param(
				ParamDesc::float("max_blur", 32.0)
					.range(1.0, 256.0)
					.tooltip("The longest smear, in pixels"),
			)
			.param(
				ParamDesc::int("samples", 12)
					.range(2.0, 64.0)
					.tooltip("Samples along the smear"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.shutter = params.float("shutter").unwrap_or(0.5).clamp(0.0, 4.0);
		self.max_blur = params.float("max_blur").unwrap_or(32.0).clamp(1.0, 1024.0);
		#[allow(clippy::cast_precision_loss)] // a small count
		let samples = params.int("samples").unwrap_or(12).clamp(2, 64) as f32;
		self.samples = samples;
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::MOTION_BLUR).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::MOTION_BLUR)));
		}
		Ok(())
	}

	#[allow(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss
	)] // small and positive
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();

		let (Some(hdr), Some(velocity), Some(depth), Some(camera), Some((width, height))) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("velocity").cloned(),
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("hdr"),
		) else {
			return PassAction::Skip;
		};
		// A smear goes half of its length to each side, and must not reach over
		// more than the squares next to its own.
		let side = (self.max_blur * 0.5).ceil().max(4.0) as u32;
		let size = (width.div_ceil(side), height.div_ceil(side));
		let device = ctx.device;
		let textures = ctx.view_state::<SquareTextures>();
		let tile = textures.tile.view(device, SQUARES, size);
		let spread = textures.spread.view(device, SQUARES, size);

		let numbers = [[self.shutter, self.max_blur, self.samples, side as f32]];
		let mut steps = std::mem::take(&mut self.steps);
		let mut ok = true;
		// The last input is what the step before made.
		for (entry, format, before, target) in [
			("tile", SQUARES, &velocity, Target::View(tile.clone(), true)),
			("spread", SQUARES, &tile, Target::View(spread.clone(), true)),
			("fs_main", FORMAT, &spread, Target::Slot("color")),
		] {
			ok &= steps.add(
				ctx,
				&StepDesc {
					shader: shaders::MOTION_BLUR,
					entry,
					format,
					inputs: &[
						In::Color(&hdr),
						In::Color(&velocity),
						In::Depth(&depth),
						In::Uniform(&camera.buffer),
						In::Color(before),
					],
					params: &numbers,
					additive: false,
				},
				target,
			);
		}
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "motion blur")
	}
}
