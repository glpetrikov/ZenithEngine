//! `zenith.bokeh`: the blur of a lens that is not focused, with the shape of
//! its aperture: bright out-of-focus lights become discs (or polygons).
//!
//! The blur of each pixel comes from the thin lens equation: the focus
//! distance, the focal length and the f-stop of the camera, and the distance of
//! the pixel from the depth. This is one layer: a blurred thing in front does
//! not spread over a sharp one behind it; the full depth of field is stage 15.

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

/// The out-of-focus part of the picture at a half, a quarter and an eighth of
/// its size.
#[derive(Default)]
struct Smaller([Scratch; 3]);

pub struct Bokeh {
	focus_distance: f32,
	focal_length: f32,
	f_stop: f32,
	sensor_width: f32,
	max_radius: f32,
	samples: f32,
	blades: f32,
	rotation: f32,
	highlights: f32,
	steps: Steps,
}

impl Default for Bokeh {
	fn default() -> Self {
		Self {
			focus_distance: 5.0,
			focal_length: 50.0,
			f_stop: 2.8,
			sensor_width: 36.0,
			max_radius: 24.0,
			samples: 48.0,
			blades: 0.0,
			rotation: 0.0,
			highlights: 1.0,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Bokeh {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.bokeh", "Bokeh", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("focus_distance", 5.0)
					.range(0.1, 10000.0)
					.tooltip("What is this far from the camera (meters) is sharp"),
			)
			.param(
				ParamDesc::float("focal_length", 50.0)
					.range(8.0, 400.0)
					.tooltip("Millimeters: longer blurs more"),
			)
			.param(
				ParamDesc::float("f_stop", 2.8)
					.range(0.7, 32.0)
					.tooltip("The aperture: lower is wider and blurs more"),
			)
			.param(
				ParamDesc::float("sensor_width", 36.0)
					.range(5.0, 70.0)
					.tooltip("Millimeters: 36 is a full frame sensor"),
			)
			.param(
				ParamDesc::float("max_radius", 24.0)
					.range(1.0, 64.0)
					.tooltip("The biggest blur, in pixels"),
			)
			.param(
				ParamDesc::int("samples", 48)
					.range(8.0, 256.0)
					.tooltip("Samples in each disc"),
			)
			.param(
				ParamDesc::int("blades", 0)
					.range(0.0, 12.0)
					.tooltip("The blades of the aperture: 0 is a circle, 5 or 6 a polygon"),
			)
			.param(
				ParamDesc::float("rotation", 0.0)
					.range(0.0, std::f64::consts::TAU)
					.tooltip("Turns the polygon, in radians"),
			)
			.param(
				ParamDesc::float("highlights", 1.0)
					.range(0.0, 64.0)
					.tooltip("How much brighter samples weigh: more makes lights into clearer discs"),
			)
	}

	#[allow(clippy::cast_precision_loss)] // small counts
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		self.focus_distance = float("focus_distance", 5.0).max(0.01);
		self.focal_length = float("focal_length", 50.0).max(1.0);
		self.f_stop = float("f_stop", 2.8).max(0.1);
		self.sensor_width = float("sensor_width", 36.0).max(1.0);
		self.max_radius = float("max_radius", 24.0).clamp(1.0, 128.0);
		self.samples = params.int("samples").unwrap_or(48).clamp(8, 256) as f32;
		self.blades = params.int("blades").unwrap_or(0).clamp(0, 12) as f32;
		self.rotation = float("rotation", 0.0);
		self.highlights = float("highlights", 1.0).max(0.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::BOKEH).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::BOKEH)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let (Some(hdr), Some(depth), Some(camera), Some((width, height))) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("hdr"),
		) else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let textures = &mut ctx.view_state::<Smaller>().0;
		let [half, quarter, eighth] = [0, 1, 2].map(|i| {
			let by = 2 << i;
			textures[i].view(device, FORMAT, (width.div_ceil(by), height.div_ceil(by)))
		});
		let numbers = [
			[self.focus_distance, self.focal_length, self.f_stop, self.sensor_width],
			[self.max_radius, self.samples, self.blades, self.rotation],
			[self.highlights, 0.0, 0.0, 0.0],
		];
		let mut steps = std::mem::take(&mut self.steps);
		let mut ok = true;
		// The smaller pictures a step reads; the picture itself stands in for
		// the ones it does not.
		for (entry, smaller, target) in [
			("down_first", [&hdr, &hdr, &hdr], Target::View(half.clone(), true)),
			("down", [&half, &hdr, &hdr], Target::View(quarter.clone(), true)),
			("down", [&quarter, &hdr, &hdr], Target::View(eighth.clone(), true)),
			("fs_main", [&half, &quarter, &eighth], Target::Slot("color")),
		] {
			ok &= steps.add(
				ctx,
				&StepDesc {
					shader: shaders::BOKEH,
					entry,
					format: FORMAT,
					inputs: &[
						In::Color(&hdr),
						In::Depth(&depth),
						In::Uniform(&camera.buffer),
						In::Color(smaller[0]),
						In::Color(smaller[1]),
						In::Color(smaller[2]),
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
		self.steps.run(ctx, "bokeh")
	}
}
