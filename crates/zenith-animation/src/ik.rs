//! Bends the mixed pose to the goals of an [`Ik`](crate::Ik).

use glam::{Mat4, Quat, Vec3};
use zenith_error::ZResult;

use crate::{
	components::{Aim, GoalKind},
	ozz::{self, Look, Pose, Reach},
	rigs::LoadedRig,
	spring::Spring,
};

/// A pose that is being bent, and its joints in the space of the model.
pub struct Bent<'a> {
	pub rig: &'a LoadedRig,
	pub pose: Pose,
	pub joints: Vec<Mat4>,
}

impl<'a> Bent<'a> {
	pub fn new(rig: &'a LoadedRig, pose: Pose) -> ZResult<Self> {
		let mut joints = Vec::new();
		rig.skeleton.to_model(&pose, &rig.rig.root, &mut joints)?;
		Ok(Self { rig, pose, joints })
	}

	pub fn joint(&self, joint: usize) -> Mat4 {
		self.joints.get(joint).copied().unwrap_or_default()
	}

	pub fn place(&self, joint: usize) -> Vec3 {
		self.joint(joint).w_axis.truncate()
	}

	/// `joint` and what hangs on it are put together again.
	pub fn update(&mut self, joint: usize) -> ZResult<()> {
		self.rig
			.skeleton
			.to_model_from(&self.pose, joint, &self.rig.rig.root, &mut self.joints)
	}

	/// Moves `joint` by `way`, which is in the space of the model.
	pub fn move_in_model(&mut self, joint: usize, way: Vec3) {
		let above = self.rig.rig.joints[joint]
			.parent
			.map_or(self.rig.rig.root, |parent| self.joint(parent));
		let way = above.inverse().transform_vector3(way);
		if way.is_finite() {
			let mut local = self.pose.local(joint);
			local.translation += way;
			self.pose.set_local(joint, &local);
		}
	}

	/// Turns `joint` by `turn`, which is in the space of the model.
	pub fn turn_in_model(&mut self, joint: usize, turn: Quat) {
		let now = turn_of(&self.joint(joint));
		self.pose.turn(joint, now.inverse() * turn * now);
	}
}

/// The turn of a joint without its size.
pub fn turn_of(joint: &Mat4) -> Quat {
	let axis = |axis: glam::Vec4| axis.truncate().normalize_or_zero();
	let turn = Quat::from_mat3(&glam::Mat3::from_cols(
		axis(joint.x_axis),
		axis(joint.y_axis),
		axis(joint.z_axis),
	));
	if turn.is_finite() {
		turn.normalize()
	} else {
		Quat::IDENTITY
	}
}

/// What a goal remembers from one frame to the next.
#[derive(Clone, Copy, Debug, Default)]
pub struct GoalState {
	/// `None` until it is first seen.
	weight: Option<Spring>,
	/// Where its target was last, in the space of the model.
	target: Option<Vec3>,
	/// Where an [`Aim`] points, in radians.
	yaw: Spring,
	pitch: Spring,
	/// The target and how much of the goal is met, in this frame.
	pub met: Option<(Vec3, f32)>,
}

impl GoalState {
	/// `step` seconds go by. Returns the target, and how much of the goal is
	/// met now; nothing if there is nothing to do.
	pub fn follow(&mut self, target: Option<Vec3>, weight: f32, fade: f32, step: f32) -> Option<(Vec3, f32)> {
		let to = if target.is_some() { weight.clamp(0.0, 1.0) } else { 0.0 };
		// The first time it is there at once, as the first clip is; a target
		// that comes later is taken slowly.
		let spring = self.weight.get_or_insert_with(|| Spring::at(to));
		spring.follow(to, fade, step);
		let weight = spring.value.min(1.0);
		self.target = target.or(self.target);
		if weight <= 0.0 {
			(self.yaw, self.pitch) = (Spring::default(), Spring::default());
			return None;
		}
		Some((self.target?, weight))
	}
}

/// Turns the joints of `bent` so that `joint` meets a goal.
pub fn meet(
	bent: &mut Bent<'_>,
	state: &mut GoalState,
	joint: &str,
	kind: &GoalKind,
	target: Vec3,
	weight: f32,
	step: f32,
) -> ZResult<()> {
	let Some(end) = bent.rig.joint(joint) else {
		return Ok(());
	};
	match kind {
		GoalKind::Reach { pole, soften } => reach(bent, end, target, Vec3::from_array(*pole), *soften, weight),
		GoalKind::Look { forward, up } => {
			let turn = ozz::look(&Look {
				joint: bent.joint(end),
				target,
				forward: Vec3::from_array(*forward),
				up: Vec3::from_array(*up),
				weight,
			});
			if let Some(turn) = turn {
				bent.pose.turn(end, turn);
				bent.update(end)?;
			}
			Ok(())
		}
		GoalKind::Aim(aim) => turn_to(bent, state, end, aim, target, weight, step),
	}
}

/// Brings `end` to `target` with the two joints above it.
pub fn reach(bent: &mut Bent<'_>, end: usize, target: Vec3, pole: Vec3, soften: f32, weight: f32) -> ZResult<()> {
	let joints = &bent.rig.rig.joints;
	let Some((middle, start)) = joints
		.get(end)
		.and_then(|joint| joint.parent)
		.and_then(|middle| Some((middle, joints[middle].parent?)))
	else {
		return Ok(());
	};
	let turns = ozz::reach(&Reach {
		start: bent.joint(start),
		middle: bent.joint(middle),
		end: bent.joint(end),
		target,
		pole,
		soften,
		weight,
	});
	if let Some((of_start, of_middle)) = turns {
		bent.pose.turn(start, of_start);
		bent.pose.turn(middle, of_middle);
		bent.update(start)?;
	}
	Ok(())
}

