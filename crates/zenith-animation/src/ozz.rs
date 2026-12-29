//! The border to `ozz-animation-rs`: no other file names a type of it, so it
//! can be replaced.
//!
//! The library only reads the files the C++ tools of ozz write. A [`Skeleton`]
//! and an [`Animation`] are made here by writing such a file in memory (the
//! layout is that of ozz 0.17: version 2 of a skeleton, 7 of an animation) and
//! giving it to the library.
//!
//! Its `glam` is not the one of the engine: what crosses the border is taken
//! apart into arrays.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use half::f16;
use ozz_animation_rs as ozz;
use ozz_glam::{
	Mat4 as OzzMat4, Quat as OzzQuat, Vec2 as OzzVec2, Vec3 as OzzVec3, Vec3A as OzzVec3A, Vec4 as OzzVec4,
};
use zenith_error::{ZResult, ZenithError};
use zenith_renderer::assets::import::rig::{Joint, Key, Trs};

use crate::curves::UserTrack;

/// The furthest two keys that follow each other can be told apart as straight
/// lines: the library goes from a rotation to the next on a chord, not on the
/// arc.
const MAX_TURN: f32 = 0.35;

fn failed(what: &str, error: impl std::fmt::Debug) -> ZenithError {
	ZenithError::InvalidAsset(format!("{what}: {error:?}"))
}

/// Writes a file of ozz.
struct Archive(Vec<u8>);

impl Archive {
	fn new(tag: &str, version: u32) -> Self {
		// What follows is little endian.
		let mut archive = Self(vec![1]);
		archive.0.extend_from_slice(tag.as_bytes());
		archive.0.push(0);
		archive.u32(version);
		archive
	}

	fn u16(&mut self, value: u16) {
		self.0.extend_from_slice(&value.to_le_bytes());
	}

	fn u32(&mut self, value: u32) {
		self.0.extend_from_slice(&value.to_le_bytes());
	}

	fn f32(&mut self, value: f32) {
		self.0.extend_from_slice(&value.to_le_bytes());
	}

	fn floats(&mut self, values: impl IntoIterator<Item = f32>) {
		for value in values {
			self.f32(value);
		}
	}

	fn count(&mut self, count: usize) -> ZResult<()> {
		self.u32(u32::try_from(count).map_err(|_| ZenithError::InvalidAsset("an animation that is too long".into()))?);
		Ok(())
	}
}

/// The joints, as the library wants them.
pub struct Skeleton {
	inner: ozz::Skeleton,
	joints: usize,
}

impl Skeleton {
	/// `joints` are depth first, as in a rig.
	pub fn new(joints: &[Joint]) -> ZResult<Self> {
		let mut archive = Archive::new("ozz-skeleton", 2);
		archive.count(joints.len())?;
		if !joints.is_empty() {
			archive.count(joints.iter().map(|joint| joint.name.len() + 1).sum())?;
			for joint in joints {
				archive.0.extend_from_slice(joint.name.as_bytes());
				archive.0.push(0);
			}
			for joint in joints {
				let parent = joint.parent.map_or(Ok(-1), i16::try_from);
				let parent = parent.map_err(|_| ZenithError::InvalidAsset("a skeleton with too many joints".into()))?;
				archive.0.extend_from_slice(&parent.to_le_bytes());
			}
			for four in joints.chunks(4) {
				let rest: [Trs; 4] = std::array::from_fn(|at| four.get(at).map_or(Trs::IDENTITY, |joint| joint.rest));
				for axis in 0..3 {
					archive.floats(rest.iter().map(|rest| rest.translation[axis]));
				}
				for axis in 0..4 {
					archive.floats(rest.iter().map(|rest| rest.rotation.to_array()[axis]));
				}
				for axis in 0..3 {
					archive.floats(rest.iter().map(|rest| rest.scale[axis]));
				}
			}
		}
		let inner = ozz::Archive::from_vec(archive.0)
			.and_then(|mut archive| ozz::Skeleton::from_archive(&mut archive))
			.map_err(|error| failed("the skeleton", error))?;
		Ok(Self {
			inner,
			joints: joints.len(),
		})
	}

	/// How many joints it has.
	pub const fn joints(&self) -> usize {
		self.joints
	}

	/// The pose of the joints at rest.
	pub fn rest(&self) -> Pose {
		Pose(self.inner.joint_rest_poses().to_vec())
	}

	/// The joints of `pose` in the space of the model, times `root`.
	pub fn to_model(&self, pose: &Pose, root: &Mat4, out: &mut Vec<Mat4>) -> ZResult<()> {
		out.resize(self.joints, Mat4::IDENTITY);
		self.run_to_model(pose, root, out, None)
	}

