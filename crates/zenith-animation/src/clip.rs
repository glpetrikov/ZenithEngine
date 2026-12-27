//! From a clip of a model to what is played.

use std::{collections::HashMap, sync::OnceLock};

use glam::{Mat2, Mat4, Quat, Vec2, Vec3};
use zenith_error::ZResult;
use zenith_renderer::assets::import::rig::{Clip, Key, Rig, Trs, sample};

use crate::{
	ozz::{Animation, Keys, Pose, Sampler, Skeleton},
	thin::{self, Tolerance},
};

/// How often a motion that is taken out of a clip is read, in seconds.
const STEP: f32 = 1.0 / 30.0;

/// What a clip is made into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
	/// As it is.
	Plain,
	/// Without its walk over the ground, which goes to the entity
	/// ([`Baked::travel`]).
	InPlace,
	/// How it differs from its first pose.
	Additive,
}

/// A step over the ground: a turn about the vertical and a way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
	pub place: Vec3,
	pub yaw: f32,
}

impl Motion {
	/// This step, then `next`.
	#[must_use]
	pub fn then(self, next: Self) -> Self {
		Self {
			place: self.place + Quat::from_rotation_y(self.yaw) * next.place,
			yaw: self.yaw + next.yaw,
		}
	}

	/// The step from here to `there`, both from the same start.
	fn to(self, there: Self) -> Self {
		Self {
			place: Quat::from_rotation_y(-self.yaw) * (there.place - self.place),
			yaw: there.yaw - self.yaw,
		}
	}

	/// Steps with their weights, whose sum is 1, as one. It is a plain mean, as
	/// that of the poses is: the feet of the mixed pose go back as fast as the
	/// body goes on. (The job of ozz for this keeps the length of the way,
	/// which makes the feet slide between two directions.)
	pub fn mix(steps: &[(f32, Self)]) -> Self {
		steps.iter().fold(Self::default(), |sum, (weight, step)| Self {
			place: sum.place + step.place * *weight,
			yaw: step.yaw.mul_add(*weight, sum.yaw),
		})
	}

	fn between(a: Self, b: Self, t: f32) -> Self {
		Self {
			place: a.place.lerp(b.place, t),
			yaw: (b.yaw - a.yaw).mul_add(t, a.yaw),
		}
	}
}

/// A clip, ready for a skeleton.
pub struct Baked {
	animation: Animation,
	pub duration: f32,
	/// The ways of the joints that carry the others. The library keeps places
	/// in 16 bits: a walk of 50 m would go in steps of 3 cm.
	carriers: Vec<(usize, Vec<Key<Vec3>>)>,
	/// By the number of the target.
	pub morphs: HashMap<usize, Vec<Key<f32>>>,
	motion: Vec<Key<Motion>>,
	/// How many keys its joints had, and how many are left.
	pub keys: [usize; 2],
	/// When the feet come down, by the two joints that are the feet.
	steps: OnceLock<([usize; 2], Vec<f32>)>,
}

