//! `zenith.contact_shadows`: the shadows of small things right beside them,
//! from a short march through the depth of the picture toward the sun.
//!
//! It reads the depth of the pre-pass, so it is between `zenith.depth_prepass`
//! and `zenith.opaque`, which takes the darker one of this and the shadow map.
//! It is for the light that has the shadow map: the first directional light
//! that casts shadows.

use glam::{Mat4, Vec3};
use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	inputs::{CameraData, LightsData},
	shadow::float_of,
};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The note on the texture: it was drawn this frame.
#[derive(Clone, Copy, Debug)]
pub struct ContactShadowInfo;

/// One depth a pixel of a multisampled picture.
#[derive(Default)]
struct FirstSample(Scratch);

pub struct ContactShadows {
	length: f32,
	thickness: f32,
	bias: f32,
	samples: f32,
	intensity: f32,
	distance: f32,
	pass: Steps,
}

impl Default for ContactShadows {
	fn default() -> Self {
		Self {
			length: 0.2,
			thickness: 0.15,
			bias: 0.002,
			samples: 16.0,
			intensity: 1.0,
			distance: 60.0,
			pass: Steps::default(),
		}
	}
}

impl RenderPass for ContactShadows {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.contact_shadows", "Contact Shadows", PassCategory::Lighting)
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::create(
				"contact_shadows",
				SlotKind::Color,
				TextureDesc::view(FORMAT),
			))
			.param(
				ParamDesc::float("length", 0.2)
					.range(0.0, 5.0)
					.tooltip("How far toward the sun a pixel looks for something in the way, in meters"),
			)
			.param(
				ParamDesc::float("thickness", 0.15)
					.range(0.001, 5.0)
					.tooltip("How thick things are taken to be: the picture has only their front"),
			)
			.param(
				ParamDesc::float("bias", 0.002)
					.range(0.0, 0.1)
					.tooltip("How far behind a surface counts as behind it, in meters"),
			)
			.param(
				ParamDesc::int("samples", 16)
					.range(1.0, 64.0)
					.tooltip("Looks at the depth for a pixel"),
			)
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 1.0)
					.tooltip("How dark the shadows are; 0 turns the pass off"),
			)
			.param(
				ParamDesc::float("distance", 60.0)
					.range(1.0, 1000.0)
					.tooltip("How far from the camera there are contact shadows"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, or: f32| params.float(name).unwrap_or(or);
		self.length = float("length", 0.2).max(0.0);
		self.thickness = float("thickness", 0.15).max(0.001);
		self.bias = float("bias", 0.002).max(0.0);
		self.samples = float_of(params.int("samples"), 16.0).clamp(1.0, 64.0);
		self.intensity = float("intensity", 1.0).clamp(0.0, 1.0);
		self.distance = float("distance", 60.0).max(1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::CONTACT_SHADOWS).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::CONTACT_SHADOWS)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pass.clear();
		let (Some(mut depth), Some(camera), Some(size)) = (
			ctx.texture("depth").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture_size("depth"),
		) else {
			return PassAction::Skip;
		};
		// Without the note the passes that read it light without it.
		let sun = ctx
			.data::<LightsData>("lights")
			.and_then(|lights| lights.uniform.shadow_direction());
		let (Some(sun), true) = (sun, self.intensity > 0.0 && self.length > 0.0) else {
			return PassAction::Skip;
		};
		let to_sun: Vec3 = -Mat4::from_cols_array_2d(&camera.uniform.view)
			.transform_vector3(sun)
			.normalize_or_zero();
		let mut steps = std::mem::take(&mut self.pass);
		let mut ok = true;
		if ctx.texture_samples("depth").unwrap_or(1) > 1 {
			let format = wgpu::TextureFormat::R32Float;
			let device = ctx.device;
			let single = ctx.view_state::<FirstSample>().0.view(device, format, size);
			ok = steps.add(
				ctx,
				&StepDesc {
					shader: shaders::CONTACT_SHADOWS,
					entry: "first_sample",
					format,
					inputs: &[In::DepthMs(&depth)],
					params: &[],
					additive: false,
				},
				Target::View(single.clone(), false),
			);
			depth = single;
		}
		ok = ok
			&& steps.add(
				ctx,
				&StepDesc {
					shader: shaders::CONTACT_SHADOWS,
					entry: "march",
					format: FORMAT,
					inputs: &[In::Unfiltered(&depth), In::Uniform(&camera.buffer)],
					params: &[
						to_sun.extend(self.length).to_array(),
						[self.thickness, self.bias, self.samples, self.intensity],
						[self.distance, 0.0, 0.0, 0.0],
					],
					additive: false,
				},
				Target::Slot("contact_shadows"),
			);
		self.pass = steps;
		if !ok {
			return PassAction::Skip;
		}
		ctx.set_note("contact_shadows", ContactShadowInfo);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.pass.run(ctx, "contact shadows")
	}
}
