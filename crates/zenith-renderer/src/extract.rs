//! The `Extracted*` resources and the `extract_*` systems that fill them from
//! the components.
//!
//! The rule: what is extracted holds no wgpu types and no references into the
//! world, so it can be handed to a render thread as it is. Every system clears
//! its `Vec` (the capacity stays) and copies from its query, leaving out the
//! entities that are not active.

use std::collections::HashMap;

use bevy_ecs::{
	entity::Entity,
	query::With,
	resource::Resource,
	system::{Query, Res, ResMut},
};
use glam::{DVec3, Mat3, Quat, Vec2, Vec3};
use zenith_components::{IsActive, Name, Time};

use crate::{
	assets::{AssetId, builtin},
	cache::GpuSubMesh,
	components::{
		AreaLight, AreaShape, BlurQuality, Camera, CameraTarget, ClearMode, Decal, DepthOfField, DirectionalLight,
		Environment, Focus, Lens, Materials, Model, PointLight, Pose, Projection, SpotLight, Sprite,
	},
	graph::{GraphId, ViewKey},
	passes::decals::unmirrored,
	places::{Placed, Places},
	targets::RenderTargetId,
	units,
};

/// Where a view comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewSource {
	/// The entity of a camera.
	Entity(Entity),
	/// A view the host added without an entity (the camera of the editor), by
	/// a number of its own.
	Host(u32),
	/// The camera that takes the pictures of the reflection probes
	/// ([`crate::reflection`]).
	Probe,
}

impl ViewSource {
	/// The same for the same camera every frame: a pass keeps its state per
	/// view by it.
	pub fn key(self) -> ViewKey {
		match self {
			Self::Entity(entity) => ViewKey(entity.to_bits()),
			Self::Host(number) => ViewKey((1 << 63) | u64::from(number)),
			Self::Probe => ViewKey(1 << 62),
		}
	}
}

/// What a view draws into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewTarget {
	/// The main output.
	Window,
	Target(RenderTargetId),
	/// The render texture `id` of `size` pixels (see `CameraTarget::Texture`).
	Texture {
		id: AssetId,
		size: (u32, u32),
	},
}

/// A camera of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedView {
	pub source: ViewSource,
	pub position: DVec3,
	pub rotation: Quat,
	pub projection: Projection,
	pub target: ViewTarget,
	pub viewport: Option<[f32; 4]>,
	pub order: i32,
	pub clear: ClearMode,
	pub graph: Option<GraphId>,
	/// The sky and its intensity.
	pub environment: Option<(AssetId, f32)>,
}

impl ExtractedView {
	/// The key of its source.
	pub fn key(&self) -> ViewKey {
		self.source.key()
	}
}

/// The lens of a camera of the frame ([`DepthOfField`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedFocus {
	/// How far away along the view it is sharp, in meters. `None`: what is in
	/// the middle of the picture.
	pub distance: Option<f32>,
	pub lens: Lens,
	pub max_radius: f32,
	pub quality: BlurQuality,
	pub blades: u32,
}

/// The lenses of the cameras that have one.
#[derive(Resource, Default, Debug)]
pub struct ViewFocus(Vec<(ViewKey, ExtractedFocus)>);

impl ViewFocus {
	pub fn get(&self, key: ViewKey) -> Option<&ExtractedFocus> {
		self.0.iter().find(|(of, _)| *of == key).map(|(_, focus)| focus)
	}
}

/// A model of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedMesh {
	pub entity: Entity,
	pub mesh: AssetId,
	pub material: AssetId,
	/// Those of single parts, by their number ([`Materials`]).
	pub materials: Vec<Option<AssetId>>,
	pub position: DVec3,
	/// The turn and the scale.
	pub linear: Mat3,
	/// What it is drawn in, if something moves it.
	pub pose: Option<Pose>,
}

impl ExtractedMesh {
	/// The material a part of the model is drawn with.
	pub fn material_of(&self, submesh: &GpuSubMesh) -> AssetId {
		let own = || {
			if self.material == builtin::OWN_MATERIALS {
				submesh.material.unwrap_or(builtin::MATERIAL)
			} else {
				self.material
			}
		};
		self.materials.get(submesh.slot).copied().flatten().unwrap_or_else(own)
	}
}

