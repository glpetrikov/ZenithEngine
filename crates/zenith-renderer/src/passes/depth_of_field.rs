//! `zenith.depth_of_field`: what the camera is not focused on is blurred, in
//! front of the focus and behind it.
//!
//! The settings are those of the camera ([`DepthOfField`]); a camera without
//! them has no blur and the node costs nothing. For a view that has no entity
//! (the camera of an editor), the node has settings of its own.
//!
//! The near and the far field are blurred apart, at half the size: a sharp
//! thing does not bleed into the background, and a blurred thing in front goes
//! over what is sharp behind it. What has no depth (glass) is blurred like the
//! thing behind it. `zenith.bokeh` is the simpler one: one layer at full size.
//!
//! [`DepthOfField`]: crate::components::DepthOfField

use web_time::Instant;
use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	inputs::CameraData,
};
use crate::{
	components::{BlurQuality, Lens},
	extract::{ExtractedFocus, ViewFocus},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind,
	},
	prepare::PreparedViews,
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DISTANCE: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const RADIUS: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// The side of a square of the widest near blur, in pixels of the half size: as
/// in the shader.
const TILE: u32 = 8;

#[derive(Default)]
struct DofView {
	/// The distance in focus, of this frame and of the one before, by turns.
	focus: [Scratch; 2],
	turn: usize,
	last: Option<Instant>,
	setup: Scratch,
	tiles: Scratch,
	reach: Scratch,
	far: Scratch,
	near: Scratch,
	far_filled: Scratch,
	near_filled: Scratch,
}

pub struct DepthOfFieldPass {
	/// The settings of the node, for a view without its own.
	own: Option<ExtractedFocus>,
	focus_speed: f32,
	steps: Steps,
}