impl Baked {
	/// `clip` of `source` for the joints of `rig`. They are matched by name if
	/// the two are not the same model; joints only one of them has stay at
	/// rest.
	///
	/// An additive one is how it differs from the first pose of `from`, a clip
	/// of `source` too, or from its own.
	pub fn new(
		rig: &Rig,
		source: &Rig,
		clip: &Clip,
		variant: Variant,
		from: Option<&Clip>,
		tolerance: &Tolerance,
	) -> ZResult<Self> {
		let same = std::ptr::eq(rig, source);
		let joints: HashMap<&str, usize> = names(rig.joints.iter().map(|joint| joint.name.as_str()));
		let targets: HashMap<&str, usize> = names(rig.morphs.iter().map(|morph| morph.name.as_str()));
		let additive = variant == Variant::Additive;

		let joint_of = |joint: usize| {
			if same {
				return Some(joint);
			}
			let name = source.joints.get(joint)?.name.as_str();
			joints.get(name).copied()
		};
		let keys_of = |clip: &Clip| {
			let mut tracks: Vec<Keys> = rig.joints.iter().map(|joint| at_rest(joint.rest)).collect();
			for track in &clip.tracks {
				let Some(keys) = joint_of(track.joint).and_then(|joint| tracks.get_mut(joint)) else {
					continue;
				};
				if !track.translation.is_empty() {
					keys.translation.clone_from(&track.translation);
				}
				if !track.rotation.is_empty() {
					keys.rotation.clone_from(&track.rotation);
				}
				if !track.scale.is_empty() {
					keys.scale.clone_from(&track.scale);
				}
			}
			tracks
		};
		let mut tracks = keys_of(clip);
		if additive {
			let first = |keys: &Keys| Trs {
				translation: keys.translation.first().map_or(Vec3::ZERO, |(_, value)| *value),
				rotation: keys.rotation.first().map_or(Quat::IDENTITY, |(_, value)| *value),
				scale: keys.scale.first().map_or(Vec3::ONE, |(_, value)| *value),
			};
			let from: Vec<Trs> = from.map_or_else(
				|| tracks.iter().map(first).collect(),
				|from| keys_of(from).iter().map(first).collect(),
			);
			for (keys, from) in tracks.iter_mut().zip(&from) {
				take_off(keys, from);
			}
		}

		let mut motion = Vec::new();
		let carrying = if additive {
			Vec::new()
		} else {
			let mut carrying = carriers_of(rig, &tracks);
			if variant == Variant::InPlace
				&& let Some(joint) = carrying.first().copied().or_else(|| turner_of(&tracks))
			{
				motion = take_out_motion(rig, &mut tracks, joint, clip.duration);
				// What turned about a place beside it goes over the ground now.
				if carrying.is_empty() && !motion.is_empty() {
					carrying.push(joint);
				}
			}
			carrying
		};
		let before = thin::count(&tracks);
		thin::thin(rig, &mut tracks, additive, tolerance);
		let keys = [before, thin::count(&tracks)];
		let carriers = carrying
			.into_iter()
			.map(|joint| (joint, tracks[joint].translation.clone()))
			.collect();
		if tolerance.error > 0.0 {
			// A turn is seen in the feet, a meter away.
			motion = thin::thinned(&motion, tolerance.error * 0.5, Motion::between, |a, b| {
				(a.place - b.place).length() + (a.yaw - b.yaw).abs()
			});
		}

		let morphs = clip
			.morphs
			.iter()
			.filter_map(|track| {
				let target = if same {
					Some(track.target)
				} else {
					source
						.morphs
						.get(track.target)
						.and_then(|morph| targets.get(morph.name.as_str()).copied())
				};
				// A thousandth of a face is not seen.
				let weights = thin::thinned(
					&track.weights,
					if tolerance.error > 0.0 { 1e-3 } else { 0.0 },
					|a, b, t| (b - a).mul_add(t, a),
					|a, b| (a - b).abs(),
				);
				Some((target?, weights))
			})
			.collect();

		Ok(Self {
			animation: Animation::new(clip.duration, &tracks)?,
			duration: clip.duration,
			carriers,
			morphs,
			motion,
			keys,
			steps: OnceLock::new(),
		})
	}

	/// The pose `time` seconds into the clip.
	pub fn sample(&self, sampler: &mut Sampler, time: f32, out: &mut Pose) -> ZResult<()> {
		let ratio = if self.duration > 0.0 { time / self.duration } else { 0.0 };
		self.animation.sample(sampler, ratio, out)?;
		for (joint, way) in &self.carriers {
			if let Some(place) = sample(way, time, Vec3::lerp) {
				out.set_translation(*joint, place);
			}
		}
		Ok(())
	}

	/// The way and the turn over the ground from the start to the end.
	pub fn whole_motion(&self) -> Motion {
		self.motion.last().map_or_else(Motion::default, |(_, last)| *last)
	}

	/// When `feet` (the left ankle and the right one) come down in the clip, in
	/// seconds, the left one first. Nothing if they do not step.
	///
	/// A foot comes down where it is the furthest ahead of the other. Where
	/// ahead is says the way of the clip, or, if it has none, the foot that is
	/// on the ground: it goes back under the body.
	pub fn steps(&self, skeleton: &Skeleton, root: &Mat4, feet: [usize; 2]) -> Vec<f32> {
		let (known, steps) = self.steps.get_or_init(|| (feet, self.find_steps(skeleton, root, feet)));
		if *known == feet {
			steps.clone()
		} else {
			self.find_steps(skeleton, root, feet)
		}
	}

