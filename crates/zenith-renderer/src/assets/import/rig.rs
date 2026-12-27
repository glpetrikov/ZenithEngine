//! What makes a model move: its joints, what binds the vertices to them, its
//! morph targets and its clips.
//!
//! Plain data that knows no animation library: `zenith-animation` turns it
//! into what it plays, and the GPU cache takes the part that belongs to the
//! vertices ([`SkinVertex`], [`Morph`]).
//!
//! **The space.** The vertices of a skinned mesh are kept as the model stands
//! at rest, like those of any other mesh, so a model without a pose is drawn
//! right and its box is right. The [`Bone::inverse_bind`] of a bone fits that:
//! with every joint at rest a bone is the identity.

use glam::{Mat4, Quat, Vec3};

/// The most joints a skeleton can have (the limit of the animation library).
pub const MAX_JOINTS: usize = 1024;

/// How many joints move a vertex.
pub const INFLUENCES: usize = 4;

/// A place, a turn and a size, relative to a parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
	pub translation: Vec3,
	pub rotation: Quat,
	pub scale: Vec3,
}

impl Trs {
	pub const IDENTITY: Self = Self {
		translation: Vec3::ZERO,
		rotation: Quat::IDENTITY,
		scale: Vec3::ONE,
	};

	pub fn matrix(&self) -> Mat4 {
		Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
	}
}

impl Default for Trs {
	fn default() -> Self {
		Self::IDENTITY
	}
}

/// A joint of a [`Rig`].
#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
	/// No two joints of a rig have the same.
	pub name: String,
	/// Its number in [`Rig::joints`], lower than that of the joint.
	pub parent: Option<usize>,
	/// How it stands when no clip moves it.
	pub rest: Trs,
}

/// What a vertex can follow: a joint, and the way back from where the joint is
/// at rest.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bone {
	/// `None`: what follows it stands still.
	pub joint: Option<usize>,
	pub inverse_bind: Mat4,
}

impl Bone {
	/// The matrix of the vertices that follow it, from the joints in the space
	/// of the model.
	pub fn matrix(&self, joints: &[Mat4]) -> Mat4 {
		self.joint
			.and_then(|joint| joints.get(joint))
			.map_or(Mat4::IDENTITY, |joint| *joint * self.inverse_bind)
	}
}

/// The bones a vertex follows.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SkinVertex {
	/// Numbers in [`Rig::bones`].
	pub bones: [u16; INFLUENCES],
	/// How much it follows each of them, of 65535. The sum is exactly that.
	pub weights: [u16; INFLUENCES],
}

impl SkinVertex {
	/// A vertex that follows one bone.
	pub const fn rigid(bone: u16) -> Self {
		Self {
			bones: [bone, 0, 0, 0],
			weights: [u16::MAX, 0, 0, 0],
		}
	}

	/// The strongest of `influences` (a bone and its weight), with a sum of 1.
	/// None of them has a weight: the vertex follows the first.
	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to 65535
	pub fn new(influences: &[(u16, f32)]) -> Self {
		let mut strongest: Vec<(u16, f32)> = influences
			.iter()
			.copied()
			.filter(|(_, weight)| weight.is_finite() && *weight > 0.0)
			.collect();
		strongest.sort_by(|a, b| b.1.total_cmp(&a.1));
		strongest.truncate(INFLUENCES);
		let sum: f32 = strongest.iter().map(|(_, weight)| weight).sum();
		if sum <= 0.0 {
			return Self::rigid(influences.first().map_or(0, |(bone, _)| *bone));
		}
		let mut vertex = Self::default();
		let mut left = u16::MAX;
		for (at, (bone, weight)) in strongest.into_iter().enumerate() {
			let share = ((weight / sum * f32::from(u16::MAX)).round() as u16).min(left);
			left -= share;
			vertex.bones[at] = bone;
			vertex.weights[at] = share;
		}
		// What rounding left over goes to the strongest: the sum is right.
		vertex.weights[0] += left;
		vertex
	}
}

/// How a vertex is moved by a morph target that is fully on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MorphDelta {
	pub position: Vec3,
	pub normal: Vec3,
}

/// One target of a mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct Morph {
	/// Its number in [`Rig::morphs`].
	pub target: usize,
	/// One for each vertex.
	pub deltas: Vec<MorphDelta>,
}

