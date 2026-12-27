//! From where a game wants a body to go to the numbers its clips follow.

use bevy_ecs::{
	change_detection::DetectChangesMut,
	component::Component,
	entity::Entity,
	system::{Query, Res},
};
use glam::{DVec3, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zenith_components::{IsActive, Transform};

use crate::{
	clip::Motion as Moved,
	components::Animator,
	footing::{Ground, GroundRay},
	ik::wrapped,
	player::{AnimationClock, active},
	spring::Spring,
};

/// The parameters a [`Locomotion`] writes into the [`Animator`] of its entity.
pub mod parameter {
	/// How fast it goes, in meters a second.
	pub const SPEED: &str = "Speed";
	/// The same to its left and to its front, in its own space.
	pub const MOVE_X: &str = "MoveX";
	pub const MOVE_Z: &str = "MoveZ";
	/// How far it has to turn to face where it should, in degrees to the left.
	pub const TURN: &str = "Turn";
	/// 1 while it is wanted to go.
	pub const MOVING: &str = "Moving";
	/// 1 while it stands and has to turn on the spot.
	pub const TURNING: &str = "Turning";
}

/// What moves the entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Drive {
	/// The clips, by their root motion: the feet never slide, the way is a
	/// little different from what was wanted.
	#[default]
	Clips,
	/// The wanted velocity: the entity is exactly where it should be, and the
	/// clips are played so that they fit.
	Velocity,
	/// Something else, as physics: only the parameters are written.
	Nothing,
}

/// Where a body should go. The game writes [`velocity`](Self::velocity) and
/// [`facing`](Self::facing); the parameters in [`parameter`] follow without
/// jumps.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
#[require(LocomotionState)]
pub struct Locomotion {
	/// Where to, over the ground of the world, in meters a second.
	pub velocity: Vec3,
	/// Where it should face, a direction in the world. `None`: where it goes.
	pub facing: Option<Vec3>,
	pub drive: Drive,
	/// How fast it gets faster and slower, in meters a second each second.
	pub acceleration: f32,
	pub deceleration: f32,
	/// How fast it turns while it goes, in degrees a second.
	pub turn_speed: f32,
	/// Standing, it faces something to a side with its upper body up to this
	/// angle, and turns on the spot when it is further.
	pub turn_angle: f32,
	/// The entity is kept on the [`Ground`]: how far up and down it looks for
	/// it. 0: something else does that, as physics.
	pub follow_ground: f32,
}

/// Where a [`Locomotion`] is on the way to what was wanted. It comes with it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct LocomotionState {
	velocity: Vec2,
	turning: bool,
	/// How far the entity is over the ground under it.
	height: Spring,
}

impl Default for Locomotion {
	fn default() -> Self {
		Self {
			velocity: Vec3::ZERO,
			facing: None,
			drive: Drive::Clips,
			acceleration: 6.0,
			deceleration: 8.0,
			turn_speed: 360.0,
			turn_angle: 60.0,
			follow_ground: 0.0,
		}
	}
}

/// Slower than this is standing.
const STANDS: f32 = 0.05;
/// It has turned as far as it should when it is this close, in degrees.
const TURNED: f32 = 3.0;

/// The bodies go where they are wanted, and the clips are told.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)] // a system
pub fn walk(
	clock: Res<AnimationClock>,
	ground: Option<Res<Ground>>,
	mut bodies: Query<(
		Entity,
		&Locomotion,
		&mut LocomotionState,
		&mut Animator,
		&mut Transform,
		Option<&IsActive>,
	)>,
) {
	let step = clock.step();
	if step <= 0.0 {
		return;
	}
	let ground = ground.as_deref();
	bodies
		.par_iter_mut()
		.for_each(|(entity, body, mut now, mut animator, mut transform, is_active)| {
			if active(is_active) && animator.playing {
				let told = body.go(&mut now, step, &mut transform);
				if let Some(ground) = ground {
					body.stay_on(&mut now, ground, entity, step, &mut transform);
				}
				// What is played did not change, only the numbers it follows.
				let animator = animator.bypass_change_detection();
				for (name, value) in told {
					animator.set(name, value);
				}
			}
		});
}