	fn find_steps(&self, skeleton: &Skeleton, root: &Mat4, feet: [usize; 2]) -> Vec<f32> {
		const COUNT: u16 = 128;
		/// A foot that gets less far ahead of the other does not step.
		const SHORTEST: f32 = 0.03;
		let mut sampler = Sampler::new(skeleton.joints());
		let (mut pose, mut joints) = (Pose::default(), Vec::new());
		let mut apart: Vec<Vec3> = Vec::with_capacity(COUNT.into());
		let mut higher: Vec<f32> = Vec::with_capacity(COUNT.into());
		let time = |at: u16| self.duration * f32::from(at) / f32::from(COUNT);
		for at in 0..COUNT {
			let sampled = self
				.sample(&mut sampler, time(at), &mut pose)
				.and_then(|()| skeleton.to_model(&pose, root, &mut joints));
			let (Ok(()), Some(left), Some(right)) = (sampled, joints.get(feet[0]), joints.get(feet[1])) else {
				return Vec::new();
			};
			let between = (left.w_axis - right.w_axis).truncate();
			apart.push(Vec3::new(between.x, 0.0, between.z));
			higher.push(between.y);
		}
		let way = self.whole_motion().place;
		let ahead = if way.length() > 0.05 {
			way
		} else {
			let count = apart.len();
			(0..count)
				.map(|at| {
					let moved = apart[(at + 1) % count] - apart[at];
					// The lower one goes back. The higher the other is, the
					// more it says.
					moved * higher[at]
				})
				.sum()
		};
		let Some(ahead) = ahead.try_normalize() else {
			return Vec::new();
		};
		let far = |at: &u16| apart.get(usize::from(*at)).map_or(0.0, |apart| apart.dot(ahead));
		let left = (0..COUNT).max_by(|a, b| far(a).total_cmp(&far(b)));
		let right = (0..COUNT).min_by(|a, b| far(a).total_cmp(&far(b)));
		match (left, right) {
			(Some(left), Some(right)) if far(&left) > SHORTEST && far(&right) < -SHORTEST => {
				vec![time(left), time(right)]
			}
			_ => Vec::new(),
		}
	}

	/// The step over the ground from `from` to `to`, `loops` times over the end
	/// of the clip in between (under 0: over its start, backwards).
	pub fn travel(&self, from: f32, to: f32, loops: i32) -> Motion {
		let at = |time| sample(&self.motion, time, Motion::between).unwrap_or_default();
		if loops == 0 {
			return at(from).to(at(to));
		}
		let (first, last) = if loops > 0 {
			(at(0.0), at(self.duration))
		} else {
			(at(self.duration), at(0.0))
		};
		let mut step = at(from).to(last);
		for _ in 1..loops.unsigned_abs().min(64) {
			step = step.then(first.to(last));
		}
		step.then(first.to(at(to)))
	}
}

fn names<'n>(names: impl Iterator<Item = &'n str>) -> HashMap<&'n str, usize> {
	names.enumerate().map(|(at, name)| (name, at)).collect()
}

fn at_rest(rest: Trs) -> Keys {
	Keys {
		translation: vec![(0.0, rest.translation)],
		rotation: vec![(0.0, rest.rotation)],
		scale: vec![(0.0, rest.scale)],
	}
}

/// Makes `keys` what is different from `from`, in the way ozz adds it: the turn
/// is applied before that of the joint.
fn take_off(keys: &mut Keys, from: &Trs) {
	let back = from.rotation.inverse();
	// What is flat at the start cannot be made larger by a factor.
	let safe = Vec3::select(from.scale.cmpeq(Vec3::ZERO), Vec3::ONE, from.scale);
	keys.translation
		.iter_mut()
		.for_each(|(_, value)| *value -= from.translation);
	keys.rotation
		.iter_mut()
		.for_each(|(_, value)| *value = (back * *value).normalize());
	keys.scale.iter_mut().for_each(|(_, value)| *value /= safe);
}

/// The joints that move from their place with nothing above them that does:
/// the root of a character, or its hips.
fn carriers_of(rig: &Rig, tracks: &[Keys]) -> Vec<usize> {
	let mut carried = vec![false; rig.joints.len()];
	let mut carriers = Vec::new();
	for (at, (joint, keys)) in rig.joints.iter().zip(tracks).enumerate() {
		let above = joint.parent.is_some_and(|parent| carried[parent]);
		let first = keys.translation.first().map(|(_, place)| *place);
		let moves = keys.translation.iter().any(|(_, place)| Some(*place) != first);
		if moves && !above {
			carriers.push(at);
		}
		carried[at] = above || moves;
	}
	carriers
}

