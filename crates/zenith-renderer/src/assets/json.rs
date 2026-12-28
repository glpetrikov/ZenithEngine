//! Assets that are JSON: materials, render graphs, and later prefabs and
//! scenes. Every one has `uuid`, `type` and `version` at the top; the rest is
//! its own.

use serde::{Deserialize, Serialize};
use zenith_error::{ZResult, ZenithError};

use super::{AssetId, AssetKind};

fn json_error(e: &serde_json::Error) -> ZenithError {
	ZenithError::Json(e.to_string())
}

/// What every JSON asset starts with.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct JsonHeader {
	pub uuid: AssetId,
	#[serde(rename = "type")]
	pub kind: String,
	#[serde(default)]
	pub version: u32,
}

/// The id of a JSON asset of `kind`.
///
/// # Errors
/// `Json` for text that is not JSON or has no `uuid`, `InvalidAsset` if its
/// `type` is not that of `kind`.
pub fn read_id(text: &str, kind: AssetKind) -> ZResult<AssetId> {
	let header: JsonHeader = serde_json::from_str(text).map_err(|e| json_error(&e))?;
	if header.kind != kind.type_name() {
		return Err(ZenithError::InvalidAsset(format!(
			"a {:?} was expected, the file says it is a {:?}",
			kind.type_name(),
			header.kind
		)));
	}
	Ok(header.uuid)
}

/// The text of a JSON asset with another id; the rest stays as it was, in the
/// same order.
///
/// # Errors
/// `Json` for text that is not a JSON object.
pub fn set_id(text: &str, id: AssetId) -> ZResult<String> {
	let mut value: serde_json::Value = serde_json::from_str(text).map_err(|e| json_error(&e))?;
	let object = value
		.as_object_mut()
		.ok_or_else(|| ZenithError::Json("an asset is a JSON object".into()))?;
	object.insert("uuid".into(), serde_json::Value::String(id.to_string()));
	to_text(&value)
}

/// Pretty JSON with a newline at the end, the way every asset is written.
///
/// # Errors
/// `Json` for what cannot be JSON.
pub fn to_text(value: &impl Serialize) -> ZResult<String> {
	let mut text = serde_json::to_string_pretty(value).map_err(|e| json_error(&e))?;
	text.push('\n');
	Ok(text)
}

/// How a material lets what is behind it through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
	#[default]
	Opaque,
	/// Pixels with less alpha than `alpha_cutoff` are not drawn.
	Mask,
	/// Blended with what is behind it.
	Blend,
}

/// How the uv of a mesh becomes a place in the textures: first the scale, then
/// the rotation, then the offset (as `KHR_texture_transform` of glTF has it).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UvTransform {
	/// How often the textures repeat.
	pub scale: [f32; 2],
	pub offset: [f32; 2],
	/// In degrees; the picture turns clockwise.
	pub rotation: f32,
}

impl Default for UvTransform {
	fn default() -> Self {
		Self {
			scale: [1.0; 2],
			offset: [0.0; 2],
			rotation: 0.0,
		}
	}
}

/// What the colors of the vertices do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VertexColors {
	/// Nothing (but for a [`Layer`], which reads their red).
	#[default]
	Unused,
	/// They are multiplied with the base color.
	Multiply,
}

/// What the planes of a [`Triplanar`] are fixed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanarSpace {
	/// To the world: the pattern goes on from one thing to the next. For what
	/// stands still.
	#[default]
	World,
	/// To the thing: the pattern moves with it.
	Object,
}

/// The textures laid on from three sides, by the place in space, in place of
/// the uv of the mesh: for rocks and terrain.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Triplanar {
	pub space: PlanarSpace,
	/// How often the textures repeat in a meter. In steps of 1/1024.
	pub tiles: f32,
	/// How narrow the border between two sides is.
	pub sharpness: f32,
}

impl Default for Triplanar {
	fn default() -> Self {
		Self {
			space: PlanarSpace::World,
			tiles: 1.0,
			sharpness: 4.0,
		}
	}
}

/// Small detail that is seen from near: textures that repeat more often than
/// those of the material, on top of them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
	/// Middle gray (the 0.5 of a picture) changes nothing, darker is darker,
	/// brighter is brighter.
	pub base_color_texture: Option<AssetId>,
	pub normal_texture: Option<AssetId>,
	/// How often it repeats where the textures of the material do once.
	pub scale: [f32; 2],
	/// How strong the color is.
	pub strength: f32,
	pub normal_scale: f32,
	/// It is gone this many meters from the camera; it fades over the second
	/// half of the way. 0: it is everywhere.
	pub distance: f32,
}