	/// The same for `joint` and what hangs on it alone: the others in `out` are
	/// right already.
	pub fn to_model_from(&self, pose: &Pose, joint: usize, root: &Mat4, out: &mut [Mat4]) -> ZResult<()> {
		self.run_to_model(pose, root, out, Some(joint))
	}

	fn run_to_model(&self, pose: &Pose, root: &Mat4, out: &mut [Mat4], from: Option<usize>) -> ZResult<()> {
		let mut job = ozz::LocalToModelJobRef::default();
		job.set_skeleton(&self.inner);
		job.set_input(&pose.0);
		job.set_root(&ozz_matrix(root));
		if let Some(from) = from.and_then(|from| i32::try_from(from).ok()) {
			job.set_from(from);
		}
		job.set_output(as_ozz(out));
		job.run().map_err(|error| failed("the joints of a pose", error))
	}

	/// `layers`, and `added` on top of their mix. The weights of the layers of
	/// a joint have a sum of 1 at the most; the rest pose is what is missing.
	pub fn blend(&self, layers: &[Layer<'_>], added: &[Layer<'_>], out: &mut Pose) -> ZResult<()> {
		out.0.resize(self.inner.num_soa_joints(), ozz::SoaTransform::IDENTITY);
		let mut job = ozz::BlendingJobRef::default();
		job.set_skeleton(&self.inner);
		// The rest pose fills the weights up to this.
		job.set_threshold(1.0);
		job.layers_mut().extend(layers.iter().map(Layer::inner));
		job.additive_layers_mut().extend(added.iter().map(Layer::inner));
		job.set_output(&mut out.0);
		job.run().map_err(|error| failed("the mix of the clips", error))
	}
}

/// Where the joints are, each relative to its parent.
#[derive(Clone, Default)]
pub struct Pose(Vec<ozz::SoaTransform>);

impl Pose {
	/// How `joint` stands, relative to its parent.
	pub fn local(&self, joint: usize) -> Trs {
		self.0.get(joint / 4).map_or(Trs::IDENTITY, |four| Trs {
			translation: Vec3::from_array(four.translation.vec3(joint % 4).to_array()),
			rotation: Quat::from_array(four.rotation.quat(joint % 4).to_array()),
			scale: Vec3::from_array(four.scale.vec3(joint % 4).to_array()),
		})
	}

	pub fn set_local(&mut self, joint: usize, trs: &Trs) {
		if let Some(four) = self.0.get_mut(joint / 4) {
			let at = joint % 4;
			four.translation
				.set_vec3(at, OzzVec3::from_array(trs.translation.to_array()));
			four.rotation.set_quat(at, OzzQuat::from_array(trs.rotation.to_array()));
			four.scale.set_vec3(at, OzzVec3::from_array(trs.scale.to_array()));
		}
	}

	pub fn set_translation(&mut self, joint: usize, translation: Vec3) {
		if let Some(four) = self.0.get_mut(joint / 4) {
			four.translation
				.set_vec3(joint % 4, OzzVec3::from_array(translation.to_array()));
		}
	}

	/// Turns `joint` by `turn`, in the space of the joint.
	pub fn turn(&mut self, joint: usize, turn: Quat) {
		if let Some(four) = self.0.get_mut(joint / 4) {
			let now = four.rotation.quat(joint % 4);
			let turned = now * OzzQuat::from_array(turn.to_array());
			four.rotation.set_quat(joint % 4, turned.normalize());
		}
	}
}

/// A pose in a mix.
pub struct Layer<'p> {
	pub pose: &'p Pose,
	pub weight: f32,
	/// How much of `weight` each joint gets; `None`: all of it.
	pub joints: Option<Vec<f32>>,
}

impl<'p> Layer<'p> {
	fn inner(&self) -> ozz::BlendingLayer<&'p [ozz::SoaTransform], Vec<OzzVec4>> {
		let pose = self.pose.0.as_slice();
		let Some(joints) = &self.joints else {
			return ozz::BlendingLayer::with_weight(pose, self.weight);
		};
		let weights = joints
			.chunks(4)
			.map(|four| OzzVec4::from_array(std::array::from_fn(|at| four.get(at).copied().unwrap_or(0.0))));
		ozz::BlendingLayer::with_joint_weights(pose, self.weight, weights.collect())
	}
}

