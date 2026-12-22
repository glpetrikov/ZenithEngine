//! Where things are in the world, in `f64`.
//!
//! A `Transform` is relative to the parent of the entity (`ChildOf`), so the
//! place of a child is put together from all of its parents. That is done in
//! `f64`, and only what is left after the position of the camera is taken off
//! goes to the GPU as `f32`: a child far from the origin stays where it
//! belongs, and a thing that hangs on the camera does not shake with it.

use bevy_ecs::{
	component::Component,
	entity::Entity,
	hierarchy::ChildOf,
	resource::Resource,
	system::{Query, Res, SystemParam},
};
use glam::{DMat3, DQuat, DVec3, Mat3, Quat};
use zenith_components::Transform;

/// The most parents a thing can have above it. More of them are a circle.
const MAX_DEPTH: usize = 256;

/// The transform of an entity a tick ago, for things that move in ticks of a
/// fixed length (physics): the picture is drawn between the two.
///
/// What runs the ticks writes it before each of them, and [`TickAlpha`] every
/// frame. An entity without it is drawn at its `Transform`. It is not saved.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct PreviousTransform(pub Transform);

/// How far the time of the frame is from the last tick to the next, 0 to 1: at
/// 0 a thing is drawn where it was a tick ago ([`PreviousTransform`]), at 1
/// where it is now. Without the resource it is 1.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct TickAlpha(pub f64);

/// The place of a thing in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
	pub position: DVec3,
	/// The turn and the scale (and the shear, when a parent is stretched along
	/// one axis and the child is turned).
	pub linear: DMat3,
	/// The turn alone.
	pub rotation: DQuat,
}

impl Place {
	fn new(position: DVec3, rotation: Quat, scale: DVec3) -> Self {
		let rotation = rotation.as_dquat();
		// The length of an `f32` quaternion is not quite 1, which would scale
		// the place of a child far away from its parent.
		let length = rotation.length();
		let turn = if length > 0.0 {
			rotation / length
		} else {
			DQuat::IDENTITY
		};
		Self {
			position,
			linear: DMat3::from_quat(turn) * DMat3::from_diagonal(scale),
			rotation,
		}
	}

	/// The place of `transform`, which has no parent.
	pub fn of(transform: &Transform) -> Self {
		Self::new(transform.position, transform.orientation, transform.scale)
	}

	/// The place `alpha` of the way from `before` to `now`.
	pub fn between(before: &Transform, now: &Transform, alpha: f64) -> Self {
		let alpha = alpha.clamp(0.0, 1.0);
		#[allow(clippy::cast_possible_truncation)] // 0 to 1
		let turn = before.orientation.slerp(now.orientation, alpha as f32);
		Self::new(
			before.position.lerp(now.position, alpha),
			turn,
			before.scale.lerp(now.scale, alpha),
		)
	}

	/// The place in the world of a thing that is at `child` relative to this
	/// one.
	#[must_use]
	pub fn child(&self, child: &Self) -> Self {
		Self {
			position: self.position + self.linear * child.position,
			linear: self.linear * child.linear,
			rotation: self.rotation * child.rotation,
		}
	}

	pub fn turn(&self) -> Quat {
		self.rotation.as_quat()
	}

	pub fn matrix(&self) -> Mat3 {
		self.linear.as_mat3()
	}
}

/// What the place of an entity is made of.
pub type Placed = (
	&'static Transform,
	Option<&'static PreviousTransform>,
	Option<&'static ChildOf>,
);

/// Finds the places of entities.
#[derive(SystemParam)]
pub struct Places<'w, 's> {
	parents: Query<
		'w,
		's,
		(
			Option<&'static Transform>,
			Option<&'static PreviousTransform>,
			Option<&'static ChildOf>,
		),
	>,
	alpha: Option<Res<'w, TickAlpha>>,
}

impl Places<'_, '_> {
	fn local(&self, transform: &Transform, previous: Option<&PreviousTransform>) -> Place {
		match (previous, &self.alpha) {
			(Some(previous), Some(alpha)) => Place::between(&previous.0, transform, alpha.0),
			_ => Place::of(transform),
		}
	}

	/// The place in the world of an entity with these components.
	pub fn of(
		&self,
		(transform, previous, parent): (&Transform, Option<&PreviousTransform>, Option<&ChildOf>),
	) -> Place {
		let mut place = self.local(transform, previous);
		let mut next: Option<Entity> = parent.map(ChildOf::parent);
		for _ in 0..MAX_DEPTH {
			// A parent without a `Transform` only holds its children together.
			let Some((transform, previous, parent)) = next.and_then(|entity| self.parents.get(entity).ok()) else {
				break;
			};
			if let Some(transform) = transform {
				place = self.local(transform, previous).child(&place);
			}
			next = parent.map(ChildOf::parent);
		}
		place
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn at(position: DVec3, orientation: Quat, scale: DVec3) -> Transform {
		Transform {
			position,
			orientation,
			scale,
		}
	}

	#[test]
	fn a_child_is_scaled_turned_and_moved_by_its_parent() {
		let parent = Place::of(&at(
			DVec3::new(10.0, 0.0, 0.0),
			Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
			DVec3::splat(2.0),
		));
		let child = Place::of(&at(DVec3::new(1.0, 0.0, 0.0), Quat::IDENTITY, DVec3::ONE));
		let place = parent.child(&child);
		assert!(
			(place.position - DVec3::new(10.0, 0.0, -2.0)).length() < 1e-6,
			"{place:?}"
		);
		assert!((place.linear.x_axis.length() - 2.0).abs() < 1e-9);
	}

	#[test]
	fn between_two_ticks_a_thing_is_in_between_also_far_away() {
		let far = 1.0e7;
		let before = at(DVec3::new(far, 0.0, 0.0), Quat::IDENTITY, DVec3::ONE);
		let now = at(DVec3::new(far + 0.01, 0.0, 0.0), Quat::from_rotation_y(1.0), DVec3::ONE);
		let place = Place::between(&before, &now, 0.25);
		assert!((place.position.x - far - 0.0025).abs() < 1e-8, "{}", place.position.x);
		assert!(place.turn().angle_between(Quat::from_rotation_y(0.25)) < 1e-3);
		assert_eq!(Place::between(&before, &now, 1.0).position, now.position);
	}

	#[test]
	fn a_rotation_of_zeros_is_no_rotation() {
		let zeros = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0);
		assert_eq!(Place::of(&at(DVec3::ZERO, zeros, DVec3::ONE)).linear, DMat3::IDENTITY);
	}
}
