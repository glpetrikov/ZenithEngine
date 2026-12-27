//! The components of the renderer: [`Model`], [`Sprite`], [`Camera`], the
//! lights, [`Environment`] and [`DepthOfField`].
//!
//! They are saved like the other components (`PascalCase`), and a host
//! registers them with [`register_components`]. Every one of them goes with a
//! `Transform` (a `Sprite`, a `Model`, a light, a camera) and an entity
//! without an `IsActive` counts as active.

use std::sync::Arc;

use bevy_ecs::component::Component;
use glam::Mat4;
use serde::{Deserialize, Serialize};
use zenith_registry::ComponentRegistry;
use zenith_types::Version;

use crate::{
	assets::{AssetId, builtin},
	graph::GraphId,
};

/// A mesh drawn with a material.
///
/// With [`builtin::OWN_MATERIALS`] in place of one, each part of the mesh is
/// drawn with the material its file has for it ([`Model::new`]). [`Materials`]
/// next to it puts other ones on single parts.
#[derive(Component, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Model {
	pub mesh: AssetId,
	pub material: AssetId,
}

impl Model {
	/// `mesh` with the materials it was imported with.
	#[must_use]
	pub const fn new(mesh: AssetId) -> Self {
		Self {
			mesh,
			material: builtin::OWN_MATERIALS,
		}
	}
}

/// Materials for single parts of a [`Model`]: a shirt in another color.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Materials {
	/// By the number of the part, in the order of
	/// [`ModelImport::mesh_materials`](crate::assets::import::mesh::ModelImport).
	/// `None`, and what is past the end: as the model says.
	pub parts: Vec<Option<AssetId>>,
}

/// The pose a [`Model`] is drawn in: what moves its bones makes it
/// (`zenith-animation`). It is not saved.
///
/// A model whose bones or morph targets are not as many as these is drawn at
/// rest, as one without a pose.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct Pose {
	/// One matrix for each of the bones of the model
	/// ([`Rig::bones`](crate::assets::import::rig::Rig)), from where a vertex is
	/// at rest to where it is now, in the space of the model. To move it, put
	/// other ones here, not the same ones changed: that is how it is seen.
	pub bones: Arc<[Mat4]>,
	/// How much each of its morph targets is on.
	pub morphs: Arc<[f32]>,
}

/// A flat picture drawn by a 2D (orthographic) camera.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Sprite {
	pub texture: AssetId,
	/// The size in world units.
	pub size: [f32; 2],
	/// Linear RGBA, multiplied with the texture.
	pub color: [f32; 4],
	/// A part of the texture, in 0..1 (x, y, width, height); `None` is all of
	/// it.
	pub uv_rect: Option<[f32; 4]>,
	/// Sprites with a higher order are drawn over the ones with a lower.
	pub order: i32,
}

/// How a camera sees. A 2D camera is an orthographic one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Projection {
	Perspective {
		/// Vertical field of view, in radians.
		fov_y: f32,
		near: f32,
		far: f32,
	},
	Orthographic {
		/// The height of what is seen, in world units; the width follows the
		/// shape of the viewport.
		height: f32,
		near: f32,
		far: f32,
	},
}

impl Default for Projection {
	fn default() -> Self {
		Self::Perspective {
			fov_y: 60.0_f32.to_radians(),
			near: 0.1,
			far: 1000.0,
		}
	}
}

impl Projection {
	/// View space to clip space for a viewport of `size` pixels (depth from 0
	/// to 1, the way wgpu wants it; the camera looks along -Z).
	pub fn matrix(&self, size: (u32, u32)) -> glam::Mat4 {
		use glam::camera::rh::proj::directx;

		let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
		match *self {
			Self::Perspective { fov_y, near, far } => directx::perspective(fov_y, aspect, near, far),
			Self::Orthographic { height, near, far } => {
				let half_height = height * 0.5;
				let half_width = half_height * aspect;
				directx::orthographic(-half_width, half_width, -half_height, half_height, near, far)
			}
		}
	}

	/// The same for the renderer: reversed-Z ([`crate::depth`]), near is 1 and
	/// far is 0. A perspective camera has an infinite far plane (`far` is not
	/// used); an orthographic one maps `near` to 1 and `far` to 0.
	///
	/// [`matrix`](Self::matrix) is the usual one, for what expects it (a gizmo).
	pub fn reversed_matrix(&self, size: (u32, u32)) -> glam::Mat4 {
		use glam::camera::rh::proj::directx;

		let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
		match *self {
			Self::Perspective { fov_y, near, .. } => directx::perspective_infinite_reverse(fov_y, aspect, near),
			Self::Orthographic { height, near, far } => {
				let half_height = height * 0.5;
				let half_width = half_height * aspect;
				directx::orthographic(-half_width, half_width, -half_height, half_height, far, near)
			}
		}
	}