/// How a joint moves in an [`Animation`]. There is at least one key of each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
	pub translation: Vec<Key<Vec3>>,
	pub rotation: Vec<Key<Quat>>,
	pub scale: Vec<Key<Vec3>>,
}

/// What a clip is played from.
pub struct Animation(ozz::Animation);

/// The state of what plays an [`Animation`]. It is fast when the time goes on
/// in small steps.
pub struct Sampler(ozz::SamplingContext);

impl Sampler {
	pub fn new(joints: usize) -> Self {
		Self(ozz::SamplingContext::new(joints))
	}
}

impl Animation {
	/// `tracks` has the keys of every joint, their times in seconds.
	pub fn new(duration: f32, tracks: &[Keys]) -> ZResult<Self> {
		// A pose has no duration, and nothing divides by zero.
		let duration = duration.max(1.0e-3);
		let ratio = |time: f32| (time / duration).clamp(0.0, 1.0);
		let mut translations: Vec<Vec<Key<Vec3>>> = Vec::new();
		let mut rotations: Vec<Vec<Key<Quat>>> = Vec::new();
		let mut scales: Vec<Vec<Key<Vec3>>> = Vec::new();
		for track in tracks {
			translations.push(whole(&track.translation, Vec3::ZERO, ratio));
			rotations.push(on_the_arc(whole(&track.rotation, Quat::IDENTITY, ratio)));
			scales.push(whole(&track.scale, Vec3::ONE, ratio));
		}
		// The library works on four joints at a time.
		let count = tracks.len().next_multiple_of(4);
		translations.resize(count, whole(&[], Vec3::ZERO, ratio));
		rotations.resize(count, whole(&[], Quat::IDENTITY, ratio));
		scales.resize(count, whole(&[], Vec3::ONE, ratio));

		let translations = sorted(translations, |a, b| a.lerp(b, 0.5));
		let rotations = sorted(rotations, |a, b| a.slerp(b, 0.5));
		let scales = sorted(scales, |a, b| a.lerp(b, 0.5));

		let mut times: Vec<f32> = translations
			.iter()
			.map(|key| key.time)
			.chain(rotations.iter().map(|key| key.time))
			.chain(scales.iter().map(|key| key.time))
			.collect();
		times.sort_by(f32::total_cmp);
		times.dedup();
		if times.len() > usize::from(u16::MAX) {
			return Err(ZenithError::InvalidAsset(
				"an animation with more than 65535 times of keys".into(),
			));
		}

		let mut archive = Archive::new("ozz-animation", 7);
		archive.f32(duration);
		archive.count(tracks.len())?;
		archive.u32(0); // no name
		archive.count(times.len())?;
		archive.count(translations.len())?;
		archive.count(rotations.len())?;
		archive.count(scales.len())?;
		// Nothing to jump to in the middle: seeking goes through the keys.
		for _ in 0..6 {
			archive.u32(0);
		}
		archive.floats(times.iter().copied());
		write_keys(&mut archive, &times, &translations, half_floats);
		write_keys(&mut archive, &times, &rotations, packed);
		write_keys(&mut archive, &times, &scales, half_floats);
		ozz::Archive::from_vec(archive.0)
			.and_then(|mut archive| ozz::Animation::from_archive(&mut archive))
			.map(Self)
			.map_err(|error| failed("the animation", error))
	}

	/// The pose at `ratio` of the duration, 0 to 1.
	pub fn sample(&self, sampler: &mut Sampler, ratio: f32, out: &mut Pose) -> ZResult<()> {
		out.0.resize(self.0.num_soa_tracks(), ozz::SoaTransform::IDENTITY);
		let mut job = ozz::sampling_job::SamplingJobRef::default();
		job.set_animation(&self.0);
		job.set_context(&mut sampler.0);
		job.set_ratio(ratio);
		job.set_output(&mut out.0);
		job.run().map_err(|error| failed("a clip", error))
	}
}

/// Values along a clip: a user track of ozz.
pub enum Curve {
	One(Arc<ozz::Track<f32>>),
	Two(Arc<ozz::Track<OzzVec2>>),
	Three(Arc<ozz::Track<OzzVec3>>),
	Four(Arc<ozz::Track<OzzVec4>>),
	Turn(Arc<ozz::Track<OzzQuat>>),
}

