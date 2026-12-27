//! Puts the feet on the ground that is there: slopes, stones, steps.
//!
//! The clips are made on a floor. Each foot is as high over the real ground as
//! it was over the floor in the clip, the hips go down as far as the lower foot
//! needs it, and the knees take what is left.

use std::sync::Arc;

use bevy_ecs::{component::Component, entity::Entity, resource::Resource};
use glam::{DMat3, DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zenith_error::ZResult;
use zenith_renderer::places::Place;

use crate::{
	ik::{self, Bent, turn_of},
	spring::Spring,
};

/// A look straight down for the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundRay {
	/// Who asks: it does not stand on itself.
	pub entity: Entity,
	/// Where it starts, in the world.
	pub from: DVec3,
	/// How far down it goes.
	pub reach: f64,
}

/// The ground under a [`GroundRay`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundHit {
	pub position: DVec3,
	pub normal: Vec3,
}

type Find = dyn Fn(&GroundRay) -> Option<GroundHit> + Send + Sync;

/// What finds the ground. The game gives it to the world, with its physics or
/// its height map behind it; it is asked from many threads at once. Without it
/// the feet are where the clips have them.
#[derive(Resource, Clone)]
pub struct Ground(Arc<Find>);

impl Ground {
	pub fn new(find: impl Fn(&GroundRay) -> Option<GroundHit> + Send + Sync + 'static) -> Self {
		Self(Arc::new(find))
	}

	pub fn under(&self, ray: &GroundRay) -> Option<GroundHit> {
		(self.0)(ray).filter(|hit| hit.position.is_finite() && hit.normal.is_finite() && hit.normal.y > 0.0)
	}
}

/// The feet of an entity with an [`Animator`](crate::Animator) stand on the
/// [`Ground`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Footing {
	/// 0 to 1. A game turns it off while the body is in the air.
	pub weight: f32,
	/// The user track that is multiplied with `weight`.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub weight_track: Option<String>,
	/// How far over and under the floor of the entity a foot finds the ground,
	/// in meters.
	pub up: f32,
	pub down: f32,
	/// In how many seconds a foot gets to a ground that jumps, as at a step.
	pub time: f32,
	/// How far a foot is tilted to the ground at the most, in degrees.
	pub tilt: f32,
	/// A foot on the ground stays where it came down, up to this far from where
	/// the clip has it, in meters. 0: it slides when the clip does not fit the
	/// way.
	pub lock: f32,
}

impl Default for Footing {
	fn default() -> Self {
		Self {
			weight: 1.0,
			weight_track: None,
			up: 0.45,
			down: 0.45,
			time: 0.15,
			tilt: 35.0,
			lock: 0.12,
		}
	}
}

#[derive(Clone, Copy, Debug, Default)]
struct Foot {
	/// How high the ground under it is over the floor of the entity, and where
	/// the foot is on its way there.
	wanted: f32,
	offset: Spring,
	normal: Option<Vec3>,
	/// Where the clip had the ankle a frame ago, in the world.
	before: Option<DVec3>,
	/// Where the ankle came down, in the world.
	locked: Option<DVec3>,
	/// How far it is from where the clip has it, along x and z.
	slip: [Spring; 2],
}

/// What the feet remember from one frame to the next.
#[derive(Clone, Debug, Default)]
pub struct FootingState {
	weight: Option<Spring>,
	hips: Spring,
	feet: [Foot; 2],
	/// How high the entity was a frame ago. `None`: the feet were not looked at
	/// yet.
	floor: Option<f64>,
}

impl FootingState {
	/// The ground under each foot, and whether the foot stands on its place.
	pub fn stand(&self) -> [(Vec3, bool); 2] {
		self.feet
			.map(|foot| (foot.normal.unwrap_or(Vec3::Y), foot.locked.is_some()))
	}
}

/// Lower than this over the floor a foot of a clip stands on it, in meters.
const STANDS: f64 = 0.04;
/// Higher than this it is on its way, and does not lie on the ground.
const FLIES: f64 = 0.15;