/// A sprite of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedSprite {
	pub entity: Entity,
	pub texture: AssetId,
	pub position: DVec3,
	pub rotation: Quat,
	pub size: Vec2,
	pub color: [f32; 4],
	pub uv_rect: Option<[f32; 4]>,
	pub order: i32,
}

/// A decal of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedDecal {
	pub entity: Entity,
	pub material: AssetId,
	pub position: DVec3,
	/// The sides of the box, as the columns of a matrix. They are not mirrored.
	pub linear: Mat3,
	pub opacity: f32,
	pub color: f32,
	pub normal: f32,
	pub gloss: f32,
	pub fade_angle: f32,
	pub draw_distance: f32,
	pub order: i32,
}

/// The decals of the frame, the lowest first.
#[derive(Resource, Default, Debug)]
pub struct ExtractedDecals {
	pub list: Vec<ExtractedDecal>,
	/// When those that do not stay were first seen (by [`Time::elapsed`]), and
	/// the lifetime they had.
	born: HashMap<Entity, (f64, f32)>,
}

/// A directional light of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedDirectionalLight {
	pub entity: Entity,
	/// The way the light travels.
	pub direction: Vec3,
	pub color: [f32; 3],
	/// 1 is [`units::NITS`] lux.
	pub illuminance: f32,
	pub shadows: bool,
	/// How strong it is in the fog.
	pub volumetric: f32,
}

/// A point light of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedPointLight {
	pub entity: Entity,
	pub position: DVec3,
	pub color: [f32; 3],
	/// 1 is [`units::NITS`] candelas.
	pub intensity: f32,
	pub range: f32,
	pub shadows: bool,
	/// How strong it is in the fog.
	pub volumetric: f32,
}

/// A spot light of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedSpotLight {
	pub entity: Entity,
	pub position: DVec3,
	/// The way the light shines.
	pub direction: Vec3,
	pub color: [f32; 3],
	/// 1 is [`units::NITS`] candelas.
	pub intensity: f32,
	pub range: f32,
	pub inner_angle: f32,
	pub outer_angle: f32,
	pub shadows: bool,
	/// How strong it is in the fog.
	pub volumetric: f32,
}

/// An area light of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedAreaLight {
	pub entity: Entity,
	pub position: DVec3,
	/// Its axes: X is along a rectangle and a tube, it shines along -Z.
	pub rotation: Quat,
	pub shape: AreaShape,
	pub color: [f32; 3],
	/// How bright its surface is: 1 is [`units::NITS`].
	pub luminance: f32,
	pub range: f32,
	pub two_sided: bool,
	pub shadows: bool,
	/// How strong it is in the fog.
	pub volumetric: f32,
}

/// The cameras of the frame, in the order they draw: by `order`, then by the
/// entity, so it is the same every frame. The views of [`ExtraViews`] come
/// among them.
#[derive(Resource, Default, Debug)]
pub struct ExtractedViews(pub Vec<ExtractedView>);

#[derive(Resource, Default, Debug)]
pub struct ExtractedMeshes(pub Vec<ExtractedMesh>);

#[derive(Resource, Default, Debug)]
pub struct ExtractedSprites(pub Vec<ExtractedSprite>);

#[derive(Resource, Default, Debug)]
pub struct ExtractedLights {
	pub directional: Vec<ExtractedDirectionalLight>,
	pub point: Vec<ExtractedPointLight>,
	pub spot: Vec<ExtractedSpotLight>,
	pub area: Vec<ExtractedAreaLight>,
}

impl ExtractedLights {
	pub const fn is_empty(&self) -> bool {
		self.directional.is_empty() && self.point.is_empty() && self.spot.is_empty() && self.area.is_empty()
	}
}

/// Views the host adds without an entity (the camera of the editor). They are
/// drawn every frame until the host takes them out.
#[derive(Resource, Default, Debug)]
pub struct ExtraViews(pub Vec<ExtractedView>);

/// An entity without `IsActive` is active.
fn active(is_active: Option<&IsActive>) -> bool {
	is_active.is_none_or(IsActive::is_active)
}

