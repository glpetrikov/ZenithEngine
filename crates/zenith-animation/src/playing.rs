//! A motion that is played: where its clips are, how much each has, and how
//! they go on together.

use std::sync::Arc;

use zenith_error::ZResult;

use crate::{
	clip::{Baked, Motion as Moved, Variant},
	curves::PartCurve,
	motion::Motion,
	ozz::{Pose, Sampler},
	spring::Spring,
};

/// The shortest time a clip can have here: a pose has none, and it divides.
const SHORTEST: f64 = 1.0e-3;

/// A clip of a motion.
pub struct Part {
	/// `None`: the clip is not there.
	pub baked: Option<Arc<Baked>>,
	pub speed: f32,
	/// When the feet come down, each later than the one before it.
	steps: Vec<f64>,
	pub sampler: Sampler,
	pub pose: Pose,
	/// How much it has in the motion.
	pub weight: f32,
	/// In seconds from the start of the clip.
	pub time: f32,
	/// The values the clip has besides its joints.
	pub curves: Vec<PartCurve>,
}

impl Part {
	pub fn new(baked: Option<Arc<Baked>>, speed: f32, steps: &[f32], joints: usize) -> Self {
		let duration = baked.as_ref().map_or(0.0, |baked| baked.duration);
		let mut unrolled: Vec<f64> = Vec::with_capacity(steps.len());
		for step in steps {
			let mut step = f64::from(*step);
			while duration > 0.0 && unrolled.last().is_some_and(|before| step <= *before) {
				step += f64::from(duration);
			}
			unrolled.push(step);
		}
		Self {
			baked,
			speed,
			steps: unrolled,
			sampler: Sampler::new(joints),
			pose: Pose::default(),
			weight: 1.0,
			time: 0.0,
			curves: Vec::new(),
		}
	}

	/// How far its clip is, 0 to 1.
	pub fn ratio(&self) -> f32 {
		(f64::from(self.time) / self.duration()) as f32
	}

	/// How long it takes at its own speed.
	#[allow(clippy::cast_possible_truncation)] // a few seconds
	fn length(&self) -> f32 {
		self.duration() as f32 / self.speed.abs().max(1e-3)
	}

	fn duration(&self) -> f64 {
		self.baked
			.as_ref()
			.map_or(SHORTEST, |baked| f64::from(baked.duration).max(SHORTEST))
	}

	/// Where the clip is when the motion is at `ratio`, in seconds. It goes on
	/// past its end when `ratio` goes past 1.
	fn time_at(&self, ratio: f64, stepped: bool) -> f64 {
		let count = self.steps.len();
		if !stepped || count < 2 {
			return ratio * self.duration();
		}
		let round = ratio.floor();
		let along = (ratio - round) * count as f64;
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to the number of steps
		let at = (along as usize).min(count - 1);
		let from = self.steps[at];
		let to = self
			.steps
			.get(at + 1)
			.copied()
			.unwrap_or_else(|| self.steps[0] + self.duration());
		round.mul_add(self.duration(), (to - from).mul_add(along - at as f64, from))
	}

	/// The other way around.
	fn ratio_at(&self, time: f64, stepped: bool) -> f64 {
		let count = self.steps.len();
		if !stepped || count < 2 {
			return time / self.duration();
		}
		let time = if time < self.steps[0] {
			time + self.duration()
		} else {
			time
		};
		let at = self.steps.partition_point(|step| *step <= time).saturating_sub(1);
		let from = self.steps[at];
		let to = self
			.steps
			.get(at + 1)
			.copied()
			.unwrap_or_else(|| self.steps[0] + self.duration());
		(at as f64 + (time - from) / (to - from)) / count as f64
	}
}

/// Whether the feet come down as often in all of `parts`. Those that stand have
/// no steps, and nothing to put in step.
fn are_in_step(parts: &[Part]) -> bool {
	let mut counts = parts.iter().map(|part| part.steps.len()).filter(|count| *count > 0);
	let first = counts.next();
	first.is_some_and(|first| first > 1) && counts.all(|count| Some(count) == first)
}

/// What a clip went over in a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Passed {
	pub before: f32,
	pub now: f32,
	/// How often it went over its end (under 0: over its start).
	pub loops: i32,
	/// Which way it went.
	pub step: f32,
}

/// A motion of a layer that is played, or fades out under a newer one.
pub struct Playing {
	pub motion: Arc<Motion>,
	pub variant: Variant,
	pub parts: Vec<Part>,
	/// How far it is, 0 to 1. It counts the steps of the feet if all the clips
	/// have the same number of them, so that they come down together.
	pub ratio: f64,
	stepped: bool,
	/// How much of it was played since it began: 2 is twice.
	pub played: f32,
	/// It goes on together with the motion under it while it fades in.
	pub in_step: bool,
	/// How long it is there, and how long it takes to be there fully.
	pub age: f32,
	pub fade: f32,
	pub speed: f32,
	pub looping: bool,
	/// The parameter with the speed it has to keep up with.
	pub match_speed: Option<String>,
	/// The parameter with the angle that is left to turn, in degrees.
	pub match_turn: Option<String>,
	/// Multiplied with `speed`: how fast it is to fit the way.
	rate: f32,
	/// Multiplied with the turn it takes the entity around by.
	turn: f32,
	/// The values its mix follows.
	values: Option<[Spring; 2]>,
}