	pub const fn near(&self) -> f32 {
		match *self {
			Self::Perspective { near, .. } | Self::Orthographic { near, .. } => near,
		}
	}

	pub const fn far(&self) -> f32 {
		match *self {
			Self::Perspective { far, .. } | Self::Orthographic { far, .. } => far,
		}
	}
}

/// What a camera draws into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum CameraTarget {
	/// The main output: the window (in the editor, the Game panel).
	#[default]
	Window,
	/// A render texture: the renderer keeps a texture of `size` pixels for `id`
	/// (made on first use, remade when the size changes). Other cameras and the
	/// host get it from `RenderTargets::texture_target`.
	Texture { id: AssetId, size: [u32; 2] },
}

/// What a camera does with its target before it draws.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum ClearMode {
	/// The first camera on a target clears it to this color (linear RGBA).
	Color([f32; 4]),
	/// It draws over what the camera before it drew.
	None,
}

impl Default for ClearMode {
	fn default() -> Self {
		Self::Color([0.1, 0.1, 0.1, 1.0])
	}
}

/// A camera: a view of the world, drawn by a graph into a target.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Camera {
	pub projection: Projection,
	pub target: CameraTarget,
	/// A part of the target, in 0..1 (x, y, width, height); `None` is all of
	/// it.
	pub viewport: Option<[f32; 4]>,
	/// The order of the cameras on one target: the lowest draws first.
	pub order: i32,
	pub clear: ClearMode,
	/// `None`: the main graph.
	pub graph: Option<GraphId>,
}

/// What a light saved before it had a strength in the fog gets.
const fn full() -> f32 {
	1.0
}

/// A light far away that shines along the -Z of its entity.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DirectionalLight {
	pub color: [f32; 3],
	pub illuminance: f32,
	pub shadows: bool,
	/// How strong it is in the fog (`zenith.volumetric_fog`): 0 leaves the fog
	/// dark, more than 1 makes its shafts clearer than they would be.
	#[serde(default = "full")]
	pub volumetric: f32,
}

impl Default for DirectionalLight {
	fn default() -> Self {
		Self {
			color: [1.0; 3],
			illuminance: 3.0,
			shadows: false,
			volumetric: 1.0,
		}
	}
}

/// A light that shines everywhere from its place.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PointLight {
	pub color: [f32; 3],
	pub intensity: f32,
	/// Nothing farther than this is lit.
	pub range: f32,
	/// Things cast shadows from this light (six maps: it costs more than a
	/// spot light).
	#[serde(default)]
	pub shadows: bool,
	/// How strong it is in the fog (`zenith.volumetric_fog`): 0 leaves the fog
	/// dark, more than 1 makes its shafts clearer than they would be.
	#[serde(default = "full")]
	pub volumetric: f32,
}

impl Default for PointLight {
	fn default() -> Self {
		Self {
			color: [1.0; 3],
			intensity: 10.0,
			range: 20.0,
			shadows: false,
			volumetric: 1.0,
		}
	}
}

/// A light that shines in a cone along the -Z of its entity, from its place.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotLight {
	pub color: [f32; 3],
	pub intensity: f32,
	/// Nothing farther than this is lit.
	pub range: f32,
	/// Half the angle of the cone inside which the light is full, in radians.
	pub inner_angle: f32,
	/// Half the angle of the cone, in radians: outside it there is no light,
	/// and between the two it fades.
	pub outer_angle: f32,
	/// Things cast shadows from this light.
	#[serde(default)]
	pub shadows: bool,
	/// How strong it is in the fog (`zenith.volumetric_fog`): 0 leaves the fog
	/// dark, more than 1 makes its shafts clearer than they would be.
	#[serde(default = "full")]
	pub volumetric: f32,
}

impl Default for SpotLight {
	fn default() -> Self {
		Self {
			color: [1.0; 3],
			intensity: 30.0,
			range: 20.0,
			inner_angle: 20.0_f32.to_radians(),
			outer_angle: 30.0_f32.to_radians(),
			shadows: false,
			volumetric: 1.0,
		}
	}
}

/// The sky of a camera: seen behind the scene and mirrored in it. Goes on the
/// entity of the camera.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Environment {
	pub sky: AssetId,
	pub intensity: f32,
}