/// A foot that goes over the ground slower than this has come down, in meters a
/// second.
const SLOW: f64 = 0.6;

/// How far ahead a foot in the air looks for a step, in seconds of its way.
const AHEAD: f64 = 0.15;

/// The matrix of a model whose entity is at `place`, and the way back.
struct Space<'a> {
	entity: Entity,
	place: DVec3,
	to_world: DMat3,
	to_model: DMat3,
	ground: &'a Ground,
	footing: &'a Footing,
}

impl Space<'_> {
	fn world(&self, at: Vec3) -> DVec3 {
		self.place + self.to_world * at.as_dvec3()
	}

	#[allow(clippy::cast_possible_truncation)] // meters around a body
	fn way(&self, way: DVec3) -> Vec3 {
		(self.to_model * way).as_vec3()
	}

	/// How far the leg of the foot `joint` is from getting to `ankle` when the
	/// hips go up by `lifted`.
	fn short(&self, bent: &Bent<'_>, joint: usize, ankle: DVec3, lifted: f64) -> f64 {
		/// A leg is not made straighter than this, if it is not in the clip.
		const STRAIGHT: f64 = 0.985;
		let (Some(knee), Some(hip)) = (bent.rig.above(joint, 1), bent.rig.above(joint, 2)) else {
			return 0.0;
		};
		let [foot, knee, hip] = [joint, knee, hip].map(|joint| self.world(bent.place(joint)));
		let whole = (hip - knee).length() + (knee - foot).length();
		let most = (whole * STRAIGHT).max((hip - foot).length());
		let way = hip + DVec3::Y * lifted - ankle;
		let aside = way.x.hypot(way.z);
		(way.y - aside.mul_add(-aside, most * most).max(0.0).sqrt()).max(0.0)
	}

	fn hit(&self, at: DVec3) -> Option<GroundHit> {
		self.ground.under(&GroundRay {
			entity: self.entity,
			from: DVec3::new(at.x, self.place.y + f64::from(self.footing.up), at.z),
			reach: f64::from(self.footing.up + self.footing.down),
		})
	}

	/// How high over the floor of the entity the ground is under a foot, and
	/// its normal.
	fn under(&self, ankle: DVec3, toe: Option<DVec3>) -> (f64, Vec3) {
		/// The ground under the toes is another one when it is this far off the
		/// slope under the ankle.
		const STEP: f64 = 0.02;
		// Over an edge the foot stays level.
		self.hit(ankle).map_or((0.0, Vec3::Y), |hit| {
			let normal = hit.normal.normalize();
			// The toes over a step lift the whole foot; on a slope they are
			// where the slope has them.
			let step_up = toe
				.and_then(|toe| Some((toe, self.hit(toe)?)))
				.map_or(0.0, |(toe, found)| {
					let way = toe - hit.position;
					let slope = -normal.as_dvec3().dot(DVec3::new(way.x, 0.0, way.z)) / f64::from(normal.y);
					found.position.y - hit.position.y - slope
				});
			let step_up = if step_up > STEP { step_up } else { 0.0 };
			(hit.position.y - self.place.y + step_up, normal)
		})
	}
}

/// Where a foot goes.
struct Step {
	/// In the world.
	ankle: DVec3,
	/// The rest is in the space of the model.
	tilt: Quat,
	/// How the clip has the foot.
	turn: Quat,
	knee: Vec3,
}