/// What [`Playing::go_on`] did.
#[derive(Default)]
pub struct Went {
	/// The step over the ground.
	pub moved: Moved,
	/// The clip that has the most in it, by its number, and what it went over.
	pub leading: Option<(usize, Passed)>,
}

impl Playing {
	pub fn new(motion: Arc<Motion>, variant: Variant, parts: Vec<Part>, looping: bool) -> Self {
		let stepped = looping && are_in_step(&parts);
		let mut playing = Self {
			motion,
			variant,
			stepped,
			parts,
			ratio: 0.0,
			played: 0.0,
			in_step: false,
			age: 0.0,
			fade: 0.0,
			speed: 1.0,
			looping,
			match_speed: None,
			match_turn: None,
			rate: 1.0,
			turn: 1.0,
			values: None,
		};
		playing.weigh([0.0; 2]);
		playing.seek_ratio(0.0);
		playing
	}

	pub fn set_looping(&mut self, looping: bool) {
		if self.looping != looping {
			let time = self.leading().map_or(0.0, |at| self.parts[at].time);
			self.looping = looping;
			self.stepped = looping && are_in_step(&self.parts);
			self.seek(time);
		}
	}

	/// Whether there is nothing to play.
	pub fn is_empty(&self) -> bool {
		self.parts.iter().all(|part| part.baked.is_none())
	}

	/// How much of it covers the motions before it, 0 to 1.
	pub fn presence(&self) -> f32 {
		if self.fade <= 0.0 || self.age >= self.fade {
			return 1.0;
		}
		let part = (self.age / self.fade).clamp(0.0, 1.0);
		part * part * 2.0f32.mul_add(-part, 3.0)
	}

	/// The mix follows `values` for `step` seconds. Returns whether it changed.
	pub fn follow(&mut self, values: [f32; 2], step: f32) -> bool {
		if matches!(*self.motion, Motion::Clip(_)) {
			return false;
		}
		let smooth = self.motion.smooth();
		let known = self.values.is_some();
		let springs = self.values.get_or_insert_with(|| values.map(Spring::at));
		if known && springs.iter().zip(values).all(|(spring, value)| spring.rests_at(value)) {
			return false;
		}
		for (spring, value) in springs.iter_mut().zip(values) {
			spring.follow(value, smooth, step);
		}
		let now = springs.map(|spring| spring.value);
		self.weigh(now);
		true
	}

	fn weigh(&mut self, value: [f32; 2]) {
		let mut weights = self.motion.weights(value);
		for (weight, part) in weights.iter_mut().zip(&self.parts) {
			// Those that are not there leave their part to the others.
			if part.baked.is_none() {
				*weight = 0.0;
			}
			// A long clip has more way in it than a short one of the same
			// speed: with this the speeds are mixed as the weights say, not the
			// ways.
			*weight /= part.length();
		}
		let sum: f32 = weights.iter().sum();
		for (weight, part) in weights.into_iter().zip(&mut self.parts) {
			part.weight = if sum > 0.0 { weight / sum } else { 0.0 };
		}
	}

	/// The values its mix follows now.
	pub fn values(&self) -> Option<[f32; 2]> {
		self.values.map(|springs| springs.map(|spring| spring.value))
	}

	/// How long all of it takes at its speed, in seconds: between those of its
	/// clips.
	pub fn duration(&self) -> f64 {
		let sum: f64 = self
			.parts
			.iter()
			.map(|part| f64::from(part.weight * part.length()))
			.sum();
		sum.max(SHORTEST)
	}

	/// The step over the ground when it is played once.
	fn whole_motion(&self) -> Moved {
		let steps: Vec<(f32, Moved)> = self
			.parts
			.iter()
			.filter_map(|part| Some((part.weight, part.baked.as_ref()?.whole_motion())))
			.collect();
		Moved::mix(&steps)
	}

	/// How fast it goes over the ground when it is played at its own speed, in
	/// meters a second.
	pub fn pace(&self) -> f32 {
		#[allow(clippy::cast_possible_truncation)] // a few seconds
		let duration = self.duration() as f32;
		self.whole_motion().place.length() / duration
	}

	/// It is played as fast as it has to be to go `speed` meters a second.
	pub fn keep_up(&mut self, speed: f32) {
		/// Slower and faster than this it does not look like walking.
		const RANGE: std::ops::RangeInclusive<f32> = 0.4..=2.5;
		let pace = self.pace();
		self.rate = if pace > 0.05 && speed.is_finite() {
			(speed / pace).clamp(*RANGE.start(), *RANGE.end())
		} else {
			1.0
		};
	}