/// The lens of a camera: what is not at the distance it is focused on is
/// blurred, in front of it and behind it.
///
/// Goes on the entity of the camera; a camera without it sees everything sharp.
/// For a perspective camera only. The graph has to have a
/// `zenith.depth_of_field` node, as the built-in one has.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DepthOfField {
	pub focus: Focus,
	pub lens: Lens,
	/// The widest blur: a radius in pixels, 2 to 64.
	pub max_radius: f32,
	pub quality: BlurQuality,
	/// The blades of the aperture: lights out of focus are polygons with so
	/// many corners. Less than 3 is a circle.
	pub blades: u32,
}

impl Default for DepthOfField {
	fn default() -> Self {
		Self {
			focus: Focus::default(),
			lens: Lens::default(),
			max_radius: 24.0,
			quality: BlurQuality::default(),
			blades: 0,
		}
	}
}

/// What a camera is focused on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Focus {
	/// So many meters away along the view.
	Distance(f32),
	/// The entity with this `Name` (the first one, if there are more). While
	/// there is none, nothing is blurred.
	Named(String),
	/// What is in the middle of the picture. The focus moves there in a moment.
	Center,
}

impl Default for Focus {
	fn default() -> Self {
		Self::Distance(5.0)
	}
}

/// How strong the blur is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Lens {
	/// Like that of a real camera.
	#[serde(rename_all = "PascalCase")]
	Physical {
		/// The aperture: a smaller number is a stronger blur.
		f_stop: f32,
		/// In millimeters; `None` is the one that fits the field of view.
		focal_length: Option<f32>,
		/// In millimeters: 36 is a full frame camera.
		sensor_width: f32,
	},
	/// By two distances from the focus, in meters.
	#[serde(rename_all = "PascalCase")]
	Plain {
		/// What is nearer to the focus than this is sharp.
		sharp: f32,
		/// From here on the blur has its full width.
		full: f32,
	},
}

impl Default for Lens {
	fn default() -> Self {
		Self::Physical {
			f_stop: 2.8,
			focal_length: None,
			sensor_width: 36.0,
		}
	}
}

/// The samples of a blur.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum BlurQuality {
	Low,
	#[default]
	Medium,
	High,
}

/// A place the surroundings are photographed from, for the reflections of
/// what stands around it: the metal things in a room mirror the room, not the
/// sky. The graph needs the node `zenith.reflections`.
///
/// Put it in the middle of a room, not inside of a thing, and make the box as
/// large as the room: the picture is corrected as if the walls were there.
/// The picture is taken when the world is loaded and when the probe is moved,
/// not when something in the room changes: count [`refresh`](Self::refresh) up
/// for that.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ReflectionProbe {
	/// The sides of the box in meters, along the axes of the entity.
	pub size: [f32; 3],
	/// The middle of the box, seen from the entity.
	pub offset: [f32; 3],
	/// How far outside the box it goes over into the next probe or the sky, in
	/// meters.
	pub blend: f32,
	pub intensity: f32,
	/// Another number takes the picture again.
	pub refresh: u32,
}

impl Default for ReflectionProbe {
	fn default() -> Self {
		Self {
			size: [8.0, 4.0, 8.0],
			offset: [0.0; 3],
			blend: 0.3,
			intensity: 1.0,
			refresh: 0,
		}
	}
}

/// A picture put on top of the surfaces that are already there: dirt, a crack,
/// a bullet hole, a road mark. The graph needs the node `zenith.decals`.
///
/// It is thrown along -Z of the entity, the way a camera looks, from the middle
/// of a box half its depth to each side; what stands in the box gets it. Its
/// top is +Y. It lies under the light like the surface itself. Things that are
/// see-through do not get it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Decal {
	/// Its base color, normal map, roughness and metallic are used. The alpha
	/// of the base color says where there is something: the material should
	/// blend or be masked.
	pub material: AssetId,
	/// The width, the height and the depth of the box in meters.
	pub size: [f32; 3],
	/// How much of it there is, 0 to 1.
	pub opacity: f32,
	/// How much of the color of the surface it covers. 0: only its bumps and
	/// its gloss are seen.
	pub color: f32,
	/// The same for the normal map, if the material has one.
	pub normal: f32,
	/// And for the roughness, the metallic and the occlusion.
	pub gloss: f32,
	/// A surface that is turned away by this many degrees does not get it: the
	/// side of a step is not smeared over.
	pub fade_angle: f32,
	/// Where decals overlap, the one with the higher number is on top.
	pub order: i32,
	/// It is gone this many meters from the camera; 0: it is seen from
	/// everywhere.
	pub draw_distance: f32,
	/// It is gone so many seconds of the time of the world after it was put
	/// there; 0: it stays. The entity stays also then: who made it takes it
	/// away.
	pub lifetime: f32,
	/// How long it takes to fade at the end of its lifetime, in seconds.
	pub fade_out: f32,
}

