//! The shaders of the renderer: WESL, found by name.
//!
//! A pass asks for a shader by name (`Zenith/standard`) and does not care
//! where its text comes from. The engine keeps a copy of its own shaders
//! ([`ENGINE`]) to write them into a project ([`project`]) and to stand in for
//! one that is missing or broken. [`ShaderSources`] holds the text the cache
//! compiles from: the engine's copies, then what the project has over them.
//! [`compile`](compile::compile) turns WESL into checked WGSL.

pub mod compile;
pub mod project;

use std::collections::BTreeMap;

/// The standard material.
pub const STANDARD: &str = "Zenith/standard";
/// How a surface gives light back.
pub const BRDF: &str = "Zenith/brdf";
/// The material, and what its textures say about a point.
pub const SURFACE: &str = "Zenith/surface";
/// Another exposure for each part of the picture.
pub const LOCAL_EXPOSURE: &str = "Zenith/local_exposure";
/// The light of a rectangle, a disc and a tube on a surface.
pub const AREA_LIGHT: &str = "Zenith/area_light";
/// The table of [`AREA_LIGHT`], made by `examples/fit_ltc.rs`.
pub const AREA_LIGHT_TABLE: &[u8] = include_bytes!("ltc.bin");
/// The tone mapping of an HDR picture.
pub const TONEMAP: &str = "Zenith/tonemap";
/// The depth of the meshes seen from a light.
pub const SHADOW: &str = "Zenith/shadow";
/// How a shadow map is read, for the shaders that are lit.
pub const SHADOWS: &str = "Zenith/shadows";
/// The shadows of small things, from the depth of the picture.
pub const CONTACT_SHADOWS: &str = "Zenith/contact_shadows";
/// The light of the sky, made ready for shading (compute).
pub const ENVIRONMENT: &str = "Zenith/environment";
/// The voxels and the probes with the bounced light, as the shaders read them.
pub const PROBES: &str = "Zenith/probes";
/// The meshes as voxels.
pub const VOXELIZE: &str = "Zenith/voxelize";
/// How far the next thing is from each voxel (compute).
pub const VOXEL_GAPS: &str = "Zenith/voxel_gaps";
/// The light the probes know (compute).
pub const PROBE_FILL: &str = "Zenith/probe_fill";
/// The bounced light of each pixel.
pub const BOUNCED_LIGHT: &str = "Zenith/bounced_light";
/// What glossy surfaces mirror.
/// The pictures of the reflection probes, as a surface mirrors them.
pub const MIRROR_PROBES: &str = "Zenith/mirror_probes";
pub const REFLECTIONS: &str = "Zenith/reflections";
/// The six views of a reflection probe as one picture (compute).
pub const PROBE_PICTURE: &str = "Zenith/probe_picture";
/// The sky.
pub const SKY: &str = "Zenith/sky";
/// The air around the planet, for the shaders that look through it.
pub const AIR: &str = "Zenith/air";
/// The tables of the atmosphere (compute).
pub const ATMOSPHERE: &str = "Zenith/atmosphere";
/// The air between the eye and what is far away.
pub const AERIAL: &str = "Zenith/aerial";
/// The decals (`zenith.decals`).
pub const DECALS: &str = "Zenith/decals";
/// Sprites.
pub const SPRITE: &str = "Zenith/sprite";
/// Lines (`DebugDraw`, and the grid, the gizmos and the outline of the editor).
pub const LINES: &str = "Zenith/lines";
/// The sorting of the lights into a grid (a compute shader).
pub const LIGHT_CULL: &str = "Zenith/light_cull";
/// What a debug view shows, as colors.
pub const DEBUG_VIEW: &str = "Zenith/debug_view";
/// The debug views that draw the meshes again.
pub const DEBUG_MESH: &str = "Zenith/debug_mesh";
/// Fast approximate anti-aliasing.
pub const FXAA: &str = "Zenith/fxaa";
/// Morphological anti-aliasing.
pub const SMAA: &str = "Zenith/smaa";
/// Conservative morphological anti-aliasing (with a compute step).
pub const CMAA2: &str = "Zenith/cmaa2";
/// Motion blur.
pub const MOTION_BLUR: &str = "Zenith/motion_blur";
/// Bokeh (the blur of a lens).
pub const BOKEH: &str = "Zenith/bokeh";
/// Depth of field, in front of the focus and behind it.
pub const DEPTH_OF_FIELD: &str = "Zenith/depth_of_field";
/// Color grading.
pub const COLOR_GRADE: &str = "Zenith/color_grade";
/// Ambient occlusion (GTAO).
pub const AO: &str = "Zenith/ao";
/// Exponential height fog.
pub const FOG: &str = "Zenith/fog";
/// Fog with the light of the sun and the lamps in it (compute).
pub const VOLUMETRIC_FOG: &str = "Zenith/volumetric_fog";
/// Temporal anti-aliasing.
pub const TAA: &str = "Zenith/taa";
/// What the passes that go on with the last frame share.
pub const TEMPORAL: &str = "Zenith/temporal";
/// Scales the picture up from fewer pixels (`zenith.upscale`).
pub const UPSCALE: &str = "Zenith/upscale";
/// What makes the middle of a picture gray, in one pixel.
pub const BRIGHTNESS: &str = "Zenith/brightness";
/// `zenith.film`: the mean of the pictures of a frame.
pub const FILM: &str = "Zenith/film";
/// Bloom and lens effects.
pub const BLOOM: &str = "Zenith/bloom";
pub const LENS_FLARE: &str = "Zenith/lens_flare";
pub const SUN_PROBE: &str = "Zenith/sun_probe";
/// Automatic exposure (compute).
pub const AUTO_EXPOSURE: &str = "Zenith/auto_exposure";
/// The debug picture of the grid of lights.
pub const LIGHT_HEATMAP: &str = "Zenith/light_heatmap";
/// The vertices of a model in its pose (compute).
pub const SKIN: &str = "Zenith/skin";
/// The depth pre-pass and the thin G-buffer.
pub const DEPTH_PREPASS: &str = "Zenith/depth_prepass";
/// One depth per pixel from a multisampled depth texture.
pub const DEPTH_RESOLVE: &str = "Zenith/depth_resolve";
/// Occlusion culling of instances against the depth of the last frame.
pub const OCCLUSION_CULL: &str = "Zenith/occlusion_cull";
/// A level of the pyramid of the depth.
pub const HIZ_BUILD: &str = "Zenith/hiz_build";
/// One sample a pixel from the multisampled normal, velocity and entity id.
pub const GBUFFER_RESOLVE: &str = "Zenith/gbuffer_resolve";
/// The frame around the selected entities.
pub const OUTLINE: &str = "Zenith/outline";
/// Where the selected entities are, seen or not.
pub const OUTLINE_MASK: &str = "Zenith/outline_mask";
/// The structs the shaders of the passes share.
pub const COMMON: &str = "Zenith/common";
/// One mip level of a texture from the one above it. Inside the cache: it is
/// not written into a project (a project cannot change it).
pub const MIPMAP: &str = "Zenith/mipmap";
/// The text of [`MIPMAP`].
pub const MIPMAP_SOURCE: &str = include_str!("mipmap.wesl");
/// A mip level of a texture as compressed blocks. Inside the cache, like
/// [`MIPMAP`].
pub const COMPRESS: &str = "Zenith/compress";
/// The text of [`COMPRESS`].
pub const COMPRESS_SOURCE: &str = include_str!("compress.wesl");
/// What stands in for a shader of a material that is missing or broken.
pub const MAGENTA: &str = "Zenith/magenta";

