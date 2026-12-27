//! `zenith.upscale`: the scene drawn with fewer pixels than the view has, at
//! the full size.
//!
//! The setting `render_scale` says how many pixels the scene has. Every frame
//! looks at another place inside them (the jitter), and the pass puts the
//! frames together: what is shown has seen every pixel of the view after some
//! of them. It takes the place of `zenith.taa`, which it is at a scale of 100
//! percent; what is made out of its `color` and `depth` has the full size.
//!
//! The materials are read as sharp as the full size asks for, or their detail
//! would not be in any of the frames.
//!
//! What moves goes along `velocity`, and what is see-through along `motion`
//! (`zenith.motion`); without the second one smoke would leave a trail.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	inputs::CameraData,
	temporal::{self, Jitter},
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// What a view keeps: the picture put together so far, and room for the next.
#[derive(Default)]
struct Gathered {
	jitter: Jitter,
	pictures: [Scratch; 2],
	/// The one that was written last.
	last: usize,
}

pub struct Upscale {
	frames: f32,
	sharpness: f32,
	steps: Steps,
	no_motion: Option<wgpu::TextureView>,
}

impl Default for Upscale {
	fn default() -> Self {
		Self {
			frames: 12.0,
			sharpness: 0.3,
			steps: Steps::default(),
			no_motion: None,
		}
	}
}

/// How many places inside a pixel are looked at before they repeat: 8 for each
/// pixel of the view.
#[allow(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::cast_precision_loss
)] // 8 to 64
fn places((width, height): (u32, u32), (full_width, full_height): (u32, u32)) -> u32 {
	let more = (full_width as f32 / width as f32) * (full_height as f32 / height as f32);
	(8.0 * more).ceil().clamp(8.0, 64.0) as u32
}

impl RenderPass for Upscale {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.upscale", "Upscale", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("velocity", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("motion", SlotKind::Color).optional())
			.output(OutputDesc::create(
				"color",
				SlotKind::Color,
				TextureDesc::HDR.full_size(),
			))
			.output(OutputDesc::create(
				"full_depth",
				SlotKind::Depth,
				TextureDesc::DEPTH.full_size().with_lazy(),
			))
			.param(
				ParamDesc::float("frames", 12.0)
					.range(1.0, 32.0)
					.tooltip("How many frames are put together at most: more is smoother and trails more"),
			)
			.param(
				ParamDesc::float("sharpness", 0.3)
					.range(0.0, 1.0)
					.tooltip("Brings back the detail that the mean of the frames takes"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.frames = params.float("frames").unwrap_or(12.0).clamp(1.0, 32.0);
		self.sharpness = params.float("sharpness").unwrap_or(0.3).clamp(0.0, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		for name in [shaders::UPSCALE, shaders::BRIGHTNESS] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		self.no_motion = Some(temporal::no_motion(ctx));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		let ready = self.prepare_steps(ctx, &mut steps);
		self.steps = steps;
		if ready.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "upscale")
	}
}

impl Upscale {
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn prepare_steps(&self, ctx: &mut PrepareContext<'_>, steps: &mut Steps) -> Option<()> {
		let hdr = ctx.texture("hdr").cloned()?;
		let velocity = ctx.texture("velocity").cloned()?;
		let depth = ctx.texture("depth").cloned()?;
		let motion = ctx.texture("motion").or(self.no_motion.as_ref()).cloned()?;
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let size = ctx.texture_size("hdr")?;
		let full = ctx.texture_size("color")?;
		let device = ctx.device;

		let mut kept = std::mem::take(ctx.view_state::<Gathered>());
		let bias = (size.0 as f32 / full.0 as f32).log2().min(0.0);
		let jitter = kept.jitter.next(ctx, size, places(size, full), 1.0, bias);
		let has_history = kept.pictures[kept.last].is_kept(full);
		let before = kept.pictures[kept.last].view(device, FORMAT, full);
		kept.last = 1 - kept.last;
		let next = kept.pictures[kept.last].view(device, FORMAT, full);
		*ctx.view_state::<Gathered>() = kept;

		let gray = temporal::add_brightness(ctx, steps, &hdr)?;
		let numbers = [
			[self.frames, self.sharpness, f32::from(u8::from(has_history)), 0.0],
			[jitter[0], jitter[1], full.0 as f32, full.1 as f32],
		];
		let step = |entry, format, inputs| StepDesc {
			shader: shaders::UPSCALE,
			entry,
			format,
			inputs,
			params: &numbers,
			additive: false,
		};
		let gather = [
			In::Color(&hdr),
			In::Color(&before),
			In::Color(&velocity),
			In::Depth(&depth),
			In::Uniform(&camera.buffer),
			In::Color(&motion),
			In::Color(&gray),
		];
		let sharpen = [In::Color(&next), In::Color(&gray)];
		let mut ok = steps.add(ctx, &step("gather", FORMAT, &gather), Target::View(next.clone(), true));
		ok &= steps.add(ctx, &step("sharpen", FORMAT, &sharpen), Target::Slot("color"));
		if ctx.texture("full_depth").is_some() {
			ok &= steps.add(
				ctx,
				&step("depth_at_full_size", DEPTH_FORMAT, &[In::Depth(&depth)]),
				Target::Depth("full_depth"),
			);
		}
		ok.then_some(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fewer_pixels_are_looked_at_from_more_places() {
		assert_eq!(places((1920, 1080), (1920, 1080)), 8);
		assert_eq!(places((960, 540), (1920, 1080)), 32);
		assert_eq!(places((3840, 2160), (1920, 1080)), 8);
	}
}
