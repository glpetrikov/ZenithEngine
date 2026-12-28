//! `zenith.sun_probe`: how bright the sun is in a picture, for
//! `zenith.lens_flare`.
//!
//! What is before the sun is not always in the depth: clouds are painted on the
//! sky, fog, smoke and glass are drawn over it. But the disc of the sun in the
//! picture gets darker. So this node looks at that disc and gives one pixel:
//! its mean color, where 1 is white paper in the light of this sun.
//!
//! One after `zenith.sky` tells the clouds from the sun, one after the fog
//! tells how much came through all the rest. It reads a picture before a later
//! node draws into it, which the flare, at the end of the graph, could not.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::{CameraData, LightsData},
	lens_flare::{Sun, WIDEST},
};
use crate::{
	graph::{
		ExecContext, FormatRule, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SizeRule, SlotKind, TextureDesc,
	},
	shaders,
};

/// Halves end at 65504, and a sun can be brighter than that.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// The radius of what is looked at: that of the disc of the sun, as a tangent.
const RADIUS: f32 = 0.0046;

#[derive(Default)]
pub struct SunProbe {
	steps: Steps,
}

impl RenderPass for SunProbe {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.sun_probe", "Sun Probe", PassCategory::Post)
			.input(InputDesc::read("color", SlotKind::Color))
			.output(OutputDesc::create(
				"sun",
				SlotKind::Color,
				TextureDesc {
					format: FormatRule::Fixed(FORMAT),
					size: SizeRule::Absolute(1, 1),
					history: false,
					msaa: false,
					lazy: false,
				},
			))
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::SUN_PROBE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::SUN_PROBE)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		if self.look(ctx).is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "sun probe")
	}
}

impl SunProbe {
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn look(&mut self, ctx: &mut PrepareContext<'_>) -> Option<()> {
		let camera = ctx.data::<CameraData>("camera")?.uniform;
		let sun = Sun::of(&ctx.data::<LightsData>("lights")?.uniform)?;
		let (width, height) = ctx.texture_size("color")?;
		let (width, height) = (width as f32, height as f32);
		let place = sun.place(&camera, width / height, WIDEST)?;
		let color = ctx.texture("color").cloned()?;
		let many = ctx.texture_samples("color").unwrap_or(1) > 1;
		// But no less than a pixel.
		let radius = (RADIUS * 0.5 * camera.proj[1][1] * height).max(1.0);
		let added = self.steps.add(
			ctx,
			&StepDesc {
				shader: shaders::SUN_PROBE,
				entry: if many { "look_many" } else { "look" },
				format: FORMAT,
				inputs: &[if many {
					In::ColorMs(&color)
				} else {
					In::Unfiltered(&color)
				}],
				params: &[[
					place.x.mul_add(0.5, 0.5) * width,
					place.y.mul_add(-0.5, 0.5) * height,
					radius,
					sun.paper().max(1.0e-6),
				]],
				additive: false,
			},
			Target::Slot("sun"),
		);
		added.then_some(())
	}
}