fn read_track<V: ozz::track::TrackValue>(track: &UserTrack, duration: f32) -> ZResult<Arc<ozz::Track<V>>> {
	let mut keys: Vec<(f32, &[f32])> = Vec::with_capacity(track.keys.len());
	for (time, value) in &track.keys {
		let ratio = (time / duration.max(1e-3)).clamp(0.0, 1.0);
		// What is past the end of the clip is not there.
		if keys.last().is_none_or(|(before, _)| *before < ratio) {
			keys.push((ratio, value.numbers()));
		}
	}
	let mut archive = Archive::new(V::tag(), 1);
	archive.count(keys.len())?;
	archive.u32(0); // no name
	archive.floats(keys.iter().map(|(ratio, _)| *ratio));
	archive.floats(keys.iter().flat_map(|(_, value)| value.iter().copied()));
	let steps = if track.step { u8::MAX } else { 0 };
	archive.0.extend(std::iter::repeat_n(steps, keys.len().div_ceil(8)));
	ozz::Archive::from_vec(archive.0)
		.and_then(|mut archive| ozz::Track::from_archive(&mut archive))
		.map(Arc::new)
		.map_err(|error| failed("a track", error))
}

fn sample_track<V: ozz::track::TrackValue>(track: &Arc<ozz::Track<V>>, ratio: f32) -> V {
	let mut job = ozz::TrackSamplingJob::<V, Arc<ozz::Track<V>>>::default();
	job.set_track(Arc::clone(track));
	job.set_ratio(ratio);
	// It fails only without a track.
	let _ = job.run();
	job.result()
}

impl Curve {
	pub fn new(track: &UserTrack, duration: f32) -> ZResult<Self> {
		if let Some(problem) = track.problem() {
			return Err(ZenithError::InvalidAsset(problem));
		}
		Ok(match (track.keys[0].1.numbers().len(), track.rotation) {
			(1, _) => Self::One(read_track(track, duration)?),
			(2, _) => Self::Two(read_track(track, duration)?),
			(3, _) => Self::Three(read_track(track, duration)?),
			(_, true) => Self::Turn(read_track(track, duration)?),
			(_, false) => Self::Four(read_track(track, duration)?),
		})
	}

	/// The value at `ratio` of the clip; numbers it does not have are 0.
	pub fn sample(&self, ratio: f32) -> Vec4 {
		match self {
			Self::One(track) => Vec4::new(sample_track(track, ratio), 0.0, 0.0, 0.0),
			Self::Two(track) => Vec4::from((Vec2::from_array(sample_track(track, ratio).to_array()), 0.0, 0.0)),
			Self::Three(track) => Vec3::from_array(sample_track(track, ratio).to_array()).extend(0.0),
			Self::Four(track) => Vec4::from_array(sample_track(track, ratio).to_array()),
			Self::Turn(track) => Vec4::from_array(sample_track(track, ratio).to_array()),
		}
	}

	/// The times it gets over `threshold` (`true`) or back under it on the way
	/// from `from` to `to`, in lengths of the clip: past 1 is over its end.
	pub fn edges(&self, from: f32, to: f32, threshold: f32) -> Vec<bool> {
		let Self::One(track) = self else {
			return Vec::new();
		};
		let mut job = ozz::TrackTriggeringJob::<Arc<ozz::Track<f32>>>::default();
		job.set_track(Arc::clone(track));
		job.set_from(from);
		job.set_to(to);
		job.set_threshold(threshold);
		job.run()
			.map_or_else(|_| Vec::new(), |edges| edges.map(|edge| edge.rising).collect())
	}
}

/// `keys` from 0 to 1. One that never changes keeps two of them.
fn whole<T: Copy + PartialEq>(keys: &[Key<T>], rest: T, ratio: impl Fn(f32) -> f32) -> Vec<Key<T>> {
	let first = keys.first().map_or(rest, |(_, value)| *value);
	let last = keys.last().map_or(rest, |(_, value)| *value);
	if keys.iter().all(|(_, value)| *value == first) {
		return vec![(0.0, first), (1.0, first)];
	}
	let mut out: Vec<Key<T>> = Vec::with_capacity(keys.len() + 2);
	for (time, value) in keys {
		let time = ratio(*time);
		if out.is_empty() && time > 0.0 {
			out.push((0.0, first));
		}
		if out.last().is_none_or(|(before, _)| *before < time) {
			out.push((time, *value));
		}
	}
	if out.last().is_none_or(|(time, _)| *time < 1.0) {
		out.push((1.0, last));
	}
	out
}

