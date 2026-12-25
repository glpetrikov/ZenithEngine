//! `zenith.ao`: ambient occlusion by horizon search (GTAO) on the depth and the
//! normal of the G-buffer.
//!
//! There are two ways to use it. Before the light: link the depth and the
//! normal of the pre-pass, and the output `ao` (one channel, 1 is open) to
//! `zenith.opaque`, which hides the light of the sky with it, the matte part
//! and the reflections each in its own way, and leaves that of the lamps. After
//! it: link `hdr`, and the output `color` is that picture, darkened as a whole;
//! it is cruder, and does without the pre-pass.

use zenith_error::{ZResult, ZenithError};

use super::{
	depth_prepass::NORMAL_FORMAT,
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

/// The note on the slot `ao`, for the pass that shades with it.
#[derive(Clone, Copy, Debug)]
pub struct AoInfo {
	pub intensity: f32,
	pub power: f32,
}

#[derive(Default)]
struct AoTextures {
	raw: Scratch,
	/// One sample a pixel of a multisampled G-buffer.
	depth: Scratch,
	normal: Scratch,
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

/// A step that takes the first sample of each pixel.
const fn first<'a>(entry: &'static str, format: wgpu::TextureFormat, inputs: &'a [In<'a>]) -> StepDesc<'a> {
	StepDesc {
		shader: shaders::AO,
		entry,
		format,
		inputs,
		params: &[],
		additive: false,
	}
}

/// The texture of `slot` with one sample a pixel: itself, or `kept`, into which
/// a step takes the first sample of each. `None`: it is not bound.
pub(super) fn one_sample(
	ctx: &mut PrepareContext<'_>,
	steps: &mut Steps,
	slot: &str,
	format: wgpu::TextureFormat,
	kept: &mut Scratch,
) -> Option<wgpu::TextureView> {
	let texture = ctx.texture(slot).cloned()?;
	if ctx.texture_samples(slot).unwrap_or(1) <= 1 {
		return Some(texture);
	}
	let single = kept.view(ctx.device, format, ctx.texture_size(slot)?);
	let is_depth = ctx
		.texture_format(slot)
		.is_some_and(|format| format.is_depth_stencil_format());
	let (entry, input) = if is_depth {
		("first_depth", [In::DepthMs(&texture)])
	} else {
		("first_normal", [In::ColorMs(&texture)])
	};
	steps
		.add(ctx, &first(entry, format, &input), Target::View(single.clone(), false))
		.then_some(single)
}

impl RenderPass for Ao {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.ao", "Ambient Occlusion", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color).optional())
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("normal", SlotKind::Color))
			.output(OutputDesc::create(
				"color",
				SlotKind::Color,
				TextureDesc::HDR.with_lazy(),
			))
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
		let (Some(ao), Some(camera), Some(size)) = (
			ctx.texture("ao").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("depth"),
		) else {
			return PassAction::Skip;
		};
		let mut steps = std::mem::take(&mut self.pass);
		let device = ctx.device;
		let mut kept = std::mem::take(ctx.view_state::<AoTextures>());
		let depth = one_sample(ctx, &mut steps, "depth", wgpu::TextureFormat::R32Float, &mut kept.depth);
		let normal = one_sample(ctx, &mut steps, "normal", NORMAL_FORMAT, &mut kept.normal);
		let raw = kept.raw.view(device, AO_FORMAT, size);
		*ctx.view_state::<AoTextures>() = kept;
		let (Some(depth), Some(normal)) = (depth, normal) else {
			return PassAction::Skip;
		};
		let numbers = [
			[self.radius, self.falloff, self.intensity, self.power],
			[self.slices as f32, self.steps as f32, 0.0, 0.0],
		];
		let uniform = In::Uniform(&camera.buffer);
		let mut ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::AO,
				entry: "gtao",
				format: AO_FORMAT,
				inputs: &[In::Color(&normal), In::Color(&normal), In::Unfiltered(&depth), uniform],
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
				inputs: &[In::Color(&raw), In::Color(&raw), In::Unfiltered(&depth), uniform],
				params: &numbers,
				additive: false,
			},
			Target::Slot("ao"),
		);
		if let (Some(hdr), Some(_)) = (ctx.texture("hdr").cloned(), ctx.texture("color")) {
			ok = ok
				&& steps.add(
					ctx,
					&StepDesc {
						shader: shaders::AO,
						entry: "apply",
						format: HDR,
						inputs: &[In::Color(&hdr), In::Color(&ao), In::Unfiltered(&depth), uniform],
						params: &numbers,
						additive: false,
					},
					Target::Slot("color"),
				);
		}
		self.pass = steps;
		if !ok {
			return PassAction::Skip;
		}
		ctx.set_note(
			"ao",
			AoInfo {
				intensity: self.intensity,
				power: self.power,
			},
		);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.pass.run(ctx, "ao")
	}
}
