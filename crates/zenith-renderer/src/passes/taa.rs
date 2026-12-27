//! `zenith.taa`: temporal anti-aliasing.
//!
//! Every frame the camera is moved by a fraction of a pixel (a Halton
//! sequence), so the pixels see a different part of the picture each time; the
//! result is blended with the last frame, moved along the motion vectors, and
//! the history is clipped into the colors around the pixel so that it cannot
//! ghost.
//!
//! The motion vectors are the `velocity` of the G-buffer (`zenith.resolve`
//! gives them as `resolved_velocity`): how far each pixel moved on the screen
//! since the last frame, in units of the picture, with the jitter taken off.
//! Motion blur reads the same ones. Where nothing was drawn (the sky) the
//! motion is made out of the turn of the camera.
//!
//! What is see-through is not in the velocity: `motion` of `zenith.motion` says
//! how it moved. Without it, it goes with what is behind it.
//!
//! The history is a texture of the pass, not the `color` it gives out: what
//! comes after (a bloom, a depth of field) may draw into that one, and would
//! pile up in the history frame by frame.
//!
//! The pass writes the jittered camera into the buffer of the view in
//! `prepare`; all passes of the frame draw with it.

use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, StepDesc, Steps, Target},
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

#[derive(Default)]
struct TaaState {
	jitter: Jitter,
	history: Option<History>,
}

/// The picture of the last frame, before anything drew over it.
struct History {
	size: (u32, u32),
	view: wgpu::TextureView,
}

impl History {
	fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
		let texture = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("Zenith TAA History"),
			size: wgpu::Extent3d {
				width: size.0,
				height: size.1,
				depth_or_array_layers: 1,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: FORMAT,
			usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
			view_formats: &[],
		});
		Self {
			size,
			view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
		}
	}
}

pub struct Taa {
	feedback: f32,
	sharpness: f32,
	samples: u32,
	jitter_scale: f32,
	steps: Steps,
	no_motion: Option<wgpu::TextureView>,
	/// The history of the view of this frame.
	history: Option<wgpu::TextureView>,
}

impl Default for Taa {
	fn default() -> Self {
		Self {
			feedback: 0.92,
			sharpness: 0.15,
			samples: 8,
			jitter_scale: 1.0,
			steps: Steps::default(),
			no_motion: None,
			history: None,
		}
	}
}

impl RenderPass for Taa {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.taa", "TAA", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("velocity", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("motion", SlotKind::Color).optional())
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("feedback", 0.92)
					.range(0.0, 0.99)
					.tooltip("The share of the last frames kept: more is smoother and trails more"),
			)
			.param(
				ParamDesc::float("sharpness", 0.15)
					.range(0.0, 1.0)
					.tooltip("Brings back the detail that the blending takes"),
			)
			.param(
				ParamDesc::int("samples", 8)
					.range(2.0, 16.0)
					.tooltip("How many positions of the jitter before they repeat"),
			)
			.param(
				ParamDesc::float("jitter_scale", 1.0)
					.range(0.0, 2.0)
					.tooltip("How far the camera is moved, in pixels; 0 turns the jitter off"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.feedback = params.float("feedback").unwrap_or(0.92).clamp(0.0, 0.99);
		self.sharpness = params.float("sharpness").unwrap_or(0.15).clamp(0.0, 1.0);
		self.samples = u32::try_from(params.int("samples").unwrap_or(8))
			.unwrap_or(8)
			.clamp(2, 16);
		self.jitter_scale = params.float("jitter_scale").unwrap_or(1.0).clamp(0.0, 2.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		for name in [shaders::TAA, shaders::BRIGHTNESS] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		self.no_motion = Some(temporal::no_motion(ctx));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let (Some(hdr), Some(velocity), Some(depth), Some(camera), Some(size), Some(motion)) = (
			ctx.texture("hdr").cloned(),
			ctx.texture("velocity").cloned(),
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("hdr"),
			ctx.texture("motion").or(self.no_motion.as_ref()).cloned(),
		) else {
			return PassAction::Skip;
		};
		let device = ctx.device;

		let mut jitter = std::mem::take(&mut ctx.view_state::<TaaState>().jitter);
		jitter.next(ctx, size, self.samples, self.jitter_scale, 0.0);
		let state = ctx.view_state::<TaaState>();
		state.jitter = jitter;
		let has_history = state.history.as_ref().is_some_and(|history| history.size == size);
		if !has_history {
			state.history = Some(History::new(device, size));
		}
		self.history = state.history.as_ref().map(|history| history.view.clone());
		let history = self
			.history
			.clone()
			.filter(|_| has_history)
			.unwrap_or_else(|| hdr.clone());
		let numbers = [[self.feedback, self.sharpness, f32::from(u8::from(has_history)), 0.0]];
		let mut steps = std::mem::take(&mut self.steps);
		let Some(gray) = temporal::add_brightness(ctx, &mut steps, &hdr) else {
			return PassAction::Skip;
		};
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::TAA,
				entry: "fs_main",
				format: FORMAT,
				inputs: &[
					In::Color(&hdr),
					In::Color(&history),
					In::Color(&velocity),
					In::Depth(&depth),
					In::Uniform(&camera.buffer),
					In::Color(&motion),
					In::Color(&gray),
				],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.steps = steps;
		if ok { PassAction::Run } else { PassAction::Skip }
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "taa")?;
		let (Some(color), Some(history)) = (ctx.texture("color"), &self.history) else {
			return Err(ZenithError::Other("taa: the color is not bound".into()));
		};
		let (color, history) = (color.texture(), history.texture());
		ctx.encoder
			.copy_texture_to_texture(color.as_image_copy(), history.as_image_copy(), history.size());
		Ok(())
	}
}