impl Default for DepthOfFieldPass {
	fn default() -> Self {
		Self {
			own: None,
			focus_speed: 6.0,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for DepthOfFieldPass {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.depth_of_field", "Depth of Field", PassCategory::Post)
			.input(InputDesc::write("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::pass_through("hdr", SlotKind::Color, "hdr"))
			.param(
				ParamDesc::bool("enabled", false)
					.tooltip("Blur for views whose camera has no DepthOfField, by the numbers here"),
			)
			.param(
				ParamDesc::float("focus_distance", 5.0)
					.range(0.0, 10000.0)
					.tooltip("What is this far from the camera (meters) is sharp; 0 is the middle of the picture"),
			)
			.param(
				ParamDesc::float("focus_speed", 6.0)
					.range(0.0, 100.0)
					.tooltip("How fast the focus follows the middle of the picture; 0 is at once"),
			)
			.param(
				ParamDesc::float("f_stop", 2.8)
					.range(0.7, 32.0)
					.tooltip("The aperture: lower is wider and blurs more"),
			)
			.param(
				ParamDesc::float("focal_length", 0.0)
					.range(0.0, 400.0)
					.tooltip("Millimeters: longer blurs more. 0 is the one of the field of view"),
			)
			.param(
				ParamDesc::float("sensor_width", 36.0)
					.range(5.0, 70.0)
					.tooltip("Millimeters: 36 is a full frame sensor"),
			)
			.param(
				ParamDesc::float("max_radius", 24.0)
					.range(2.0, 64.0)
					.tooltip("The widest blur, in pixels"),
			)
			.param(
				ParamDesc::enumeration("quality", &["low", "medium", "high"], "medium")
					.tooltip("The samples of a blur: 24, 48 or 96"),
			)
			.param(
				ParamDesc::int("blades", 0)
					.range(0.0, 12.0)
					.tooltip("The blades of the aperture: 0 is a circle, 5 or 6 a polygon"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		self.focus_speed = float("focus_speed", 6.0).max(0.0);
		let distance = float("focus_distance", 5.0);
		let focal_length = float("focal_length", 0.0);
		self.own = params.bool("enabled").unwrap_or(false).then(|| ExtractedFocus {
			distance: (distance > 0.0).then_some(distance),
			lens: Lens::Physical {
				f_stop: float("f_stop", 2.8),
				focal_length: (focal_length > 0.0).then_some(focal_length),
				sensor_width: float("sensor_width", 36.0),
			},
			max_radius: float("max_radius", 24.0),
			quality: match params.str("quality") {
				Some("low") => BlurQuality::Low,
				Some("high") => BlurQuality::High,
				_ => BlurQuality::Medium,
			},
			blades: u32::try_from(params.int("blades").unwrap_or(0)).unwrap_or(0),
		});
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::DEPTH_OF_FIELD).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DEPTH_OF_FIELD)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let key = ctx.view.key;
		let focus = ctx.world.get_resource::<ViewFocus>().and_then(|views| views.get(key));
		let Some(focus) = focus.cloned().or_else(|| self.own.clone()) else {
			return PassAction::Skip;
		};
		let (Some(hdr), Some(depth), Some(camera), Some((width, height)), Some(format)) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("hdr"),
			ctx.texture_format("hdr"),
		) else {
			return PassAction::Skip;
		};
		let Some(projection) = ctx
			.world
			.get_resource::<PreparedViews>()
			.and_then(|views| views.get(key))
			.map(|view| view.uniform.proj)
		else {
			return PassAction::Skip;
		};
		// A parallel projection has no lens (the last row of the matrix is that
		// of a perspective only if the depth divides).
		if projection[2][3] == 0.0 {
			return PassAction::Skip;
		}

		let device = ctx.device;
		let now = Instant::now();
		let view = ctx.view_state::<DofView>();
		let passed = view.last.map(|last| now.duration_since(last).as_secs_f32());
		view.last = Some(now);
		view.turn = 1 - view.turn;
		let turn = view.turn;
		let known = view.focus[1 - turn].is_kept((1, 1));
		// The share of the way to a new distance that is gone in this frame. A
		// blur that was off starts in focus.
		let share = match passed {
			Some(passed) if known && self.focus_speed > 0.0 && passed < 1.0 => 1.0 - (-passed * self.focus_speed).exp(),
			_ => 1.0,
		};
		let half = (width.div_ceil(2), height.div_ceil(2));
		let squares = (half.0.div_ceil(TILE), half.1.div_ceil(TILE));
		let before = view.focus[1 - turn].view(device, DISTANCE, (1, 1));
		let focused = view.focus[turn].view(device, DISTANCE, (1, 1));
		let setup = view.setup.view(device, FORMAT, half);
		let tiles = view.tiles.view(device, RADIUS, squares);
		let reach = view.reach.view(device, RADIUS, squares);
		let far = view.far.view(device, FORMAT, half);
		let near = view.near.view(device, FORMAT, half);
		let far_filled = view.far_filled.view(device, FORMAT, half);
		let near_filled = view.near_filled.view(device, FORMAT, half);

		let numbers = numbers(&focus, share, projection[0][0]);
		let own = |view: &wgpu::TextureView| Target::View(view.clone(), true);
		let mut steps = std::mem::take(&mut self.steps);
		let mut ok = true;
		// The entry, its target and format, the distance it reads, and the two
		// textures; what a step does not use is there to fill the place.
		for (entry, target, format, focus, a, b) in [
			("focus", own(&focused), DISTANCE, &before, &hdr, &hdr),
			("setup", own(&setup), FORMAT, &focused, &hdr, &hdr),
			("near_tiles", own(&tiles), RADIUS, &focused, &setup, &hdr),
			("near_reach", own(&reach), RADIUS, &focused, &tiles, &hdr),
			("far_field", own(&far), FORMAT, &focused, &setup, &reach),
			("near_field", own(&near), FORMAT, &focused, &setup, &reach),
			("fill_far", own(&far_filled), FORMAT, &focused, &far, &setup),
			("fill_near", own(&near_filled), FORMAT, &focused, &near, &reach),
			(
				"composite",
				Target::Over("hdr"),
				format,
				&focused,
				&far_filled,
				&near_filled,
			),
		] {
			// The last step draws into the picture and cannot read it.
			let source = if entry == "composite" { a } else { &hdr };
			ok &= steps.add(
				ctx,
				&StepDesc {
					shader: shaders::DEPTH_OF_FIELD,
					entry,
					format,
					inputs: &[
						In::Color(source),
						In::Depth(&depth),
						In::Uniform(&camera.buffer),
						In::Unfiltered(focus),
						In::Color(a),
						In::Color(b),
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
		self.steps.run(ctx, "depth of field")
	}
}

/// The numbers of the shader. `zoom` is how much the projection stretches x.
#[allow(clippy::cast_precision_loss)] // small numbers
fn numbers(focus: &ExtractedFocus, share: f32, zoom: f32) -> [[f32; 4]; 3] {
	let samples = match focus.quality {
		BlurQuality::Low => 24.0,
		BlurQuality::Medium => 48.0,
		BlurQuality::High => 96.0,
	};
	let lens = match focus.lens {
		Lens::Physical {
			f_stop,
			focal_length,
			sensor_width,
		} => {
			let sensor = sensor_width.max(1.0);
			// The picture is as wide as the sensor.
			let focal = focal_length.unwrap_or(0.5 * sensor * zoom).max(1.0);
			[0.0, focal, f_stop.max(0.1), sensor]
		}
		Lens::Plain { sharp, full } => {
			let sharp = sharp.max(0.0);
			[1.0, sharp, full.max(sharp), 0.0]
		}
	};
	[
		// 0 stands for the middle of the picture.
		[
			focus.distance.map_or(0.0, |distance| distance.max(0.01)),
			share,
			0.0,
			0.0,
		],
		lens,
		[
			focus.max_radius.clamp(2.0, 64.0),
			samples,
			focus.blades.min(12) as f32,
			0.0,
		],
	]
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_focal_length_follows_the_field_of_view_unless_it_is_given() {
		let focus = |focal_length| ExtractedFocus {
			distance: None,
			lens: Lens::Physical {
				f_stop: 2.0,
				focal_length,
				sensor_width: 36.0,
			},
			max_radius: 500.0,
			quality: BlurQuality::Low,
			blades: 0,
		};
		// 90 degrees across: the sensor is twice as wide as it is far away.
		let [middle, lens, blur] = numbers(&focus(None), 0.5, 1.0);
		assert_eq!(middle, [0.0, 0.5, 0.0, 0.0]);
		assert_eq!(lens, [0.0, 18.0, 2.0, 36.0]);
		assert_eq!(blur, [64.0, 24.0, 0.0, 0.0], "the radius has a bound");
		assert_eq!(numbers(&focus(Some(85.0)), 0.5, 1.0)[1][1], 85.0);
	}
}