/// The cameras, and the views of the host, ordered.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn extract_cameras(
	cameras: Query<(Entity, &Camera, Placed, Option<&IsActive>, Option<&Environment>)>,
	places: Places,
	extra: Res<ExtraViews>,
	mut views: ResMut<ExtractedViews>,
) {
	views.0.clear();
	for (entity, camera, placed, is_active, environment) in &cameras {
		if !active(is_active) {
			continue;
		}
		let place = places.of(placed);
		let target = match camera.target {
			CameraTarget::Window => ViewTarget::Window,
			CameraTarget::Texture { id, size } => ViewTarget::Texture { id, size: size.into() },
		};
		views.0.push(ExtractedView {
			source: ViewSource::Entity(entity),
			position: place.position,
			rotation: place.turn(),
			projection: camera.projection,
			target,
			viewport: camera.viewport,
			order: camera.order,
			clear: camera.clear,
			graph: camera.graph,
			environment: environment.map(|environment| (environment.sky, environment.intensity)),
		});
	}
	views.0.extend(extra.0.iter().cloned());
	views.0.sort_by_key(|view| (view.order, view.key()));
}

/// The lenses of the cameras.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
#[allow(clippy::type_complexity)] // a query
pub fn extract_focus(
	cameras: Query<(Entity, &DepthOfField, Placed, Option<&IsActive>), With<Camera>>,
	named: Query<(Entity, &Name, Placed, Option<&IsActive>)>,
	places: Places,
	mut views: ResMut<ViewFocus>,
) {
	views.0.clear();
	for (entity, lens, placed, is_active) in &cameras {
		if !active(is_active) {
			continue;
		}
		let distance = match &lens.focus {
			Focus::Distance(distance) => Some(*distance),
			Focus::Center => None,
			Focus::Named(name) => {
				let target = named
					.iter()
					.filter(|(_, of, _, is_active)| of.name == *name && active(*is_active))
					.min_by_key(|(entity, ..)| *entity);
				let Some((_, _, target, _)) = target else {
					continue;
				};
				let camera = places.of(placed);
				let forward = (camera.turn() * Vec3::NEG_Z).as_dvec3();
				#[allow(clippy::cast_possible_truncation)] // a distance, not a place
				let distance = (places.of(target).position - camera.position).dot(forward) as f32;
				Some(distance.max(0.01))
			}
		};
		let focus = ExtractedFocus {
			distance,
			lens: lens.lens,
			max_radius: lens.max_radius,
			quality: lens.quality,
			blades: lens.blades,
		};
		views.0.push((ViewSource::Entity(entity).key(), focus));
	}
}

// A system takes its parameters by value, and a query says all it reads.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)]
pub fn extract_meshes(
	models: Query<(
		Entity,
		&Model,
		Option<&Materials>,
		Option<&Pose>,
		Placed,
		Option<&IsActive>,
	)>,
	places: Places,
	mut meshes: ResMut<ExtractedMeshes>,
) {
	meshes.0.clear();
	for (entity, model, materials, pose, placed, is_active) in &models {
		if active(is_active) {
			let place = places.of(placed);
			meshes.0.push(ExtractedMesh {
				entity,
				mesh: model.mesh,
				material: model.material,
				materials: materials.map_or_else(Vec::new, |materials| materials.parts.clone()),
				position: place.position,
				linear: place.matrix(),
				pose: pose.cloned(),
			});
		}
	}
}

/// How much is left of a decal after `age` seconds.
fn left_of(age: f32, lifetime: f32, fade_out: f32) -> f32 {
	if lifetime <= 0.0 {
		return 1.0;
	}
	((lifetime - age) / fade_out.clamp(1e-3, lifetime)).clamp(0.0, 1.0)
}

#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn extract_decals(
	decals: Query<(Entity, &Decal, Placed, Option<&IsActive>)>,
	places: Places,
	time: Option<Res<Time>>,
	mut extracted: ResMut<ExtractedDecals>,
) {
	let ExtractedDecals { list, born } = &mut *extracted;
	list.clear();
	born.retain(|entity, _| decals.contains(*entity));
	let now = time.map_or(0.0, |time| time.elapsed);
	for (entity, decal, placed, is_active) in &decals {
		if !active(is_active) {
			continue;
		}
		let left = if decal.lifetime > 0.0 {
			let (since, lifetime) = born.entry(entity).or_insert((now, decal.lifetime));
			// Another lifetime begins anew, and so does another world.
			if lifetime.to_bits() != decal.lifetime.to_bits() || now < *since {
				(*since, *lifetime) = (now, decal.lifetime);
			}
			#[allow(clippy::cast_possible_truncation)] // seconds
			let age = (now - *since) as f32;
			left_of(age, decal.lifetime, decal.fade_out)
		} else {
			born.remove(&entity);
			1.0
		};
		let place = places.of(placed);
		let size = Vec3::from(decal.size).max(Vec3::ZERO);
		if left <= 0.0 || size.min_element() <= 0.0 {
			continue;
		}
		list.push(ExtractedDecal {
			entity,
			material: decal.material,
			position: place.position,
			linear: unmirrored(place.matrix() * Mat3::from_diagonal(size)),
			opacity: decal.opacity * left,
			color: decal.color,
			normal: decal.normal,
			gloss: decal.gloss,
			fade_angle: decal.fade_angle,
			draw_distance: decal.draw_distance,
			order: decal.order,
		});
	}
	list.sort_by_key(|decal| (decal.order, decal.entity));
}

