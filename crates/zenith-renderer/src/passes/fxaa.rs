//! `zenith.fxaa`: cheap anti-aliasing in one pass, on the HDR picture before
//! the tone mapping.

use zenith_error::{ZResult, ZenithError};

use super::fullscreen::{In, StepDesc, Steps, Target};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub struct Fxaa {
	threshold: f32,
	min_threshold: f32,
	subpixel: f32,
	steps: Steps,
}

impl Default for Fxaa {
	fn default() -> Self {
		Self {
			threshold: 0.125,
			min_threshold: 0.0312,
			subpixel: 0.75,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Fxaa {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.fxaa", "FXAA", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("threshold", 0.125)
					.range(0.03, 0.5)
					.tooltip("The contrast that makes an edge: lower is smoother and softer"),
			)
			.param(
				ParamDesc::float("min_threshold", 0.0312)
					.range(0.0, 0.1)
					.tooltip("Darker contrast than this is left alone"),
			)
			.param(
				ParamDesc::float("subpixel", 0.75)
					.range(0.0, 1.0)
					.tooltip("How much thin lines and dots are blurred"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.threshold = params.float("threshold").unwrap_or(0.125).clamp(0.01, 1.0);
		self.min_threshold = params.float("min_threshold").unwrap_or(0.0312).clamp(0.0, 1.0);
		self.subpixel = params.float("subpixel").unwrap_or(0.75).clamp(0.0, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::FXAA).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::FXAA)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let Some(hdr) = ctx.texture("hdr").cloned() else {
			return PassAction::Skip;
		};
		let desc = StepDesc {
			shader: shaders::FXAA,
			entry: "fs_main",
			format: FORMAT,
			inputs: &[In::Color(&hdr)],
			params: &[[self.threshold, self.min_threshold, self.subpixel, 0.0]],
			additive: false,
		};
		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(ctx, &desc, Target::Slot("color"));
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "fxaa")
	}
}