/// The first joint that turns, of a clip in which none goes anywhere: a turn on
/// the spot.
fn turner_of(tracks: &[Keys]) -> Option<usize> {
	tracks.iter().position(|keys| {
		let first = keys.rotation.first().map(|(_, turn)| *turn);
		keys.rotation.iter().any(|(_, turn)| Some(*turn) != first)
	})
}

/// Whether the clip ends as it began, apart from where `joint` is and where it
/// faces: it is made to be played over and over.
fn is_cycle(tracks: &[Keys], joint: usize) -> bool {
	/// Clips are cut by hand: the ends do not fit exactly. In radians.
	const CLOSE: f32 = 0.05;
	let ends = |keys: &Keys| Some((keys.rotation.first()?.1, keys.rotation.last()?.1));
	tracks
		.iter()
		.enumerate()
		.filter(|(at, _)| *at != joint)
		.filter_map(|(_, keys)| ends(keys))
		.all(|(first, last)| first.angle_between(last) < CLOSE)
}

/// Where a body is `part` of the way through `whole` if it goes and turns
/// evenly: on a line, or on the arc of a circle.
fn evenly(whole: Motion, part: f32) -> Motion {
	let turned = whole.yaw * part;
	if whole.yaw.abs() < 1e-3 {
		return Motion {
			place: whole.place * part,
			yaw: turned,
		};
	}
	// What a velocity that turns along adds up to: a turn and a stretch of it.
	let arc = |angle: f32| {
		let (sin, cos) = angle.sin_cos();
		Mat2::from_cols_array(&[sin, 1.0 - cos, cos - 1.0, sin]) * (1.0 / whole.yaw)
	};
	let velocity = arc(whole.yaw).inverse() * Vec2::new(whole.place.z, whole.place.x);
	let place = arc(turned) * velocity;
	if !place.is_finite() {
		// Once around: it is back where it was.
		return Motion {
			place: whole.place * part,
			yaw: turned,
		};
	}
	Motion {
		place: Vec3::new(place.y, 0.0, place.x),
		yaw: turned,
	}
}

/// Takes the way of `joint` over the ground, and its turn about the vertical,
/// out of `tracks`. Up and down stays: a jump belongs to the clip.
///
/// Only the way itself is taken. A clip that is played over and over goes on
/// evenly, and how the hips swing to and fro on the way stays in it: the camera
/// on the entity does not swing along.
fn take_out_motion(rig: &Rig, tracks: &mut [Keys], joint: usize, duration: f32) -> Vec<Key<Motion>> {
	/// How far it has turned at the end; less than this is a swing.
	const TURNS: f32 = 0.17;
	let above = rig.joints[joint]
		.parent
		.and_then(|parent| rig.rest().get(parent).copied())
		.unwrap_or(rig.root);
	let back = above.inverse();
	let keys = &tracks[joint];
	if !back.is_finite() {
		return Vec::new();
	}

	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a clip of half an hour at the most
	let steps = (duration / STEP) as u16;
	let mut times: Vec<f32> = keys
		.translation
		.iter()
		.map(|(time, _)| *time)
		.chain(keys.rotation.iter().map(|(time, _)| *time))
		.chain((0..=steps).map(|step| (f32::from(step) * STEP).min(duration)))
		.chain([0.0, duration])
		.collect();
	times.sort_by(f32::total_cmp);
	times.dedup();

	let place_at = |time: f32| {
		let local = Trs {
			translation: sample(&keys.translation, time, Vec3::lerp).unwrap_or_default(),
			rotation: sample(&keys.rotation, time, |a, b, t| a.slerp(b, t)).unwrap_or_default(),
			scale: sample(&keys.scale, time, Vec3::lerp).unwrap_or(Vec3::ONE),
		};
		above * local.matrix()
	};
	let flat = |place: Vec3| Vec3::new(place.x, 0.0, place.z);
	let start = place_at(0.0);
	let (_, faced, stood) = start.to_scale_rotation_translation();

	let cycles = is_cycle(tracks, joint);

	let poses: Vec<(f32, Mat4)> = times.into_iter().map(|time| (time, place_at(time))).collect();
	let mut motion: Vec<Key<Motion>> = Vec::with_capacity(poses.len());
	for (time, now) in &poses {
		let (_, faces, stands) = now.to_scale_rotation_translation();
		let turned = faces * faced.inverse();
		let mut yaw = 2.0 * turned.y.atan2(turned.w);
		// A turn goes on past half a circle.
		if let Some((_, before)) = motion.last() {
			let circle = std::f32::consts::TAU;
			yaw = ((yaw - before.yaw) / circle).round().mul_add(-circle, yaw);
		}
		motion.push((
			*time,
			Motion {
				place: flat(stands),
				yaw,
			},
		));
	}
	let turns = motion.last().is_some_and(|(_, last)| last.yaw.abs() > TURNS);
	for (_, step) in &mut motion {
		step.yaw = if turns { step.yaw } else { 0.0 };
		step.place -= Quat::from_rotation_y(step.yaw) * flat(stood);
	}
	if let Some((_, whole)) = motion.last().copied()
		&& cycles
	{
		for (time, step) in &mut motion {
			*step = evenly(whole, *time / duration.max(1e-6));
		}
	}

	let mut translation = Vec::with_capacity(poses.len());
	let mut rotation = Vec::with_capacity(poses.len());
	for ((time, now), (_, step)) in poses.iter().zip(&motion) {
		let left = Mat4::from_rotation_translation(Quat::from_rotation_y(step.yaw), step.place).inverse() * *now;
		let (_, turn, place) = (back * left).to_scale_rotation_translation();
		translation.push((*time, place));
		rotation.push((*time, turn));
	}
	tracks[joint].translation = translation;
	tracks[joint].rotation = rotation;
	motion
}