/// `keys` with more of them where two are far apart.
fn on_the_arc(keys: Vec<Key<Quat>>) -> Vec<Key<Quat>> {
	let mut out: Vec<Key<Quat>> = Vec::with_capacity(keys.len());
	for (time, value) in keys {
		if let Some((from, before)) = out.last().copied() {
			#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to pi over MAX_TURN
			let steps = (before.angle_between(value) / MAX_TURN).ceil() as u16;
			for step in 1..steps {
				let part = f32::from(step) / f32::from(steps);
				let at = (time - from).mul_add(part, from);
				if out.last().is_some_and(|(last, _)| *last < at) && at < time {
					out.push((at, before.slerp(value, part)));
				}
			}
		}
		out.push((time, value));
	}
	// The library goes to the next key the straight way: they are on one side.
	let mut before: Option<Quat> = None;
	for (_, value) in &mut out {
		let side = before.map_or(value.w, |before| before.dot(*value));
		if side < 0.0 {
			*value = -*value;
		}
		before = Some(*value);
	}
	out
}

/// A key in the order of the file.
struct Sorted<T> {
	track: usize,
	time: f32,
	/// The time of the key before it on its track; -1 for the first.
	before: f32,
	value: T,
	/// How far before it that key is in the file.
	distance: u16,
}

/// The keys of all `tracks` in the order they are needed when the time goes
/// on. `middle` is the value between two others: a key too far from the one
/// before it gets one in between.
fn sorted<T: Copy>(mut tracks: Vec<Vec<Key<T>>>, middle: impl Fn(T, T) -> T) -> Vec<Sorted<T>> {
	loop {
		let mut keys: Vec<Sorted<T>> = Vec::with_capacity(tracks.iter().map(Vec::len).sum());
		for (track, of_track) in tracks.iter().enumerate() {
			let mut before = -1.0;
			for (time, value) in of_track {
				keys.push(Sorted {
					track,
					time: *time,
					before,
					value: *value,
					distance: 0,
				});
				before = *time;
			}
		}
		keys.sort_by(|a, b| a.before.total_cmp(&b.before).then(a.track.cmp(&b.track)));
		let mut last: Vec<Option<usize>> = vec![None; tracks.len()];
		let mut too_far: Vec<(usize, f32)> = Vec::new();
		for (at, key) in keys.iter_mut().enumerate() {
			if let Some(before) = last[key.track].replace(at) {
				key.distance = u16::try_from(at - before).unwrap_or_else(|_| {
					too_far.push((key.track, key.before));
					u16::MAX
				});
			}
		}
		if too_far.is_empty() {
			return keys;
		}
		// The key before is as far back as its own one before it: one between
		// those two halves the way.
		for (track, time) in too_far {
			let of_track = &mut tracks[track];
			if let Some(at) = of_track.iter().position(|(at, _)| *at >= time)
				&& let Some(from) = at.checked_sub(1)
			{
				let ((start, a), (end, b)) = (of_track[from], of_track[at]);
				of_track.insert(at, (f32::midpoint(start, end), middle(a, b)));
			}
		}
	}
}

fn write_keys<T: Copy>(archive: &mut Archive, times: &[f32], keys: &[Sorted<T>], pack: impl Fn(T) -> [u16; 3]) {
	for key in keys {
		let at = times.partition_point(|time| *time < key.time);
		#[allow(clippy::cast_possible_truncation)] // there are 65535 at the most
		if u8::try_from(times.len()).is_ok() {
			archive.0.push(at as u8);
		} else {
			archive.u16(at as u16);
		}
	}
	for key in keys {
		archive.u16(key.distance);
	}
	archive.f32(1.0);
	for key in keys {
		for part in pack(key.value) {
			archive.u16(part);
		}
	}
}

fn half_floats(value: Vec3) -> [u16; 3] {
	value.to_array().map(|part| f16::from_f32(part).to_bits())
}

/// The three smaller parts of a rotation in 15 bits each, the number of the
/// largest in 2 and its sign in 1.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to 32767, then parts of 48 bits
fn packed(value: Quat) -> [u16; 3] {
	const SCALE: f32 = 32767.0 / std::f32::consts::SQRT_2;
	let parts = value.normalize().to_array();
	let mut largest = 0;
	for at in 1..4 {
		if parts[at].abs() > parts[largest].abs() {
			largest = at;
		}
	}
	let mut bits = largest as u64 | (u64::from(parts[largest] < 0.0) << 2);
	for (place, (_, part)) in parts.iter().enumerate().filter(|(at, _)| *at != largest).enumerate() {
		let step = (part + std::f32::consts::FRAC_1_SQRT_2).mul_add(SCALE, 0.5) as u64;
		bits |= step.min(32767) << (3 + place * 15);
	}
	[bits as u16, (bits >> 16) as u16, (bits >> 32) as u16]
}

