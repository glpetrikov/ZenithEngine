//! `zenith.opaque`: draws the opaque and masked meshes into an HDR texture
//! with a depth buffer.
//!
//! It is lit by the lights, the environment and the shadow map it is given
//! (see `standard.wgsl`). A mesh or a material that is not loaded yet is not
//! drawn.

use zenith_error::ZResult;

use super::scene::MeshDraw;
use crate::graph::{
	ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
	PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
};

const DEFAULT_CLEAR: [f32; 4] = [0.1, 0.2, 0.5, 1.0];

pub struct Opaque {
	clear: [f32; 4],
	draw: MeshDraw,
}

impl Default for Opaque {
	fn default() -> Self {
		Self {
			clear: DEFAULT_CLEAR,
			draw: MeshDraw::new(false),
		}
	}
}

impl RenderPass for Opaque {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.opaque", "Opaque", PassCategory::Geometry)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			.input(InputDesc::read("shadow_map", SlotKind::Depth).optional())
			.input(InputDesc::read("light_shadows", SlotKind::Depth).optional())
			.input(InputDesc::read("contact_shadows", SlotKind::Color).optional())
			// The output of `zenith.ao`: how much of the sky each pixel sees.
			.input(InputDesc::read("ao", SlotKind::Color).optional())
			// That of `zenith.bounced_light`: it takes the place of the light of the
			// sky.
			.input(InputDesc::read("bounced_light", SlotKind::Color).optional())
			// That of `zenith.reflections`: it takes the place of the sky in what is
			// mirrored.
			.input(InputDesc::read("reflections", SlotKind::Color).optional())
			// That of `zenith.decals`: what lies on the surfaces.
			.input(InputDesc::read("decals", SlotKind::data(data::DECALS)).optional())
			.input(InputDesc::read("environment_light", SlotKind::data(data::ENVIRONMENT_LIGHT)).optional())
			.input(InputDesc::read("light_grid", SlotKind::Buffer).optional())
			// The depth of the pre-pass, if it is linked: then this pass draws the
			// front-most pixel of each mesh only. Without it, it makes its own.
			.input(InputDesc::write("depth", SlotKind::Depth).optional())
			.output(OutputDesc::create(
				"color",
				SlotKind::Color,
				TextureDesc::HDR.with_msaa(),
			))
			.output(OutputDesc::pass_through_or_create(
				"depth",
				SlotKind::Depth,
				"depth",
				TextureDesc::DEPTH.with_msaa(),
			))
			.param(ParamDesc::color("clear_color", DEFAULT_CLEAR).tooltip("What the scene is cleared to"))
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.clear = params.vec4("clear_color").unwrap_or(DEFAULT_CLEAR);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.draw.init(ctx)
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.draw.prepare(ctx)
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.draw.exec(ctx, "opaque", self.clear)
	}
}
