//! The passes of the engine.
//!
//! [`register`] puts them in a [`PassRegistry`]; `zenith-renderer` does it
//! for its own registry at start.

pub mod aerial_perspective;
pub mod ao;
pub mod atmosphere;
pub mod auto_exposure;
pub mod bloom;
pub mod bokeh;
pub mod bounced_light;
pub mod cmaa2;
pub mod color_grade;
pub mod contact_shadows;
pub mod debug_mesh;
pub mod debug_view;
pub mod decals;
pub mod depth_of_field;
pub mod depth_prepass;
pub mod editor;
pub mod environment_light;
pub mod fog;
pub mod fullscreen;
pub mod fxaa;
pub mod inputs;
pub mod last_frame;
pub mod light_cull;
pub mod light_heatmap;
pub mod light_probes;
pub mod light_shadows;
pub mod lines;
pub mod motion_blur;
pub mod occlusion;
pub mod opaque;
pub mod outline;
pub mod output;
pub mod pick;
pub mod reflections;
pub mod resolve;
pub mod scene;
pub mod scene_color;
pub mod shadow;
pub mod shadow_tiles;
pub mod shared_light_field;
pub mod sky;
pub mod smaa;
pub mod sprites;
pub mod taa;
pub mod tonemap;
pub mod transparent;
pub mod volumetric_fog;

use crate::graph::PassRegistry;

/// Registers the passes of the engine.
pub fn register(passes: &mut PassRegistry) {
	passes.register::<inputs::InputCamera>();
	passes.register::<inputs::InputMeshes>();
	passes.register::<inputs::InputLights>();
	passes.register::<inputs::InputEnvironment>();
	passes.register::<shadow::Shadow>();
	passes.register::<light_shadows::LightShadows>();
	passes.register::<contact_shadows::ContactShadows>();
	passes.register::<environment_light::EnvironmentLight>();
	passes.register::<last_frame::LastFrame>();
	passes.register::<light_probes::LightProbes>();
	passes.register::<bounced_light::BouncedLight>();
	passes.register::<shared_light_field::SharedLightField>();
	passes.register::<reflections::Reflections>();
	passes.register::<decals::Decals>();
	passes.register::<atmosphere::Atmosphere>();
	passes.register::<atmosphere::SharedAtmosphere>();
	passes.register::<aerial_perspective::AerialPerspective>();
	passes.register::<sky::Sky>();
	passes.register::<scene_color::SceneColor>();
	passes.register::<transparent::Transparent>();
	passes.register::<inputs::InputSprites>();
	passes.register::<sprites::Sprites>();
	passes.register::<opaque::Opaque>();
	passes.register::<depth_prepass::DepthPrepass>();
	passes.register::<light_cull::LightCull>();
	passes.register::<light_heatmap::LightHeatmap>();
	passes.register::<occlusion::OcclusionCull>();
	passes.register::<tonemap::Tonemap>();
	passes.register::<resolve::Resolve>();
	passes.register::<pick::Pick>();
	passes.register::<outline::SelectionOutline>();
	passes.register::<auto_exposure::AutoExposure>();
	passes.register::<ao::Ao>();
	passes.register::<bloom::Bloom>();
	passes.register::<bokeh::Bokeh>();
	passes.register::<depth_of_field::DepthOfFieldPass>();
	passes.register::<motion_blur::MotionBlur>();
	passes.register::<color_grade::ColorGrade>();
	passes.register::<fog::Fog>();
	passes.register::<volumetric_fog::VolumetricFog>();
	passes.register::<fxaa::Fxaa>();
	passes.register::<smaa::Smaa>();
	passes.register::<cmaa2::Cmaa2>();
	passes.register::<taa::Taa>();
	passes.register::<output::Output>();
	passes.register::<lines::Lines>();
	passes.register::<debug_view::DebugTap>();
	passes.register::<debug_view::DebugView>();
	passes.register::<editor::Grid>();
	passes.register::<editor::Gizmos>();
	passes.register::<editor::Outline>();
}