/// A morph target of a [`Rig`].
#[derive(Clone, Debug, PartialEq)]
pub struct MorphTarget {
	pub name: String,
	/// How much it is on when no clip says it.
	pub rest: f32,
}

/// A value at a time, in seconds.
pub type Key<T> = (f32, T);

/// How a clip moves a joint. The values between two keys are on a straight line
/// (for a rotation: on the shortest arc). An empty list: the clip leaves it at
/// rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
	/// The number of the joint in [`Rig::joints`].
	pub joint: usize,
	pub translation: Vec<Key<Vec3>>,
	pub rotation: Vec<Key<Quat>>,
	pub scale: Vec<Key<Vec3>>,
}

/// How a clip moves a morph target.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MorphTrack {
	/// The number of the target in [`Rig::morphs`].
	pub target: usize,
	pub weights: Vec<Key<f32>>,
}

/// An animation of a [`Rig`]. It starts at 0, whatever its source says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
	pub name: String,
	/// In seconds.
	pub duration: f32,
	/// In the order of the joints.
	pub tracks: Vec<Track>,
	pub morphs: Vec<MorphTrack>,
}

/// The skeleton of a model, what binds its vertices to it, and its clips.
#[derive(Clone, Debug, PartialEq)]
pub struct Rig {
	/// Depth first: a joint comes before its children, and they before the next
	/// one beside it.
	pub joints: Vec<Joint>,
	/// What [`SkinVertex::bones`] counts.
	pub bones: Vec<Bone>,
	pub morphs: Vec<MorphTarget>,
	pub clips: Vec<Clip>,
	/// What the skeleton stands in: the scale of the import settings.
	pub root: Mat4,
}

impl Rig {
	/// The joints at rest, in the space of the model.
	pub fn rest(&self) -> Vec<Mat4> {
		let mut world: Vec<Mat4> = Vec::with_capacity(self.joints.len());
		for joint in &self.joints {
			let parent = joint
				.parent
				.and_then(|parent| world.get(parent).copied())
				.unwrap_or(self.root);
			world.push(parent * joint.rest.matrix());
		}
		world
	}
}

/// The value of `keys` at `time`: `between` two of them, or the nearest at the
/// ends. `None` for no keys.
pub fn sample<T: Copy>(keys: &[Key<T>], time: f32, between: impl Fn(T, T, f32) -> T) -> Option<T> {
	let after = keys.partition_point(|(at, _)| *at <= time);
	let Some((from, a)) = after.checked_sub(1).and_then(|at| keys.get(at)).copied() else {
		return keys.first().map(|(_, value)| *value);
	};
	let Some((to, b)) = keys.get(after).copied() else {
		return Some(a);
	};
	Some(between(a, b, (time - from) / (to - from)))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_strongest_influences_stay_and_their_sum_is_one() {
		let vertex = SkinVertex::new(&[(1, 0.1), (2, 0.4), (3, 0.02), (4, 0.3), (5, 0.2)]);
		assert_eq!(vertex.bones, [2, 4, 5, 1]);
		let sum: u32 = vertex.weights.iter().map(|weight| u32::from(*weight)).sum();
		assert_eq!(sum, 65535);
		assert!(vertex.weights.is_sorted_by(|a, b| a >= b), "{vertex:?}");
	}

	#[test]
	fn a_vertex_without_weights_follows_its_first_joint() {
		assert_eq!(SkinVertex::new(&[(7, 0.0), (8, 0.0)]), SkinVertex::rigid(7));
		assert_eq!(SkinVertex::new(&[(7, f32::NAN), (8, 1.0)]), SkinVertex::rigid(8));
	}

	#[test]
	fn a_value_between_two_keys_is_between_them() {
		let keys = [(1.0, 10.0), (2.0, 20.0)];
		let lerp = |a: f32, b: f32, t: f32| (b - a).mul_add(t, a);
		assert_eq!(sample(&keys, 0.0, lerp), Some(10.0));
		assert_eq!(sample(&keys, 1.25, lerp), Some(12.5));
		assert_eq!(sample(&keys, 9.0, lerp), Some(20.0));
		assert_eq!(sample(&[], 1.0, lerp), None);
	}
}