impl Default for Detail {
	fn default() -> Self {
		Self {
			base_color_texture: None,
			normal_texture: None,
			scale: [8.0; 2],
			strength: 1.0,
			normal_scale: 1.0,
			distance: 10.0,
		}
	}
}

/// Depth from a map of heights: the surface seems to go in, though the mesh is
/// flat.
///
/// For the walls and floors that are seen from the side; the outline of the
/// mesh stays, and so do its shadows. Not with a [`Triplanar`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Parallax {
	/// White is the surface, black is the deepest. Nothing happens without it.
	pub height_texture: Option<AssetId>,
	/// How deep black is, in sides of the picture: 0.05 on a texture of 2
	/// meters is 10 centimeters.
	pub depth: f32,
	/// The most looks at the map for a pixel, at a flat angle. Seen from the
	/// front it takes a quarter of them.
	pub steps: u32,
	/// It is flat this many meters from the camera; it gets flatter over the
	/// second half of the way. 0: nowhere.
	pub distance: f32,
}

impl Default for Parallax {
	fn default() -> Self {
		Self {
			height_texture: None,
			depth: 0.05,
			steps: 32,
			distance: 20.0,
		}
	}
}

/// A second surface over the first, where the red of the colors of the
/// vertices says so: moss on a stone, sand on a floor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
	pub base_color: [f32; 4],
	pub base_color_texture: Option<AssetId>,
	pub normal_texture: Option<AssetId>,
	pub normal_scale: f32,
	pub orm_texture: Option<AssetId>,
	pub roughness: f32,
	pub metallic: f32,
	/// How often its textures repeat where those of the material do once.
	pub scale: [f32; 2],
	/// How hard the border is. 1: as it was painted.
	pub sharpness: f32,
}

impl Default for Layer {
	fn default() -> Self {
		Self {
			base_color: [1.0; 4],
			base_color_texture: None,
			normal_texture: None,
			normal_scale: 1.0,
			orm_texture: None,
			roughness: 0.5,
			metallic: 0.0,
			scale: [1.0; 2],
			sharpness: 1.0,
		}
	}
}

/// A clear varnish over the surface, smooth whatever is under it: the paint of
/// a car, varnished wood.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClearCoat {
	/// 0: there is none, 1: it is everywhere.
	pub strength: f32,
	pub roughness: f32,
}

impl Default for ClearCoat {
	fn default() -> Self {
		Self {
			strength: 1.0,
			roughness: 0.05,
		}
	}
}

/// The highlight is longer one way than the other: brushed metal, a record,
/// hair.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Anisotropy {
	/// 0: it is round, 1: as long as can be.
	pub strength: f32,
	/// The way it is long, in degrees counter-clockwise from the right of the
	/// textures. The scratches of a brushed metal go across it.
	pub rotation: f32,
}

impl Default for Anisotropy {
	fn default() -> Self {
		Self {
			strength: 0.7,
			rotation: 0.0,
		}
	}
}

/// Short fibers that stand on the surface and shine at its edges: velvet, wool,
/// felt.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cloth {
	/// Linear RGB: the color of the shine.
	pub color: [f32; 3],
	/// How far from the edges it goes: 0.3 (the least) is velvet, 1 is felt.
	pub roughness: f32,
}

impl Default for Cloth {
	fn default() -> Self {
		Self {
			color: [0.5; 3],
			roughness: 0.5,
		}
	}
}

/// Light goes through it: glass, water, ice. What is behind is seen bent by the
/// `ior` of the material, blurred by its roughness and tinted by its base
/// color.
///
/// Only opaque things are seen through it, not another glass.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transmission {
	/// How much of the light that is not mirrored goes through; the rest is
	/// given back as from any other surface.
	pub strength: f32,
	/// How thick it is behind the surface, in meters of the model. 0: a thin
	/// pane, or the skin of a bubble, that bends nothing.
	pub thickness: f32,
	/// Linear RGB: what is left of white light after `attenuation_distance`.
	pub attenuation_color: [f32; 3],
	/// In meters. 0: nothing is taken, however thick it is.
	pub attenuation_distance: f32,
	/// How dark its shadow is, 0 to 1. 0: none, right for a pane, which lets
	/// the light go straight on. A ball, a drop or a bottle bends the light
	/// away: the shadow is dark, but for a spot in the middle, where the
	/// surface looks to the light. It needs the `glass` input of the nodes that
	/// draw the shadows.
	pub shadow: f32,
}