/// Puts the feet of `bent` on the ground. `time` is that of the frame,
/// `by_track` what the clips say about the weight.
#[allow(clippy::cast_possible_truncation, clippy::too_many_arguments)] // meters around a body
pub fn stand(
	bent: &mut Bent<'_>,
	footing: &Footing,
	state: &mut FootingState,
	feet: [usize; 2],
	ground: &Ground,
	(entity, place): (Entity, &Place),
	time: f32,
	by_track: f32,
) -> ZResult<()> {
	let wanted = (footing.weight * by_track).clamp(0.0, 1.0);
	let spring = state.weight.get_or_insert_with(|| Spring::at(wanted));
	spring.follow(wanted, 0.2, time);
	let weight = spring.value.clamp(0.0, 1.0);
	let to_model = place.linear.inverse();
	let hips = bent
		.rig
		.above(feet[0], 3)
		.filter(|hips| bent.rig.above(feet[1], 3) == Some(*hips));
	let (Some(hips), true) = (hips, to_model.is_finite() && weight > 0.0) else {
		state.floor = None;
		return Ok(());
	};
	let space = Space {
		entity,
		place: place.position,
		to_world: place.linear,
		to_model,
		ground,
		footing,
	};
	// The first time all is there at once.
	let risen = state
		.floor
		.replace(place.position.y)
		.map(|floor| place.position.y - floor)
		.filter(|risen| risen.abs() < 0.5);
	let started = risen.is_some();
	// A foot on the ground does not go up with the entity, and the hips have
	// their own way up: two at once would be a jerk.
	let risen = risen.unwrap_or(0.0) as f32;
	for foot in &mut state.feet {
		foot.offset.value -= risen;
	}
	state.hips.value -= risen;
	let smooth = if started { footing.time } else { 0.0 };

	let mut lowest = f32::INFINITY;
	let mut steps: Vec<Step> = Vec::with_capacity(2);
	for (joint, foot) in feet.into_iter().zip(&mut state.feet) {
		let step = foot.step(bent, &space, joint, weight, smooth, started, time);
		lowest = lowest.min(foot.offset.value.max(foot.wanted));
		steps.push(step);
	}

	// The hips go down to where the lower foot gets to the ground, and up when
	// both are higher. A straight leg does not get longer when its foot is held
	// aside: then they go down a little more.
	let lowest = lowest.clamp(-footing.down, footing.up);
	let short = feet
		.iter()
		.zip(&steps)
		.map(|(joint, step)| space.short(bent, *joint, step.ankle, f64::from(lowest * weight)))
		.fold(0.0, f64::max);
	state.hips.follow(lowest - short as f32, smooth * 3.0, time);
	let lowered = space.way(DVec3::Y * f64::from(state.hips.value * weight));
	bent.move_in_model(hips, lowered);
	bent.update(hips)?;

	for (joint, step) in feet.into_iter().zip(steps) {
		// A straight leg says nothing about its knee: it is in front.
		let knee = if step.knee.length() > 0.01 { step.knee } else { Vec3::Z };
		ik::reach(bent, joint, space.way(step.ankle - space.place), knee, 1.0, 1.0)?;
		let now = turn_of(&bent.joint(joint));
		bent.turn_in_model(joint, step.tilt * step.turn * now.inverse());
		bent.update(joint)?;
	}
	Ok(())
}