/// A direction as a turn to the left of `front` and one up, in radians.
fn angles(direction: Vec3, front: f32) -> (f32, f32) {
	let flat = direction.x.hypot(direction.z);
	let yaw = if flat > 1e-6 {
		wrapped(direction.x.atan2(direction.z) - front)
	} else {
		0.0
	};
	(yaw, direction.y.atan2(flat))
}

/// The same angle between half a circle to the right and half a circle to the
/// left.
pub fn wrapped(angle: f32) -> f32 {
	use std::f32::consts::{PI, TAU};
	(angle + PI).rem_euclid(TAU) - PI
}

/// The turn that brings +z to the direction of [`angles`], without a roll.
fn turn_by(yaw: f32, pitch: f32, front: f32) -> Quat {
	Quat::from_rotation_y(yaw + front) * Quat::from_rotation_x(-pitch)
}

/// The joints of `aim` turn, all about one axis, until `end` faces `target`.
fn turn_to(
	bent: &mut Bent<'_>,
	state: &mut GoalState,
	end: usize,
	aim: &Aim,
	target: Vec3,
	weight: f32,
	step: f32,
) -> ZResult<()> {
	/// How often it is looked at anew: the joint that faces the target moves
	/// when the joints under it turn.
	const TRIES: usize = 4;
	/// A target behind stays on the side it was on, up to this far past it.
	const BEHIND: f32 = 2.4;

	let facing = Vec3::from_array(aim.facing).try_normalize().unwrap_or(Vec3::Z);
	let front = facing.x.atan2(facing.z);
	let mut chain: Vec<(usize, f32)> = aim
		.chain
		.iter()
		.filter_map(|of| Some((bent.rig.joint(&of.joint)?, of.share.max(0.0))))
		.collect();
	if chain.is_empty() {
		chain.push((end, 1.0));
	}
	chain.sort_by_key(|(joint, _)| *joint);
	let sum: f32 = chain.iter().map(|(_, share)| share).sum();
	let first = chain[0].0;
	if sum <= 0.0 {
		return Ok(());
	}

	// Where the joint faces: as far from the front as it is from its rest.
	let rest = bent.rig.rest.get(end).map_or(Quat::IDENTITY, turn_of);
	let faces = |bent: &Bent<'_>| angles(turn_of(&bent.joint(end)) * rest.inverse() * facing, front);
	let (most_yaw, most_pitch) = (aim.yaw.to_radians(), aim.pitch.to_radians());
	let side = state.yaw.value;
	let wanted = |bent: &Bent<'_>| {
		let (mut yaw, pitch) = angles(target - bent.place(end), front);
		if yaw.abs() > BEHIND && yaw * side < 0.0 {
			yaw = -yaw;
		}
		(yaw.clamp(-most_yaw, most_yaw), pitch.clamp(-most_pitch, most_pitch))
	};

	let start = faces(bent);
	let now = wanted(bent);
	if state.weight.is_none_or(|spring| spring.value >= 1.0) || state.yaw.value != 0.0 || state.pitch.value != 0.0 {
		state.yaw.follow(now.0, aim.time, step);
		state.pitch.follow(now.1, aim.time, step);
	} else {
		// It comes in with its weight: from where the clip looks.
		state.yaw = Spring::at(now.0);
		state.pitch = Spring::at(now.1);
	}
	let behind = (state.yaw.value - now.0, state.pitch.value - now.1);
	for _ in 0..TRIES {
		let to = wanted(bent);
		let part = |from: f32, to: f32| wrapped(to - from).mul_add(weight, from);
		let to = (part(start.0, to.0 + behind.0), part(start.1, to.1 + behind.1));
		let is = faces(bent);
		let turn = turn_by(to.0, to.1, front) * turn_by(is.0, is.1, front).inverse();
		let (axis, angle) = turn.to_axis_angle();
		let angle = wrapped(angle);
		if angle.abs() < 1e-4 {
			break;
		}
		for (joint, share) in &chain {
			bent.turn_in_model(*joint, Quat::from_axis_angle(axis, angle * share / sum));
		}
		bent.update(first)?;
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use std::f32::consts::{FRAC_PI_2, PI};

	use super::*;

	#[test]
	fn a_direction_and_its_turn_are_the_same() {
		for direction in [
			Vec3::new(1.0, 0.0, 1.0),
			Vec3::new(-2.0, 1.0, -0.5),
			Vec3::new(0.1, -3.0, 1.0),
		] {
			for front in [0.0, FRAC_PI_2] {
				let (yaw, pitch) = angles(direction, front);
				let back = turn_by(yaw, pitch, front) * Vec3::Z;
				assert!((back - direction.normalize()).length() < 1e-5, "{direction}: {back}");
			}
		}
		assert!(angles(Vec3::X, 0.0).0 > 0.0, "+x is to the left");
	}

	#[test]
	fn an_angle_stays_in_half_a_circle() {
		assert!((wrapped(1.5 * PI) + FRAC_PI_2).abs() < 1e-5);
		assert!((wrapped(-1.5 * PI) - FRAC_PI_2).abs() < 1e-5);
		assert!((wrapped(1.0) - 1.0).abs() < 1e-6);
	}
}