impl Default for Transmission {
	fn default() -> Self {
		Self {
			strength: 1.0,
			thickness: 0.0,
			attenuation_color: [1.0; 3],
			attenuation_distance: 0.0,
			shadow: 0.0,
		}
	}
}

/// A material: how a surface looks.
///
/// What is an `Option` of a struct is a part of the shader that only the
/// materials that have it pay for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialData {
	pub uuid: AssetId,
	#[serde(rename = "type")]
	pub kind: String,
	pub version: u32,
	/// The shader that draws it. Only `standard` for now.
	pub shader: String,
	/// Linear RGBA, multiplied with the texture.
	pub base_color: [f32; 4],
	pub base_color_texture: Option<AssetId>,
	pub normal_texture: Option<AssetId>,
	/// How strong the normal map is.
	pub normal_scale: f32,
	/// Multiplied with the green of `orm_texture`.
	pub roughness: f32,
	/// Multiplied with the blue of `orm_texture`.
	pub metallic: f32,
	/// The occlusion in red, the roughness in green, the metallic in blue (the
	/// layout of glTF).
	pub orm_texture: Option<AssetId>,
	/// How much of the occlusion counts.
	pub occlusion_strength: f32,
	/// Linear RGB: the light the surface gives off, multiplied with the
	/// texture.
	pub emissive: [f32; 3],
	/// How bright it is where the color is 1, in nits: a screen has 300, a lamp
	/// shade 5000, a frosted bulb 50 000.
	pub emissive_intensity: f32,
	pub emissive_texture: Option<AssetId>,
	/// The index of refraction: how much a surface that is no metal mirrors.
	/// 1.5 is plastic and glass (4 percent), 1.33 water.
	pub ior: f32,
	/// Multiplied with what the surface mirrors, if it is no metal.
	pub specular: f32,
	pub clear_coat: Option<ClearCoat>,
	pub anisotropy: Option<Anisotropy>,
	pub cloth: Option<Cloth>,
	pub transmission: Option<Transmission>,
	/// How the textures lie on the mesh. Not used with `triplanar`.
	pub uv: UvTransform,
	pub triplanar: Option<Triplanar>,
	pub parallax: Option<Parallax>,
	pub detail: Option<Detail>,
	/// It has the textures of `detail`: a material with both has no detail.
	pub layer: Option<Layer>,
	pub vertex_colors: VertexColors,
	pub blend: BlendMode,
	pub alpha_cutoff: f32,
	pub double_sided: bool,
}

impl Default for MaterialData {
	fn default() -> Self {
		Self::new(AssetId::from_bytes([0; 16]))
	}
}

impl MaterialData {
	/// 2: the maps of the surface (ORM, emissive) and what goes with them. 3:
	/// how the textures lie on the mesh, and the parts that are optional. 4:
	/// what glows is given in nits.
	pub const VERSION: u32 = 4;

	/// A plain white material.
	pub fn new(uuid: AssetId) -> Self {
		Self {
			uuid,
			kind: AssetKind::Material.type_name().into(),
			version: Self::VERSION,
			shader: "standard".into(),
			base_color: [1.0; 4],
			base_color_texture: None,
			normal_texture: None,
			normal_scale: 1.0,
			roughness: 0.5,
			metallic: 0.0,
			orm_texture: None,
			occlusion_strength: 1.0,
			emissive: [0.0; 3],
			emissive_intensity: 1000.0,
			emissive_texture: None,
			ior: 1.5,
			specular: 1.0,
			clear_coat: None,
			anisotropy: None,
			cloth: None,
			transmission: None,
			uv: UvTransform::default(),
			triplanar: None,
			parallax: None,
			detail: None,
			layer: None,
			vertex_colors: VertexColors::Unused,
			blend: BlendMode::Opaque,
			alpha_cutoff: 0.5,
			double_sided: false,
		}
	}

	/// # Errors
	/// `Json` for text that is not a material, `InvalidAsset` for one of
	/// another type or a newer version.
	pub fn parse(text: &str) -> ZResult<Self> {
		read_id(text, AssetKind::Material)?;
		let mut material: Self = serde_json::from_str(text).map_err(|e| json_error(&e))?;
		if material.version < 4 {
			// It was given in 1.0 of the picture, and was 1 where it was left
			// out.
			let written = read_number(text, "emissive_intensity").unwrap_or(1.0);
			material.emissive_intensity = written * crate::units::NITS;
			material.version = Self::VERSION;
		}
		if material.version > Self::VERSION {
			return Err(ZenithError::InvalidAsset(format!(
				"the material is of version {}, this engine reads up to {}",
				material.version,
				Self::VERSION
			)));
		}
		Ok(material)
	}