/// Three joints that reach for something: a shoulder, an elbow and a hand. The
/// matrices, the target and the pole are in the space of the model.
pub struct Reach {
	pub start: Mat4,
	pub middle: Mat4,
	pub end: Mat4,
	pub target: Vec3,
	/// Where the middle joint points.
	pub pole: Vec3,
	/// From which part of its length on the chain is slowed down.
	pub soften: f32,
	pub weight: f32,
}

/// The same matrices for the library: two versions of one crate, both have
/// sixteen numbers in a row.
const fn as_ozz(matrices: &mut [Mat4]) -> &mut [OzzMat4] {
	const {
		assert!(
			size_of::<Mat4>() == size_of::<OzzMat4>(),
			"they are one after the other"
		);
		assert!(align_of::<Mat4>() >= align_of::<OzzMat4>(), "they can start anywhere");
		assert!(
			size_of::<Mat4>() == 16 * size_of::<f32>(),
			"nothing is between the numbers"
		);
	}
	// SAFETY: both are four columns of four `f32` without anything between them
	// (their size says so), every pattern of bits is one of either, and the
	// slice is borrowed for as long as the other one was.
	unsafe { std::slice::from_raw_parts_mut(matrices.as_mut_ptr().cast(), matrices.len()) }
}

const fn ozz_matrix(matrix: &Mat4) -> OzzMat4 {
	OzzMat4::from_cols_array(&matrix.to_cols_array())
}

const fn ozz_vector(vector: Vec3) -> OzzVec3A {
	OzzVec3A::from_array(vector.to_array())
}

/// The turns of the start and of the middle joint. `None`: there is no answer.
pub fn reach(reach: &Reach) -> Option<(Quat, Quat)> {
	let places = [reach.start, reach.middle, reach.end].map(|joint| joint.w_axis.truncate());
	let (upper, lower) = (places[1] - places[0], places[2] - places[1]);
	// The hinge is square to both bones, on the side they are bent to already;
	// a straight limb bends to the pole, or anywhere if that is along it.
	let square = |to: Vec3, length: f32| to.length_squared() > upper.length_squared() * length * 1.0e-6;
	let (bent, to_pole) = (lower.cross(upper), upper.cross(reach.pole));
	let hinge = if square(bent, lower.length_squared()) {
		bent
	} else if square(to_pole, reach.pole.length_squared()) {
		to_pole
	} else {
		upper.try_normalize()?.any_orthogonal_vector()
	};
	let hinge = reach.middle.inverse().transform_vector3(hinge).try_normalize()?;
	let mut job = ozz::IKTwoBoneJob::default();
	job.set_start_joint(ozz_matrix(&reach.start));
	job.set_mid_joint(ozz_matrix(&reach.middle));
	job.set_end_joint(ozz_matrix(&reach.end));
	job.set_target(ozz_vector(reach.target));
	job.set_pole_vector(ozz_vector(reach.pole));
	job.set_mid_axis(ozz_vector(hinge));
	job.set_soften(reach.soften.clamp(0.0, 1.0));
	job.set_weight(reach.weight);
	job.run().ok()?;
	let start = Quat::from_array(job.start_joint_correction().to_array());
	let middle = Quat::from_array(job.mid_joint_correction().to_array());
	(start.is_finite() && middle.is_finite()).then_some((start, middle))
}

/// A joint that looks at something. `forward` and `up` are in the space of the
/// joint, the rest in that of the model.
pub struct Look {
	pub joint: Mat4,
	pub target: Vec3,
	pub forward: Vec3,
	pub up: Vec3,
	pub weight: f32,
}

/// The turn of the joint. `None`: there is no answer.
pub fn look(look: &Look) -> Option<Quat> {
	let mut job = ozz::IKAimJob::default();
	job.set_joint(ozz_matrix(&look.joint));
	job.set_target(ozz_vector(look.target));
	job.set_forward(ozz_vector(look.forward.try_normalize()?));
	job.set_up(ozz_vector(look.up.try_normalize()?));
	job.set_pole_vector(ozz_vector(Vec3::Y));
	job.set_weight(look.weight);
	job.run().ok()?;
	let turn = Quat::from_array(job.joint_correction().to_array());
	turn.is_finite().then_some(turn)
}

#[cfg(test)]
mod tests {
	use zenith_renderer::assets::import::rig::sample;

	use super::*;

	/// Numbers that look random and are the same every time.
	struct Dice(u32);

	impl Dice {
		/// -1 to 1.
		fn roll(&mut self) -> f32 {
			self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
			(self.0 >> 16) as f32 / 32768.0 - 1.0
		}