impl Default for Decal {
	fn default() -> Self {
		Self {
			material: crate::assets::builtin::MATERIAL,
			size: [1.0; 3],
			opacity: 1.0,
			color: 1.0,
			normal: 1.0,
			gloss: 1.0,
			fade_angle: 80.0,
			order: 0,
			draw_distance: 0.0,
			lifetime: 0.0,
			fade_out: 1.0,
		}
	}
}

/// Registers the components of the renderer, so worlds can save and load
/// them.
pub fn register_components(registry: &mut ComponentRegistry) {
	let version = Version::new(1, 0, 0);
	registry.register::<Model>("zenith_engine.model", version.clone());
	registry.register::<Materials>("zenith_engine.materials", version.clone());
	registry.register::<Sprite>("zenith_engine.sprite", version.clone());
	registry.register::<Camera>("zenith_engine.camera", version.clone());
	registry.register::<DirectionalLight>("zenith_engine.directional_light", version.clone());
	registry.register::<PointLight>("zenith_engine.point_light", version.clone());
	registry.register::<SpotLight>("zenith_engine.spot_light", version.clone());
	registry.register::<Environment>("zenith_engine.environment", version.clone());
	registry.register::<DepthOfField>("zenith_engine.depth_of_field", version.clone());
	registry.register::<ReflectionProbe>("zenith_engine.reflection_probe", version.clone());
	registry.register::<Decal>("zenith_engine.decal", version);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_lens_is_saved_and_loaded() -> Result<(), serde_json::Error> {
		let lens: DepthOfField = serde_json::from_str(r#"{ "Focus": { "Named": "Hero" }, "Blades": 6 }"#)?;
		assert_eq!(lens.focus, Focus::Named("Hero".into()));
		assert_eq!((lens.blades, lens.lens), (6, Lens::default()));
		for lens in [
			lens,
			DepthOfField {
				focus: Focus::Center,
				lens: Lens::Plain { sharp: 1.0, full: 4.0 },
				quality: BlurQuality::High,
				..DepthOfField::default()
			},
		] {
			assert_eq!(
				serde_json::from_str::<DepthOfField>(&serde_json::to_string(&lens)?)?,
				lens
			);
		}
		Ok(())
	}

	#[test]
	fn a_camera_with_only_some_fields_gets_the_rest_by_default() -> Result<(), serde_json::Error> {
		let camera: Camera = serde_json::from_str(r#"{ "Order": 3 }"#)?;
		assert_eq!(camera.order, 3);
		assert_eq!(camera.projection, Projection::default());
		assert_eq!(camera.target, CameraTarget::Window);
		Ok(())
	}

	#[test]
	fn lights_saved_before_they_had_shadows_still_load() -> Result<(), serde_json::Error> {
		let point: PointLight = serde_json::from_str(r#"{ "Color": [1, 1, 1], "Intensity": 2, "Range": 3 }"#)?;
		let spot: SpotLight = serde_json::from_str(
			r#"{ "Color": [1, 1, 1], "Intensity": 2, "Range": 3, "InnerAngle": 0.1, "OuterAngle": 0.2 }"#,
		)?;
		assert!(!point.shadows && !spot.shadows);
		Ok(())
	}

	#[test]
	fn projections_look_along_minus_z_into_zero_to_one_depth() {
		let ortho = Projection::Orthographic {
			height: 2.0,
			near: 1.0,
			far: 3.0,
		};
		let matrix = ortho.matrix((200, 100));
		let near = matrix.project_point3(glam::Vec3::new(0.0, 0.0, -1.0));
		let far = matrix.project_point3(glam::Vec3::new(0.0, 0.0, -3.0));
		assert!(near.z.abs() < 1e-5, "{near}");
		assert!((far.z - 1.0).abs() < 1e-5, "{far}");
		// The width follows the aspect: x = 2 is the edge of a 200 x 100 view.
		let edge = matrix.project_point3(glam::Vec3::new(2.0, 0.0, -2.0));
		assert!((edge.x - 1.0).abs() < 1e-5, "{edge}");
	}
}