#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn extract_sprites(
	sprites: Query<(Entity, &Sprite, Placed, Option<&IsActive>)>,
	places: Places,
	mut extracted: ResMut<ExtractedSprites>,
) {
	extracted.0.clear();
	for (entity, sprite, placed, is_active) in &sprites {
		if active(is_active) {
			let place = places.of(placed);
			extracted.0.push(ExtractedSprite {
				entity,
				texture: sprite.texture,
				position: place.position,
				rotation: place.turn(),
				size: Vec2::from(sprite.size),
				color: sprite.color,
				uv_rect: sprite.uv_rect,
				order: sprite.order,
			});
		}
	}
}

#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn extract_lights(
	directional: Query<(Entity, &DirectionalLight, Placed, Option<&IsActive>)>,
	point: Query<(Entity, &PointLight, Placed, Option<&IsActive>)>,
	spot: Query<(Entity, &SpotLight, Placed, Option<&IsActive>)>,
	area: Query<(Entity, &AreaLight, Placed, Option<&IsActive>)>,
	places: Places,
	mut lights: ResMut<ExtractedLights>,
) {
	lights.directional.clear();
	lights.point.clear();
	lights.spot.clear();
	lights.area.clear();
	for (entity, light, placed, is_active) in &directional {
		if active(is_active) {
			let place = places.of(placed);
			lights.directional.push(ExtractedDirectionalLight {
				entity,
				direction: place.turn() * Vec3::NEG_Z,
				color: light.color,
				illuminance: light.illuminance / units::NITS,
				shadows: light.shadows,
				volumetric: light.volumetric.max(0.0),
			});
		}
	}
	for (entity, light, placed, is_active) in &point {
		if active(is_active) {
			let place = places.of(placed);
			lights.point.push(ExtractedPointLight {
				entity,
				position: place.position,
				color: light.color,
				intensity: light.candela() / units::NITS,
				range: light.range,
				shadows: light.shadows,
				volumetric: light.volumetric.max(0.0),
			});
		}
	}
	for (entity, light, placed, is_active) in &spot {
		if active(is_active) {
			let place = places.of(placed);
			lights.spot.push(ExtractedSpotLight {
				entity,
				position: place.position,
				direction: place.turn() * Vec3::NEG_Z,
				color: light.color,
				intensity: light.candela() / units::NITS,
				range: light.range,
				inner_angle: light.inner_angle.min(light.outer_angle),
				outer_angle: light.outer_angle.clamp(0.001, 1.55),
				shadows: light.shadows,
				volumetric: light.volumetric.max(0.0),
			});
		}
	}
	for (entity, light, placed, is_active) in &area {
		if active(is_active) {
			let place = places.of(placed);
			lights.area.push(ExtractedAreaLight {
				entity,
				position: place.position,
				rotation: place.turn(),
				shape: light.shape,
				color: light.color,
				luminance: light.nits() / units::NITS,
				range: light.range,
				two_sided: light.two_sided,
				shadows: light.shadows,
				volumetric: light.volumetric.max(0.0),
			});
		}
	}
}

#[cfg(test)]
mod tests {
	use super::left_of;

	#[test]
	fn a_decal_fades_at_the_end_of_its_lifetime() {
		let near = |a: f32, b: f32| (a - b).abs() < 1e-5;
		assert!(near(left_of(1000.0, 0.0, 1.0), 1.0), "it stays");
		assert!(near(left_of(7.0, 10.0, 2.0), 1.0));
		assert!(near(left_of(9.0, 10.0, 2.0), 0.5));
		assert!(near(left_of(11.0, 10.0, 2.0), 0.0));
		assert!(near(left_of(0.5, 1.0, 5.0), 0.5), "it fades all its life");
	}
}