	/// What is left of it takes the entity around by `angle`, in radians, if
	/// the clip turns to that side.
	pub fn turn_by(&mut self, angle: f32) {
		let left: f32 = self
			.parts
			.iter()
			.filter_map(|part| {
				let baked = part.baked.as_ref()?;
				Some(part.weight * baked.travel(part.time, baked.duration, 0).yaw)
			})
			.sum();
		// At its end there is nothing to make larger.
		if left.abs() > 0.02 {
			self.turn = (angle / left).clamp(0.0, 2.0);
		}
	}

	/// The clip that has the most.
	pub fn leading(&self) -> Option<usize> {
		(0..self.parts.len())
			.filter(|at| self.parts[*at].baked.is_some())
			.max_by(|a, b| self.parts[*a].weight.total_cmp(&self.parts[*b].weight))
	}

	/// Goes to `time` seconds in its leading clip, without anything happening.
	pub fn seek(&mut self, time: f32) {
		let Some(part) = self.leading().and_then(|at| self.parts.get(at)) else {
			return;
		};
		let time = f64::from(time).clamp(0.0, part.duration());
		let ratio = part.ratio_at(time, self.stepped);
		self.seek_ratio(ratio);
	}

	pub fn seek_ratio(&mut self, ratio: f64) {
		// The end of a clip is not its start, though both are the same foot.
		self.ratio = if (0.0..=1.0).contains(&ratio) {
			ratio
		} else {
			ratio.rem_euclid(1.0)
		};
		for part in &mut self.parts {
			let time = part.time_at(self.ratio, self.stepped);
			part.time = if time > part.duration() {
				time.rem_euclid(part.duration()) as f32
			} else {
				time as f32
			};
		}
	}

	/// Starts where `other` is, so that the same foot is down.
	pub fn in_step_with(&mut self, other: &Self) {
		self.seek_ratio(other.ratio);
		self.in_step = self.looping && other.looping;
	}

	/// It is at its end and does not loop.
	pub fn is_finished(&self) -> bool {
		!self.looping
			&& if self.speed < 0.0 {
				self.ratio <= 0.0
			} else {
				self.ratio >= 1.0
			}
	}

	/// How far it is, 0 to 1.
	pub const fn phase(&self) -> f32 {
		self.ratio as f32
	}

	/// How many seconds are left to its end.
	pub fn left(&self) -> f32 {
		let tempo = self.tempo();
		let left = if tempo < 0.0 { self.ratio } else { 1.0 - self.ratio };
		if tempo == 0.0 {
			f32::INFINITY
		} else {
			(left / tempo.abs()) as f32
		}
	}

	/// How much of it is played in a second.
	pub fn tempo(&self) -> f64 {
		f64::from(self.speed * self.rate) / self.duration()
	}

	/// It goes on by `by` of its length.
	pub fn go_on(&mut self, by: f64) -> Went {
		let before = self.ratio;
		let next = if self.looping {
			before + by
		} else {
			(before + by).clamp(0.0, 1.0)
		};
		self.go_to(next)
	}

	/// Goes from where it is to `next` (past 1: over the end).
	pub fn go_to(&mut self, next: f64) -> Went {
		let before = self.ratio;
		self.played += (next - before).abs() as f32;
		let leading = self.leading();
		let mut went = Went::default();
		let mut steps: Vec<(f32, Moved)> = Vec::new();
		for (at, part) in self.parts.iter_mut().enumerate() {
			let duration = part.duration();
			let [from, to] = [before, next].map(|ratio| part.time_at(ratio, self.stepped));
			let wrap = |time: f64| {
				if self.looping {
					(time.rem_euclid(duration) as f32, (time / duration).floor() as i32)
				} else {
					(time as f32, 0)
				}
			};
			let ((from_time, from_round), (time, round)) = (wrap(from), wrap(to));
			part.time = time;
			let Some(baked) = &part.baked else {
				continue;
			};
			let passed = Passed {
				before: from_time,
				now: time,
				loops: round - from_round,
				step: (to - from) as f32,
			};
			if self.variant == Variant::InPlace && part.weight > 0.0 {
				steps.push((part.weight, baked.travel(passed.before, passed.now, passed.loops)));
			}
			if Some(at) == leading {
				went.leading = Some((at, passed));
			}
		}
		went.moved = Moved::mix(&steps);
		went.moved.yaw *= self.turn;
		self.ratio = if self.looping { next.rem_euclid(1.0) } else { next };
		went
	}

	/// Reads the poses of its clips.
	pub fn sample(&mut self) -> ZResult<()> {
		for part in self.parts.iter_mut().filter(|part| part.weight > 0.0) {
			if let Some(baked) = &part.baked {
				baked.sample(&mut part.sampler, part.time, &mut part.pose)?;
			}
		}
		Ok(())
	}

	/// The clips are for another skeleton now.
	pub fn rebind(&mut self, joints: usize, mut find: impl FnMut(usize) -> Option<Arc<Baked>>) {
		for (at, part) in self.parts.iter_mut().enumerate() {
			part.baked = find(at);
			part.sampler = Sampler::new(joints);
		}
		let values = self.values().unwrap_or_default();
		self.weigh(values);
	}
}