/// The engine's copies, by name.
pub const ENGINE: [(&str, &str); 58] = [
	(COMMON, include_str!("common.wesl")),
	(BRDF, include_str!("brdf.wesl")),
	(SURFACE, include_str!("surface.wesl")),
	(LOCAL_EXPOSURE, include_str!("local_exposure.wesl")),
	(AREA_LIGHT, include_str!("area_light.wesl")),
	(STANDARD, include_str!("standard.wesl")),
	(TONEMAP, include_str!("tonemap.wesl")),
	(SHADOW, include_str!("shadow.wesl")),
	(SHADOWS, include_str!("shadows.wesl")),
	(CONTACT_SHADOWS, include_str!("contact_shadows.wesl")),
	(ENVIRONMENT, include_str!("environment.wesl")),
	(PROBES, include_str!("probes.wesl")),
	(VOXELIZE, include_str!("voxelize.wesl")),
	(VOXEL_GAPS, include_str!("voxel_gaps.wesl")),
	(PROBE_FILL, include_str!("probe_fill.wesl")),
	(BOUNCED_LIGHT, include_str!("bounced_light.wesl")),
	(MIRROR_PROBES, include_str!("mirror_probes.wesl")),
	(REFLECTIONS, include_str!("reflections.wesl")),
	(PROBE_PICTURE, include_str!("probe_picture.wesl")),
	(SKY, include_str!("sky.wesl")),
	(AIR, include_str!("air.wesl")),
	(ATMOSPHERE, include_str!("atmosphere.wesl")),
	(AERIAL, include_str!("aerial.wesl")),
	(DECALS, include_str!("decals.wesl")),
	(SPRITE, include_str!("sprite.wesl")),
	(LINES, include_str!("lines.wesl")),
	(LIGHT_CULL, include_str!("light_cull.wesl")),
	(LIGHT_HEATMAP, include_str!("light_heatmap.wesl")),
	(AUTO_EXPOSURE, include_str!("auto_exposure.wesl")),
	(BLOOM, include_str!("bloom.wesl")),
	(LENS_FLARE, include_str!("lens_flare.wesl")),
	(SUN_PROBE, include_str!("sun_probe.wesl")),
	(FXAA, include_str!("fxaa.wesl")),
	(SMAA, include_str!("smaa.wesl")),
	(CMAA2, include_str!("cmaa2.wesl")),
	(TAA, include_str!("taa.wesl")),
	(TEMPORAL, include_str!("temporal.wesl")),
	(UPSCALE, include_str!("upscale.wesl")),
	(BRIGHTNESS, include_str!("brightness.wesl")),
	(FILM, include_str!("film.wesl")),
	(AO, include_str!("ao.wesl")),
	(COLOR_GRADE, include_str!("color_grade.wesl")),
	(MOTION_BLUR, include_str!("motion_blur.wesl")),
	(BOKEH, include_str!("bokeh.wesl")),
	(DEPTH_OF_FIELD, include_str!("depth_of_field.wesl")),
	(FOG, include_str!("fog.wesl")),
	(VOLUMETRIC_FOG, include_str!("volumetric_fog.wesl")),
	(SKIN, include_str!("skin.wesl")),
	(DEPTH_PREPASS, include_str!("depth_prepass.wesl")),
	(DEPTH_RESOLVE, include_str!("depth_resolve.wesl")),
	(OCCLUSION_CULL, include_str!("occlusion_cull.wesl")),
	(HIZ_BUILD, include_str!("hiz_build.wesl")),
	(GBUFFER_RESOLVE, include_str!("gbuffer_resolve.wesl")),
	(OUTLINE, include_str!("outline.wesl")),
	(OUTLINE_MASK, include_str!("outline_mask.wesl")),
	(DEBUG_VIEW, include_str!("debug_view.wesl")),
	(DEBUG_MESH, include_str!("debug_mesh.wesl")),
	(MAGENTA, include_str!("magenta.wesl")),
];