		fn vector(&mut self) -> Vec3 {
			Vec3::new(self.roll(), self.roll(), self.roll())
		}

		fn turn(&mut self) -> Quat {
			Quat::from_scaled_axis(self.vector() * 1.5)
		}
	}

	fn joint(name: &str, parent: Option<usize>, translation: Vec3) -> Joint {
		Joint {
			name: name.into(),
			parent,
			rest: Trs {
				translation,
				..Trs::IDENTITY
			},
		}
	}

	/// A chain of `count` joints, each 1 m above the one before it.
	fn chain(count: usize) -> Vec<Joint> {
		(0..count)
			.map(|at| {
				let up = if at == 0 { Vec3::ZERO } else { Vec3::Y };
				joint(&format!("j{at}"), at.checked_sub(1), up)
			})
			.collect()
	}

	fn local(pose: &Pose, joint: usize) -> Trs {
		pose.local(joint)
	}

	/// `joints` tracks of `keys` keys at uneven times.
	fn tracks(joints: usize, keys: u16, dice: &mut Dice) -> Vec<Keys> {
		(0..joints)
			.map(|_| {
				let mut time = 0.0;
				let mut track = Keys::default();
				for _ in 0..keys {
					track.translation.push((time, dice.vector()));
					track.rotation.push((time, dice.turn()));
					track.scale.push((time, dice.vector() * 0.5 + Vec3::ONE));
					time += dice.roll().mul_add(0.04, 0.05);
				}
				track
			})
			.collect()
	}

	#[test]
	fn a_clip_gives_the_same_poses_as_reading_its_keys() -> ZResult<()> {
		let mut dice = Dice(7);
		// More times of keys than a byte counts, and joints that do not fill
		// a four.
		for (joints, keys) in [(1, 2), (6, 9), (21, 60)] {
			let tracks = tracks(joints, keys, &mut dice);
			let duration = tracks
				.iter()
				.filter_map(|track| track.translation.last())
				.map(|(time, _)| *time)
				.fold(0.0, f32::max);
			let animation = Animation::new(duration, &tracks)?;
			let mut sampler = Sampler::new(joints);
			let mut pose = Pose::default();
			// Forward, back, and jumps.
			for ratio in [0.0, 0.01, 0.02, 0.3, 0.31, 0.9, 0.85, 0.4, 1.0, 0.0, 0.5] {
				animation.sample(&mut sampler, ratio, &mut pose)?;
				let time = ratio * duration;
				for (at, track) in tracks.iter().enumerate() {
					let got = local(&pose, at);
					let place = sample(&track.translation, time, Vec3::lerp).unwrap_or(Vec3::NAN);
					let turn = sample(&track.rotation, time, |a, b, t| a.slerp(b, t)).unwrap_or(Quat::NAN);
					let size = sample(&track.scale, time, Vec3::lerp).unwrap_or(Vec3::NAN);
					assert!(
						(got.translation - place).length() < 2e-3,
						"{at} at {ratio}: {got:?} {place}"
					);
					assert!(
						got.rotation.angle_between(turn) < 5e-3,
						"{at} at {ratio}: {got:?} {turn}"
					);
					assert!((got.scale - size).length() < 2e-3, "{at} at {ratio}: {got:?} {size}");
				}
			}
		}
		Ok(())
	}

	#[test]
	fn a_key_far_from_the_one_before_it_gets_one_between() {
		// One track with a long pause, among many keys of the others.
		let mut all: Vec<Vec<Key<f32>>> = vec![(0..=70_000_u32).map(|at| (at as f32 / 70_000.0, 1.0)).collect()];
		all.push(vec![(0.0, 0.0), (0.99, 99.0), (1.0, 100.0)]);
		let keys = sorted(all, f32::midpoint);
		let mut last = [0; 2];
		for (at, key) in keys.iter().enumerate() {
			if at >= 2 {
				assert_eq!(at - last[key.track], usize::from(key.distance), "key {at}");
			}
			last[key.track] = at;
		}
		let paused: Vec<(f32, f32)> = keys
			.iter()
			.filter(|key| key.track == 1)
			.map(|key| (key.time, key.value))
			.collect();
		assert_eq!(paused.len(), 4, "{paused:?}");
		assert!((paused[1].0 - 0.495).abs() < 1e-6 && (paused[1].1 - 49.5).abs() < 1e-4);
	}