	/// # Errors
	/// `Json` if it cannot be written (it always can).
	pub fn to_text(&self) -> ZResult<String> {
		to_text(self)
	}
}

/// The number `name` at the top of a JSON text.
fn read_number(text: &str, name: &str) -> Option<f32> {
	let value: serde_json::Value = serde_json::from_str(text).ok()?;
	#[allow(clippy::cast_possible_truncation)] // the fields are `f32`
	value.get(name)?.as_f64().map(|number| number as f32)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_material_of_before_there_were_nits_glows_as_it_did() -> ZResult<()> {
		let text = |rest: &str| format!("{{ \"uuid\": \"{}\", \"type\": \"material\"{rest} }}", id(5));
		let glow = |rest: &str| MaterialData::parse(&text(rest)).map(|material| material.emissive_intensity);
		let near = |found: f32, wanted: f32| assert!((found - wanted).abs() < 1e-3 * wanted, "{found}, not {wanted}");
		near(
			glow(", \"version\": 3, \"emissive_intensity\": 2.0")?,
			2.0 * crate::units::NITS,
		);
		near(glow(", \"version\": 2")?, crate::units::NITS);
		near(glow(", \"version\": 4, \"emissive_intensity\": 2.0")?, 2.0);
		Ok(())
	}

	fn id(byte: u8) -> AssetId {
		AssetId::from_bytes([byte; 16])
	}

	#[test]
	fn a_material_is_written_and_read_back() -> ZResult<()> {
		let material = MaterialData {
			base_color_texture: Some(id(2)),
			roughness: 0.8,
			..MaterialData::new(id(1))
		};
		let text = material.to_text()?;
		assert!(
			text.starts_with("{\n  \"uuid\": \"01010101-"),
			"the id comes first: {text}"
		);
		assert!(text.contains("\"type\": \"material\""), "{text}");
		assert_eq!(MaterialData::parse(&text)?, material);
		assert_eq!(read_id(&text, AssetKind::Material)?, id(1));
		Ok(())
	}

	#[test]
	fn what_a_material_leaves_out_is_the_default() -> ZResult<()> {
		let text = format!(
			"{{ \"uuid\": \"{}\", \"type\": \"material\", \"metallic\": 1.0 }}",
			id(5)
		);
		let material = MaterialData::parse(&text)?;
		assert!((material.metallic - 1.0).abs() < f32::EPSILON);
		assert_eq!(material.shader, "standard");
		Ok(())
	}

	#[test]
	fn a_part_of_a_material_needs_only_what_is_not_the_default() -> ZResult<()> {
		let text = format!(
			"{{ \"uuid\": \"{}\", \"type\": \"material\", \"version\": 3, \"detail\": {{ \"distance\": 5 }}, \
			 \"triplanar\": {{ \"space\": \"object\" }}, \"uv\": {{ \"scale\": [2, 3] }} }}",
			id(5)
		);
		let material = MaterialData::parse(&text)?;
		assert_eq!(
			material.detail.map(|detail| (detail.distance, detail.scale)),
			Some((5.0, [8.0; 2]))
		);
		assert_eq!(material.triplanar.map(|planes| planes.space), Some(PlanarSpace::Object));
		assert_eq!(material.uv.scale, [2.0, 3.0]);
		assert_eq!(material.layer, None);
		assert_eq!(MaterialData::parse(&material.to_text()?)?, material);
		Ok(())
	}

	#[test]
	fn another_type_or_a_newer_version_is_refused() {
		let graph = format!("{{ \"uuid\": \"{}\", \"type\": \"render_graph\" }}", id(5));
		assert!(MaterialData::parse(&graph).is_err());
		let newer = format!("{{ \"uuid\": \"{}\", \"type\": \"material\", \"version\": 99 }}", id(5));
		assert!(MaterialData::parse(&newer).is_err());
		assert!(
			read_id("{ \"type\": \"material\" }", AssetKind::Material).is_err(),
			"no id"
		);
	}

	#[test]
	fn a_new_id_keeps_the_rest_in_its_order() -> ZResult<()> {
		let text = MaterialData::new(id(1)).to_text()?;
		let copied = set_id(&text, id(9))?;
		assert_eq!(read_id(&copied, AssetKind::Material)?, id(9));
		assert_eq!(
			copied.replace(&id(9).to_string(), &id(1).to_string()),
			text,
			"only the id changed"
		);
		Ok(())
	}
}