/// Where `orientation` faces, as a turn from +z to the left.
fn faced(orientation: Quat) -> f32 {
	let forward = orientation * Vec3::Z;
	forward.x.atan2(forward.z)
}

/// `velocity` over the ground.
const fn flat(velocity: Vec3) -> Vec2 {
	Vec2::new(velocity.x, velocity.z)
}

impl LocomotionState {
	/// How fast it goes now, over the ground of the world.
	pub const fn velocity(&self) -> Vec3 {
		Vec3::new(self.velocity.x, 0.0, self.velocity.y)
	}
}

impl Locomotion {
	/// What of the steps of the clips moves the entity.
	pub fn lets(&self, now: &LocomotionState, clips: Moved) -> Moved {
		match self.drive {
			Drive::Clips => clips,
			// On the way it turns itself.
			Drive::Velocity if now.velocity.length() > STANDS => Moved::default(),
			Drive::Velocity => Moved {
				place: Vec3::ZERO,
				..clips
			},
			Drive::Nothing => Moved::default(),
		}
	}

	/// `step` seconds go by. Returns the parameters.
	fn go(&self, now: &mut LocomotionState, step: f32, transform: &mut Transform) -> [(&'static str, f32); 6] {
		let wanted = Some(flat(self.velocity))
			.filter(|velocity| velocity.is_finite())
			.unwrap_or_default();
		let is_moving = wanted.length() > STANDS;
		// It gets slower faster than it gets faster; a turn is both.
		let most = step
			* if wanted.length() < now.velocity.length() {
				self.deceleration
			} else {
				self.acceleration
			};
		now.velocity = now.velocity.move_towards(wanted, most.max(0.0));
		let speed = now.velocity.length();

		let faces = faced(transform.orientation);
		let to = self
			.facing
			.map(flat)
			.or_else(|| is_moving.then_some(wanted))
			.and_then(Vec2::try_normalize)
			.map_or(faces, |to| to.x.atan2(to.y));
		let left = wrapped(to - faces);
		let goes = is_moving || speed > STANDS;
		let turn = if goes {
			now.turning = false;
			// The last bit is slower, so that it does not stop with a jerk.
			let most = self.turn_speed.to_radians() * step * (left.abs() / 0.35).min(1.0);
			left.clamp(-most, most)
		} else {
			now.turning = left.abs().to_degrees()
				> if now.turning {
					TURNED
				} else {
					self.turn_angle.max(TURNED)
				};
			0.0
		};
		if self.drive != Drive::Nothing && turn != 0.0 {
			transform.orientation = (Quat::from_rotation_y(turn) * transform.orientation).normalize();
		}
		if self.drive == Drive::Velocity {
			transform.position += now.velocity().as_dvec3() * f64::from(step);
		}

		let own = transform.orientation.inverse() * now.velocity();
		let is = |yes: bool| if yes { 1.0 } else { 0.0 };
		[
			(parameter::SPEED, speed),
			(parameter::MOVE_X, own.x),
			(parameter::MOVE_Z, own.z),
			(parameter::TURN, (left - turn).to_degrees()),
			(parameter::MOVING, is(is_moving)),
			(parameter::TURNING, is(now.turning)),
		]
	}

	/// Keeps the entity on the ground; a step is taken softly.
	fn stay_on(
		&self,
		now: &mut LocomotionState,
		ground: &Ground,
		entity: Entity,
		step: f32,
		transform: &mut Transform,
	) {
		/// In how many seconds it gets up a step.
		const TIME: f32 = 0.4;
		if self.follow_ground <= 0.0 {
			return;
		}
		let reach = f64::from(self.follow_ground);
		let hit = ground.under(&GroundRay {
			entity,
			from: transform.position + DVec3::Y * reach,
			reach: reach * 2.0,
		});
		let Some(hit) = hit else {
			return;
		};
		// The spring is what is left between the entity and the ground: a jump
		// of the ground is a jump of it, not of the entity.
		#[allow(clippy::cast_possible_truncation)] // no more than it looks for
		let over = (transform.position.y - hit.position.y) as f32;
		now.height.value = over;
		now.height.follow(0.0, TIME, step);
		transform.position.y = hit.position.y + f64::from(now.height.value);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn told(all: &[(&'static str, f32)], name: &str) -> f32 {
		all.iter()
			.find(|(of, _)| *of == name)
			.map_or(f32::NAN, |(_, value)| *value)
	}

	#[test]
	fn it_gets_faster_and_turns_to_where_it_goes() {
		let (mut now, body) = (
			LocomotionState::default(),
			Locomotion {
				velocity: Vec3::X * 3.0,
				..Locomotion::default()
			},
		);
		let mut transform = Transform::default();
		let first = body.go(&mut now, 0.1, &mut transform);
		assert!((told(&first, parameter::SPEED) - 0.6).abs() < 1e-5);
		assert!(told(&first, parameter::MOVING) > 0.5);
		// It has turned by 36 degrees of the 90.
		assert!((told(&first, parameter::TURN) - 54.0).abs() < 1e-3);
		let mut last = first;
		for _ in 0..20 {
			last = body.go(&mut now, 0.1, &mut transform);
		}
		assert!((told(&last, parameter::MOVE_Z) - 3.0).abs() < 1e-3, "{last:?}");
		assert!(told(&last, parameter::MOVE_X).abs() < 0.02, "{last:?}");
		assert_eq!(transform.position, DVec3::ZERO, "the clips move it");
	}

	#[test]
	fn it_walks_sideways_when_it_faces_something() {
		let (mut now, body) = (
			LocomotionState::default(),
			Locomotion {
				velocity: Vec3::X * 1.2,
				facing: Some(Vec3::Z),
				drive: Drive::Velocity,
				..Locomotion::default()
			},
		);
		let mut transform = Transform::default();
		let mut last = body.go(&mut now, 0.1, &mut transform);
		for _ in 0..9 {
			last = body.go(&mut now, 0.1, &mut transform);
		}
		assert!((told(&last, parameter::MOVE_X) - 1.2).abs() < 1e-5);
		assert!(told(&last, parameter::MOVE_Z).abs() < 1e-5);
		assert!((faced(transform.orientation)).abs() < 1e-5);
		assert!(transform.position.x > 1.0, "{}", transform.position);
	}

	#[test]
	fn it_turns_on_the_spot_only_when_it_has_to() {
		let (mut now, mut body) = (
			LocomotionState::default(),
			Locomotion {
				facing: Some(Quat::from_rotation_y(0.8) * Vec3::Z),
				..Locomotion::default()
			},
		);
		let mut transform = Transform::default();
		// 46 degrees: the upper body does it.
		assert!(told(&body.go(&mut now, 0.1, &mut transform), parameter::TURNING) < 0.5);
		body.facing = Some(Vec3::X);
		let all = body.go(&mut now, 0.1, &mut transform);
		assert!(told(&all, parameter::TURNING) > 0.5);
		assert!((told(&all, parameter::TURN) - 90.0).abs() < 1e-3);
		assert!(faced(transform.orientation).abs() < 1e-6, "the clip turns it");
		// It goes on until it is there.
		transform.orientation = Quat::from_rotation_y(1.4);
		assert!(told(&body.go(&mut now, 0.1, &mut transform), parameter::TURNING) > 0.5);
		transform.orientation = Quat::from_rotation_y(1.55);
		assert!(told(&body.go(&mut now, 0.1, &mut transform), parameter::TURNING) < 0.5);
	}
}
