//! `zenith.smaa`: morphological anti-aliasing in three steps.
//!
//! The steps are edges, blend weights and blending, on the HDR picture before
//! the tone mapping. The areas of the weights are calculated in the shader,
//! there are no lookup textures.

use zenith_error::{ZResult, ZenithError};

use super::fullscreen::{In, Scratch, StepDesc, Steps, Target};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[derive(Default)]
struct SmaaTextures {
	edges: Scratch,
	weights: Scratch,
}

pub struct Smaa {
	threshold: f32,
	max_steps: i64,
	steps: Steps,
}

impl Default for Smaa {
	fn default() -> Self {
		Self {
			threshold: 0.1,
			max_steps: 16,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Smaa {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.smaa", "SMAA", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("threshold", 0.1)
					.range(0.02, 0.5)
					.tooltip("The jump in brightness that makes an edge: lower finds more"),
			)
			.param(
				ParamDesc::int("max_steps", 16)
					.range(2.0, 32.0)
					.tooltip("The longest edge followed to find its ends"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.threshold = params.float("threshold").unwrap_or(0.1).clamp(0.01, 1.0);
		self.max_steps = params.int("max_steps").unwrap_or(16).clamp(2, 32);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::SMAA).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::SMAA)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // a few steps
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let (Some(hdr), Some(size)) = (ctx.texture("hdr").cloned(), ctx.texture_size("hdr")) else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let textures = ctx.view_state::<SmaaTextures>();
		let edges = textures.edges.view(device, wgpu::TextureFormat::Rg8Unorm, size);
		let weights = textures.weights.view(device, wgpu::TextureFormat::Rgba8Unorm, size);
		let numbers = [[self.threshold, self.max_steps as f32, 0.0, 0.0]];
		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::SMAA,
				entry: "edges",
				format: wgpu::TextureFormat::Rg8Unorm,
				inputs: &[In::Color(&hdr)],
				params: &numbers,
				additive: false,
			},
			Target::View(edges.clone(), true),
		) && steps.add(
			ctx,
			&StepDesc {
				shader: shaders::SMAA,
				entry: "weights",
				format: wgpu::TextureFormat::Rgba8Unorm,
				inputs: &[In::Color(&edges)],
				params: &numbers,
				additive: false,
			},
			Target::View(weights.clone(), true),
		) && steps.add(
			ctx,
			&StepDesc {
				shader: shaders::SMAA,
				entry: "blend",
				format: FORMAT,
				inputs: &[In::Color(&hdr), In::Color(&weights)],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "smaa")
	}
}