impl Foot {
	/// Where the foot with the ankle `joint` goes. `smooth` is how long it
	/// takes to get to another ground, `time` that of the frame.
	#[allow(clippy::cast_possible_truncation, clippy::too_many_arguments)] // meters around a body
	fn step(
		&mut self,
		bent: &Bent<'_>,
		space: &Space<'_>,
		joint: usize,
		weight: f32,
		smooth: f32,
		started: bool,
		time: f32,
	) -> Step {
		let place = bent.place(joint);
		let ankle = space.world(place);
		// How high the ankle is when the foot is flat on the floor.
		let sole = (space.to_world * bent.rig.rest[joint].w_axis.truncate().as_dvec3()).y;
		let over = ankle.y - space.place.y - sole;
		// How fast the clip has it over the ground.
		let speed = self
			.before
			.replace(ankle)
			.filter(|_| started && time > 0.0)
			.map(|before| (ankle - before) / f64::from(time))
			.map(|speed| DVec3::new(speed.x, 0.0, speed.z));
		let comes = over < STANDS && speed.is_none_or(|speed| speed.length() < SLOW);
		self.hold(ankle, over, comes, space.footing, started, time);
		let slip = self.slip();
		let toe = bent.rig.toe(joint).map(|toe| space.world(bent.place(toe)) + slip);
		let (mut height, normal) = space.under(ankle + slip, toe);
		// A foot in the air is lifted before it gets to a step, not in it.
		if let Some(speed) = speed
			&& over > STANDS * 0.5
		{
			let way = (speed * AHEAD).clamp_length_max(0.6);
			let toe = toe.unwrap_or(ankle) + way;
			height = or_above(height, space.hit(toe).map(|hit| hit.position.y - space.place.y));
		}

		// How much of the foot is on the ground.
		let lies = 1.0 - ((over - STANDS) / (FLIES - STANDS)).clamp(0.0, 1.0);
		// The sole of a tilted foot is not straight under the ankle.
		let tilted = sole * (1.0 / f64::from(normal.y.max(0.5)) - 1.0) * lies;
		self.wanted = (height + tilted) as f32;
		// Up faster than down: a foot in a step is seen, one over it is not.
		let part = if self.wanted > self.offset.value { 0.6 } else { 1.0 };
		self.offset.follow(self.wanted, smooth * part, time);
		let normal = if let (Some(before), true) = (self.normal, smooth > 0.0) {
			before
				.lerp(normal, 1.0 - left_after(smooth, time))
				.normalize_or(Vec3::Y)
		} else {
			normal
		};
		self.normal = Some(normal);

		let up = space.way(DVec3::Y).normalize_or(Vec3::Y);
		let normal = (space.to_world.transpose() * normal.as_dvec3())
			.as_vec3()
			.normalize_or(up);
		let tilt = limited(Quat::from_rotation_arc(up, normal), space.footing.tilt.to_radians());
		let above = |count| bent.rig.above(joint, count).map_or(place, |above| bent.place(above));
		Step {
			ankle: ankle + (slip + DVec3::Y * f64::from(self.offset.value)) * f64::from(weight),
			tilt: Quat::IDENTITY.slerp(tilt, weight * lies as f32),
			turn: turn_of(&bent.joint(joint)),
			knee: above(1) - above(2).midpoint(place),
		}
	}

	/// How far it is from where the clip has it.
	fn slip(&self) -> DVec3 {
		let [x, z] = self.slip.map(|slip| f64::from(slip.value));
		DVec3::new(x, 0.0, z)
	}

	/// A foot that is on the ground stays where it came down. `ankle` is where
	/// the clip has it, `over` how high over the floor; `comes`: it comes down
	/// there.
	#[allow(clippy::cast_possible_truncation)] // less than a step
	fn hold(&mut self, ankle: DVec3, over: f64, comes: bool, footing: &Footing, started: bool, step: f32) {
		let flat = |way: DVec3| DVec3::new(way.x, 0.0, way.z);
		let most = f64::from(footing.lock);
		if most <= 0.0 || !started {
			(self.locked, self.slip) = (None, <[Spring; 2]>::default());
			return;
		}
		match self.locked {
			Some(held) => {
				let away = flat(held - ankle);
				if over > STANDS * 1.25 || away.length() > most {
					self.locked = None;
					// After a jump of the entity there is nothing to hold on
					// to.
					if away.length() > most * 2.0 {
						self.slip = <[Spring; 2]>::default();
					}
				} else {
					self.slip = [away.x, away.z].map(|away| Spring::at(away as f32));
				}
			}
			None if comes && self.slip().length() < most * 0.5 => {
				self.locked = Some(ankle + self.slip());
			}
			None => {}
		}
		if self.locked.is_none() {
			// It gets back to the clip on its way through the air.
			for slip in &mut self.slip {
				slip.follow(0.0, footing.time * 2.0, step);
			}
		}
	}
}

/// What is left of a way after `step` seconds, if 99 percent of it are done in
/// `time`.
fn left_after(time: f32, step: f32) -> f32 {
	(-4.6 / time.max(1e-3) * step).exp()
}

/// `height`, or that of a step in front of it.
fn or_above(height: f64, ahead: Option<f64>) -> f64 {
	ahead.filter(|ahead| *ahead > height + 0.02).unwrap_or(height)
}

/// `turn`, no further than `most`.
fn limited(turn: Quat, most: f32) -> Quat {
	let (axis, angle) = turn.to_axis_angle();
	Quat::from_axis_angle(axis, angle.min(most.max(0.0)))
}