#[cfg(test)]
pub mod tests {
	use zenith_error::ZenithError;
	use zenith_renderer::assets::import::mesh::{self, ModelImport};

	use super::*;
	use crate::{ozz::Layer, rigged};

	pub fn arm() -> ZResult<Rig> {
		mesh::rig(&rigged::arm(), &ModelImport::for_format("glb"))?.ok_or_else(|| ZenithError::Other("a rig".into()))
	}

	fn clip<'r>(rig: &'r Rig, name: &str) -> ZResult<&'r Clip> {
		rig.clips
			.iter()
			.find(|clip| clip.name == name)
			.ok_or_else(|| ZenithError::Other(format!("no {name}")))
	}

	/// The joints in the space of the model.
	fn joints(rig: &Rig, baked: &Baked, time: f32) -> ZResult<Vec<Mat4>> {
		let skeleton = Skeleton::new(&rig.joints)?;
		let mut sampler = Sampler::new(rig.joints.len());
		let (mut pose, mut out) = (Pose::default(), Vec::new());
		baked.sample(&mut sampler, time, &mut pose)?;
		skeleton.to_model(&pose, &rig.root, &mut out)?;
		Ok(out)
	}

	#[test]
	fn a_walk_goes_to_the_entity_and_the_rest_stays() -> ZResult<()> {
		let rig = arm()?;
		let walk = clip(&rig, "Walk")?;
		let plain = Baked::new(&rig, &rig, walk, Variant::Plain, None, &Tolerance::default())?;
		let place = |joints: &[Mat4]| joints[2].w_axis.truncate();
		assert!((place(&joints(&rig, &plain, 0.75)?) - Vec3::new(1.5, 1.0, 0.0)).length() < 1e-3);

		let still = Baked::new(&rig, &rig, walk, Variant::InPlace, None, &Tolerance::default())?;
		assert!((place(&joints(&rig, &still, 0.75)?) - Vec3::Y).length() < 1e-3);
		// The nod of the upper half is still there.
		let tip = joints(&rig, &still, 1.0)?[2].y_axis.truncate().normalize();
		assert!((tip.z - 60.0_f32.to_radians().sin()).abs() < 1e-3, "{tip}");

		let close = |step: Motion, x: f32| {
			assert!(
				(step.place - Vec3::X * x).length() < 1e-4 && step.yaw.abs() < 1e-5,
				"{step:?}, not {x}"
			);
		};
		close(still.travel(0.25, 0.75, 0), 1.0);
		close(still.travel(0.75, 0.25, 1), 1.0);
		close(still.travel(0.75, 0.25, 3), 5.0);
		close(still.travel(0.25, 0.75, -1), -1.0);
		Ok(())
	}

	#[test]
	fn a_walk_in_a_circle_turns_the_entity() -> ZResult<()> {
		let mut rig = arm()?;
		// A quarter of a circle to the left, forward is +z.
		let steps = 32_u16;
		let turns: Vec<f32> = (0..=steps)
			.map(|step| f32::from(step) / f32::from(steps) * std::f32::consts::FRAC_PI_2)
			.collect();
		let time = |step: usize| step as f32 / f32::from(steps);
		rig.clips[1].tracks[0].translation = turns
			.iter()
			.enumerate()
			.map(|(at, turn)| (time(at), Vec3::new(1.0 - turn.cos(), 0.0, turn.sin())))
			.collect();
		rig.clips[1].tracks[0].rotation = turns
			.iter()
			.enumerate()
			.map(|(at, turn)| (time(at), Quat::from_rotation_y(*turn)))
			.collect();
		let baked = Baked::new(
			&rig,
			&rig,
			clip(&rig, "Walk")?,
			Variant::InPlace,
			None,
			&Tolerance::default(),
		)?;
		let step = baked.travel(0.0, 1.0, 0);
		assert!((step.place - Vec3::new(1.0, 0.0, 1.0)).length() < 1e-3, "{step:?}");
		assert!((step.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{step:?}");
		// Four times around is where it started.
		let round = baked.travel(0.0, 0.0, 4);
		assert!(round.place.length() < 1e-2, "{round:?}");
		assert!((round.yaw - std::f32::consts::TAU).abs() < 1e-2, "{round:?}");
		Ok(())
	}

	#[test]
	fn a_clip_can_be_added_to_another_pose() -> ZResult<()> {
		let rig = arm()?;
		let skeleton = Skeleton::new(&rig.joints)?;
		let baked = Baked::new(
			&rig,
			&rig,
			clip(&rig, "Bend")?,
			Variant::Additive,
			None,
			&Tolerance::default(),
		)?;
		let mut sampler = Sampler::new(rig.joints.len());
		let (mut added, mut mixed, mut out) = (Pose::default(), Pose::default(), Vec::new());
		baked.sample(&mut sampler, 1.0, &mut added)?;
		let mut base = skeleton.rest();
		base.turn(2, Quat::from_rotation_z(-std::f32::consts::FRAC_PI_4));
		let layer = |pose| Layer {
			pose,
			weight: 1.0,
			joints: None,
		};
		skeleton.blend(&[layer(&base)], &[layer(&added)], &mut mixed)?;
		skeleton.to_model(&mixed, &rig.root, &mut out)?;
		let tip = out[2].y_axis.truncate().normalize();
		let expected = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4) * Vec3::Y;
		assert!((tip - expected).length() < 1e-3, "{tip}");
		// The joints it says nothing about are where they were.
		assert!((out[1].w_axis.truncate()).length() < 1e-5);
		Ok(())
	}

	#[test]
	fn a_clip_of_another_model_finds_its_joints_by_name() -> ZResult<()> {
		let source = arm()?;
		let mut rig = arm()?;
		// A joint more at the front moves all the numbers.
		rig.joints.iter_mut().for_each(|joint| {
			joint.parent = Some(joint.parent.map_or(0, |parent| parent + 1));
		});
		rig.joints.insert(
			0,
			zenith_renderer::assets::import::rig::Joint {
				name: "World".into(),
				parent: None,
				rest: Trs::IDENTITY,
			},
		);
		let baked = Baked::new(
			&rig,
			&source,
			clip(&source, "Bend")?,
			Variant::Plain,
			None,
			&Tolerance::default(),
		)?;
		let tip = joints(&rig, &baked, 1.0)?[3].y_axis.truncate().normalize();
		assert!((tip + Vec3::X).length() < 1e-3, "{tip}");
		Ok(())
	}

	#[test]
	fn a_long_walk_goes_in_small_steps() -> ZResult<()> {
		let mut rig = arm()?;
		rig.clips[1].tracks[0].translation = vec![(0.0, Vec3::X * 60.0), (1.0, Vec3::X * 61.0)];
		let baked = Baked::new(
			&rig,
			&rig,
			clip(&rig, "Walk")?,
			Variant::Plain,
			None,
			&Tolerance::default(),
		)?;
		let at = |time| Ok::<f32, ZenithError>(joints(&rig, &baked, time)?[0].w_axis.x);
		let step = at(0.505)? - at(0.5)?;
		assert!((step - 0.005).abs() < 1e-4, "{step}");
		Ok(())
	}
}