/// The first line of a copy of an engine shader reads
/// `// zenith-shader: <name> <version>`.
const HEADER: &str = "// zenith-shader:";

/// The version a shader's first line names, if it names one.
pub fn version_of(source: &str) -> Option<u32> {
	let line = source.lines().next()?.strip_prefix(HEADER)?;
	line.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `name` is a shader of the engine.
pub fn is_engine(name: &str) -> bool {
	ENGINE.iter().any(|&(engine, _)| engine == name)
}

/// The text of shaders, by name. A change of it counts ([`Self::version`]),
/// so whoever compiled from it knows to do it again.
#[derive(Clone, Debug)]
pub struct ShaderSources {
	sources: BTreeMap<String, String>,
	version: u64,
}

impl Default for ShaderSources {
	/// The engine's copies.
	fn default() -> Self {
		Self::engine()
	}
}

impl ShaderSources {
	/// The engine's own copies, and nothing else.
	pub fn engine() -> Self {
		Self {
			sources: ENGINE
				.iter()
				.map(|&(name, source)| (name.to_owned(), source.to_owned()))
				.collect(),
			version: 0,
		}
	}

	/// The text of the shader `name`.
	pub fn get(&self, name: &str) -> Option<&str> {
		self.sources.get(name).map(String::as_str)
	}

	/// Puts the text of `name` in (a shader of the project, a change on disk).
	pub fn set(&mut self, name: impl Into<String>, source: impl Into<String>) {
		self.sources.insert(name.into(), source.into());
		self.version += 1;
	}

	/// Takes `name` out. Returns whether it was there.
	pub fn remove(&mut self, name: &str) -> bool {
		let removed = self.sources.remove(name).is_some();
		if removed {
			self.version += 1;
		}
		removed
	}

	/// The names there are, in order.
	pub fn names(&self) -> impl Iterator<Item = &str> {
		self.sources.keys().map(String::as_str)
	}

	/// The names with their text.
	pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
		self.sources
			.iter()
			.map(|(name, source)| (name.as_str(), source.as_str()))
	}

	/// Goes up with every change.
	pub const fn version(&self) -> u64 {
		self.version
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_copy_of_the_engine_names_itself_and_a_version() {
		for (name, source) in ENGINE {
			let version = version_of(source).unwrap_or(0);
			assert!(version >= 1, "{name} has no version");
			assert_eq!(
				source.lines().next(),
				Some(format!("{HEADER} {name} {version}").as_str()),
				"the first line of {name}"
			);
		}
	}

	#[test]
	fn a_change_of_the_sources_is_counted() {
		let mut sources = ShaderSources::engine();
		let before = sources.version();
		sources.set("Mine/toon", "// text");
		assert!(sources.version() > before);
		assert!(!sources.remove("nothing"));
		assert!(sources.remove("Mine/toon"));
	}

	#[test]
	fn a_version_line_is_read_or_there_is_none() {
		assert_eq!(version_of("// zenith-shader: A/b 7\nfn x() {}"), Some(7));
		assert_eq!(version_of("fn x() {}"), None);
		assert_eq!(version_of("// zenith-shader: A/b\n"), None);
	}
}