	#[test]
	fn the_joints_are_put_together_from_the_root_down() -> ZResult<()> {
		let skeleton = Skeleton::new(&chain(6))?;
		let mut pose = skeleton.rest();
		pose.turn(2, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
		let mut model = Vec::new();
		skeleton.to_model(&pose, &Mat4::from_scale(Vec3::splat(2.0)), &mut model)?;
		let places: Vec<Vec3> = model.iter().map(|joint| joint.w_axis.truncate()).collect();
		// Two up, then to -x.
		assert!((places[2] - Vec3::new(0.0, 4.0, 0.0)).length() < 1e-5, "{places:?}");
		assert!((places[5] - Vec3::new(-6.0, 4.0, 0.0)).length() < 1e-5, "{places:?}");
		Ok(())
	}

	#[test]
	fn the_mix_is_filled_up_with_the_rest_pose() -> ZResult<()> {
		let skeleton = Skeleton::new(&chain(5))?;
		let mut there = skeleton.rest();
		(0..5).for_each(|joint| there.set_translation(joint, Vec3::X * 4.0));
		let mut out = Pose::default();
		let half = Layer {
			pose: &there,
			weight: 0.5,
			joints: None,
		};
		skeleton.blend(&[half], &[], &mut out)?;
		assert!((local(&out, 4).translation - Vec3::new(2.0, 0.5, 0.0)).length() < 1e-5);
		// Only the last joint.
		let masked = Layer {
			pose: &there,
			weight: 1.0,
			joints: Some(vec![0.0, 0.0, 0.0, 0.0, 1.0]),
		};
		skeleton.blend(&[masked], &[], &mut out)?;
		assert!((local(&out, 3).translation - Vec3::Y).length() < 1e-5);
		assert!((local(&out, 4).translation - Vec3::X * 4.0).length() < 1e-5);
		// On top of the rest pose.
		skeleton.blend(
			&[],
			&[Layer {
				pose: &there,
				weight: 0.5,
				joints: None,
			}],
			&mut out,
		)?;
		assert!((local(&out, 4).translation - Vec3::new(2.0, 1.0, 0.0)).length() < 1e-5);
		Ok(())
	}

	#[test]
	fn a_limb_reaches_its_target_and_bends_to_the_pole() -> ZResult<()> {
		let skeleton = Skeleton::new(&chain(3))?;
		for bend in [0.0, 0.4, -0.4] {
			let mut pose = skeleton.rest();
			pose.turn(1, Quat::from_rotation_x(bend));
			let mut model = Vec::new();
			skeleton.to_model(&pose, &Mat4::IDENTITY, &mut model)?;
			for (target, pole) in [
				(Vec3::new(0.0, 1.2, 0.0), Vec3::Z),
				(Vec3::new(0.0, 1.2, 0.0), Vec3::X),
				(Vec3::new(1.0, 0.5, 0.7), Vec3::Y),
			] {
				let turns = reach(&Reach {
					start: model[0],
					middle: model[1],
					end: model[2],
					target,
					pole,
					soften: 1.0,
					weight: 1.0,
				});
				let (start, middle) = turns.ok_or_else(|| ZenithError::Other("no answer".into()))?;
				let mut reached = pose.clone();
				reached.turn(0, start);
				reached.turn(1, middle);
				let mut after = Vec::new();
				skeleton.to_model(&reached, &Mat4::IDENTITY, &mut after)?;
				let (elbow, hand) = (after[1].w_axis.truncate(), after[2].w_axis.truncate());
				assert!((hand - target).length() < 2e-3, "bent {bend}: {hand} is not {target}");
				// The elbow is on the side of the pole.
				let side = (elbow - target * 0.5).dot(pole - target * (pole.dot(target) / target.length_squared()));
				assert!(side > 0.1, "bent {bend} to {pole}: the elbow is at {elbow}");
			}
		}
		Ok(())
	}

	#[test]
	fn a_joint_looks_at_its_target() -> ZResult<()> {
		let skeleton = Skeleton::new(&chain(3))?;
		let mut pose = skeleton.rest();
		let mut model = Vec::new();
		skeleton.to_model(&pose, &Mat4::IDENTITY, &mut model)?;
		let target = Vec3::new(3.0, 4.0, -1.0);
		let turn = look(&Look {
			joint: model[2],
			target,
			forward: Vec3::Z,
			up: Vec3::Y,
			weight: 1.0,
		});
		pose.turn(2, turn.ok_or_else(|| ZenithError::Other("no answer".into()))?);
		skeleton.to_model(&pose, &Mat4::IDENTITY, &mut model)?;
		let sight = (target - model[2].w_axis.truncate()).normalize();
		assert!((model[2].z_axis.truncate() - sight).length() < 2e-3, "{}", model[2]);
		Ok(())
	}
}
