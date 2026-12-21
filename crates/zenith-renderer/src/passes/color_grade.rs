//! `zenith.color_grade`: the look of the picture, on the HDR light before the
//! tone mapping: exposure, white balance, contrast, lift / gamma / gain,
//! saturation and an optional 3D lookup table.
//!
//! The table is an image asset: a strip of `lut_size` squares (see
//! `color_grade.wesl`), imported as data (not sRGB). It is read in a log
//! encoding of the light.

use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::ZPath;

use super::fullscreen::{In, StepDesc, Steps, Target};
use crate::{
	assets::AssetRegistry,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub struct ColorGrade {
	temperature: f32,
	tint: f32,
	contrast: f32,
	saturation: f32,
	exposure: f32,
	gain: [f32; 3],
	lift: [f32; 3],
	gamma: [f32; 3],
	lut: String,
	lut_size: f32,
	lut_strength: f32,
	steps: Steps,
}

impl Default for ColorGrade {
	fn default() -> Self {
		Self {
			temperature: 0.0,
			tint: 0.0,
			contrast: 1.0,
			saturation: 1.0,
			exposure: 0.0,
			gain: [1.0; 3],
			lift: [0.0; 3],
			gamma: [1.0; 3],
			lut: String::new(),
			lut_size: 32.0,
			lut_strength: 1.0,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for ColorGrade {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.color_grade", "Color Grading", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("exposure", 0.0)
					.range(-8.0, 8.0)
					.tooltip("Brighter or darker, in EV"),
			)
			.param(
				ParamDesc::float("temperature", 0.0)
					.range(-1.0, 1.0)
					.tooltip("White balance: cool (-1) to warm (1)"),
			)
			.param(
				ParamDesc::float("tint", 0.0)
					.range(-1.0, 1.0)
					.tooltip("White balance: green (-1) to magenta (1)"),
			)
			.param(
				ParamDesc::float("contrast", 1.0)
					.range(0.0, 3.0)
					.tooltip("Around middle gray; 1 changes nothing"),
			)
			.param(
				ParamDesc::float("saturation", 1.0)
					.range(0.0, 3.0)
					.tooltip("0 is gray, 1 changes nothing"),
			)
			.param(ParamDesc::color("gain", [1.0; 4]).tooltip("Multiplies the light (highlights)"))
			.param(ParamDesc::color("lift", [0.0, 0.0, 0.0, 1.0]).tooltip("Added to the light (shadows)"))
			.param(ParamDesc::color("gamma", [1.0; 4]).tooltip("The middle tones: above 1 is brighter"))
			.param(
				ParamDesc::string("lut", "")
					.tooltip("A strip of a 3D lookup table (an image asset, imported as data); empty is none"),
			)
			.param(
				ParamDesc::int("lut_size", 32)
					.range(2.0, 64.0)
					.tooltip("The squares of the strip: the picture is size * size wide and size high"),
			)
			.param(
				ParamDesc::float("lut_strength", 1.0)
					.range(0.0, 1.0)
					.tooltip("How much of the table is used"),
			)
	}

	#[allow(clippy::cast_precision_loss)] // a small count
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		let rgb = |name: &str, default: [f32; 3]| params.vec4(name).map_or(default, |[r, g, b, _]| [r, g, b]);
		self.exposure = float("exposure", 0.0);
		self.temperature = float("temperature", 0.0).clamp(-1.0, 1.0);
		self.tint = float("tint", 0.0).clamp(-1.0, 1.0);
		self.contrast = float("contrast", 1.0).max(0.0);
		self.saturation = float("saturation", 1.0).max(0.0);
		self.gain = rgb("gain", [1.0; 3]);
		self.lift = rgb("lift", [0.0; 3]);
		self.gamma = rgb("gamma", [1.0; 3]);
		params.str("lut").unwrap_or("").clone_into(&mut self.lut);
		self.lut_size = params.int("lut_size").unwrap_or(32).clamp(2, 64) as f32;
		self.lut_strength = float("lut_strength", 1.0).clamp(0.0, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::COLOR_GRADE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::COLOR_GRADE)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let Some(hdr) = ctx.texture("hdr").cloned() else {
			return PassAction::Skip;
		};
		// The table, once it is loaded; until then the picture is graded
		// without it.
		let mut size = 0.0;
		let mut table = hdr.clone();
		if !self.lut.is_empty()
			&& let Some(id) = ZPath::new(&self.lut)
				.ok()
				.and_then(|path| ctx.world.get_resource::<AssetRegistry>()?.id_of(&path))
		{
			ctx.cache.request_texture(id);
			if let Some(texture) = ctx.cache.texture(id) {
				table = texture.view.clone();
				size = self.lut_size;
			}
		}
		let [gr, gg, gb] = self.gain;
		let [lr, lg, lb] = self.lift;
		let [mr, mg, mb] = self.gamma;
		let numbers = [
			[self.temperature, self.tint, self.contrast, self.saturation],
			[gr, gg, gb, self.exposure],
			[lr, lg, lb, size],
			[mr, mg, mb, self.lut_strength],
		];
		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::COLOR_GRADE,
				entry: "fs_main",
				format: FORMAT,
				inputs: &[In::Color(&hdr), In::Color(&table)],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "color grade")
	}
}
