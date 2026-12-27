//! The skins, the morph targets and the animations of a glTF, as a [`Rig`].

use std::{
	collections::{HashMap, HashSet},
	ops::Range,
};

use glam::{Mat4, Quat, Vec3};
use gltf::{
	Gltf,
	animation::{Interpolation, Property, util::ReadOutputs},
};
use zenith_error::{ZResult, ZenithError};

use super::{
	gltf::{bad, scene_nodes},
	mesh::{ModelImport, lod_of},
	rig::{Bone, Clip, Joint, Key, MAX_JOINTS, MorphTarget, MorphTrack, Rig, Track, Trs},
};

/// How often a curve that is not made of straight lines is read, in seconds.
const CURVE_STEP: f32 = 1.0 / 30.0;

/// How long before the next key a value that jumps still holds, in seconds.
const JUMP: f32 = 1.0e-3;

/// The data of a buffer: the binary chunk is the only one a `.glb` has.
fn data<'s>(buffer: &gltf::Buffer<'_>, blob: Option<&'s [u8]>) -> Option<&'s [u8]> {
	match buffer.source() {
		gltf::buffer::Source::Bin => blob,
		gltf::buffer::Source::Uri(_) => None,
	}
}

/// How the mesh of a node is bound.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bound {
	/// Where its vertices stand at rest.
	pub world: Mat4,
	/// Its first bone.
	pub first: u16,
	/// How many bones the `JOINTS_0` of its vertices may name; 0: the mesh has
	/// no skin and follows the bone `first` as it is.
	pub joints: u16,
	/// The number of its first morph target.
	pub morph: usize,
}

/// The skeleton of a glTF, and what each mesh follows.
pub(super) struct Rigging {
	joints: Vec<Joint>,
	/// The joint of a node.
	joint_of: HashMap<usize, usize>,
	bones: Vec<Bone>,
	morphs: Vec<MorphTarget>,
	/// By the node of the mesh.
	bound: HashMap<usize, Bound>,
	scale: f32,
}

impl Rigging {
	/// `None`: nothing in the scene moves.
	pub fn of(gltf: &Gltf, blob: Option<&[u8]>, settings: &ModelImport) -> ZResult<Option<Self>> {
		let nodes = scene_nodes(gltf);
		let mut moving: HashSet<usize> = gltf
			.animations()
			.flat_map(|animation| animation.channels().collect::<Vec<_>>())
			.filter(|channel| channel.target().property() != Property::MorphTargetWeights)
			.map(|channel| channel.target().node().index())
			.collect();
		for (node, _) in &nodes {
			if let (Some(_), Some(skin)) = (node.mesh(), node.skin()) {
				moving.extend(skin.joints().map(|joint| joint.index()));
			}
		}
		let morphs = nodes.iter().any(|(node, _)| targets_of(node) > 0);
		if moving.is_empty() && !morphs {
			return Ok(None);
		}

		let mut rigging = Self {
			joints: Vec::new(),
			joint_of: HashMap::new(),
			bones: Vec::new(),
			morphs: Vec::new(),
			bound: HashMap::new(),
			scale: settings.scale,
		};
		rigging.add_joints(gltf, moving);
		if rigging.joints.len() > MAX_JOINTS {
			zenith_log::warn!(
				"The model has {} joints, more than {MAX_JOINTS}: it is imported without its animations",
				rigging.joints.len()
			);
			return Ok(None);
		}
		rigging.bind(&nodes, blob)?;
		Ok(Some(rigging))
	}

	/// The joints: the `moving` nodes and everything above them, depth first.
	fn add_joints(&mut self, gltf: &Gltf, mut moving: HashSet<usize>) {
		let mut parents: HashMap<usize, usize> = HashMap::new();
		for node in gltf.nodes() {
			for child in node.children() {
				parents.insert(child.index(), node.index());
			}
		}
		for start in moving.clone() {
			let mut at = start;
			while let Some(parent) = parents.get(&at).copied() {
				if !moving.insert(parent) {
					break;
				}
				at = parent;
			}
		}
		let mut names: HashSet<String> = HashSet::new();
		let mut stack: Vec<(gltf::Node<'_>, Option<usize>)> = gltf
			.nodes()
			.filter(|node| !parents.contains_key(&node.index()))
			.map(|node| (node, None))
			.collect();
		// The last one is taken first.
		stack.reverse();
		while let Some((node, parent)) = stack.pop() {
			if !moving.contains(&node.index()) || self.joint_of.contains_key(&node.index()) {
				continue;
			}
			let (translation, rotation, scale) = node.transform().decomposed();
			let index = self.joints.len();
			let name = node
				.name()
				.map_or_else(|| format!("node{}", node.index()), str::to_string);
			self.joints.push(Joint {
				name: unique(&name, &mut names),
				parent,
				rest: Trs {
					translation: Vec3::from_array(translation),
					rotation: unit(Quat::from_array(rotation)),
					scale: Vec3::from_array(scale),
				},
			});
			self.joint_of.insert(node.index(), index);
			let first = stack.len();
			stack.extend(node.children().map(|child| (child, Some(index))));
			stack[first..].reverse();
		}
	}

	/// The bones and the morph targets of the meshes of `nodes`.
	fn bind(&mut self, nodes: &[(gltf::Node<'_>, Mat4)], blob: Option<&[u8]>) -> ZResult<()> {
		let rest = Rig {
			joints: std::mem::take(&mut self.joints),
			bones: Vec::new(),
			morphs: Vec::new(),
			clips: Vec::new(),
			root: Mat4::IDENTITY,
		};
		let at_rest = rest.rest();
		self.joints = rest.joints;
		let unscaled = Mat4::from_scale(Vec3::splat(self.scale.recip()));
		// The joint the parts of the tree without one of their own hang on.
		let mut above: HashMap<usize, Option<usize>> = HashMap::new();
		let mut skins: HashMap<usize, (u16, u16, Mat4)> = HashMap::new();
		let mut rigid: HashMap<Option<usize>, u16> = HashMap::new();
		let mut of_levels: HashMap<String, Range<usize>> = HashMap::new();
		for (node, world) in nodes {
			let joint = self
				.joint_of
				.get(&node.index())
				.copied()
				.or_else(|| above.get(&node.index()).copied().flatten());
			for child in node.children() {
				above.insert(child.index(), joint);
			}
			let Some(mesh) = node.mesh() else {
				continue;
			};
			let morph = self.add_morphs(node, &mesh, &mut of_levels);
			let skin = node.skin().filter(|skin| skin.joints().next().is_some());
			let bound = if let Some(skin) = skin {
				let (first, joints, world) = if let Some(known) = skins.get(&skin.index()) {
					*known
				} else {
					let first = next_bone(&self.bones)?;
					let joints: Vec<usize> = skin
						.joints()
						.filter_map(|joint| self.joint_of.get(&joint.index()).copied())
						.collect();
					let inverse: Vec<Mat4> = skin
						.reader(|buffer| data(&buffer, blob))
						.read_inverse_bind_matrices()
						.map_or_default(|all| all.map(|matrix| Mat4::from_cols_array_2d(&matrix)).collect());
					let inverse_of = |at: usize| inverse.get(at).copied().unwrap_or(Mat4::IDENTITY);
					// Where the mesh stands when the joints do as when it was
					// bound: the same for each of them.
					let world = joints
						.first()
						.and_then(|joint| at_rest.get(*joint))
						.map(|joint| *joint * inverse_of(0))
						.filter(|world| world.is_finite() && world.determinant().abs() > f32::MIN_POSITIVE)
						.unwrap_or(Mat4::IDENTITY);
					let back = world.inverse() * unscaled;
					self.bones.extend(joints.iter().enumerate().map(|(at, joint)| Bone {
						joint: Some(*joint),
						inverse_bind: inverse_of(at) * back,
					}));
					let count = u16::try_from(joints.len()).map_err(|_| too_many_bones())?;
					skins.insert(skin.index(), (first, count, world));
					(first, count, world)
				};
				Bound {
					world,
					first,
					joints,
					morph,
				}
			} else {
				let first = if let Some(bone) = rigid.get(&joint) {
					*bone
				} else {
					let first = next_bone(&self.bones)?;
					self.bones.push(Bone {
						joint,
						inverse_bind: joint
							.and_then(|joint| at_rest.get(joint))
							.map(|joint| joint.inverse() * unscaled)
							.filter(Mat4::is_finite)
							.unwrap_or(Mat4::IDENTITY),
					});
					rigid.insert(joint, first);
					first
				};
				Bound {
					world: *world,
					first,
					joints: 0,
					morph,
				}
			};
			self.bound.insert(node.index(), bound);
		}
		next_bone(&self.bones).map(drop)
	}

	/// The morph targets of a mesh; returns the number of its first. The levels
	/// of detail of one thing (`of_levels`, by its name) share theirs: a clip
	/// moves only those of the first.
	fn add_morphs(
		&mut self,
		node: &gltf::Node<'_>,
		mesh: &gltf::Mesh<'_>,
		of_levels: &mut HashMap<String, Range<usize>>,
	) -> usize {
		let weights = node.weights().or_else(|| mesh.weights()).unwrap_or_default();
		// Where the exporters put the names; glTF itself has none.
		let named: Vec<String> = mesh
			.extras()
			.as_ref()
			.and_then(|extras| serde_json::from_str::<serde_json::Value>(extras.get()).ok())
			.and_then(|extras| serde_json::from_value(extras.get("targetNames")?.clone()).ok())
			.unwrap_or_default();
		let targets: Vec<MorphTarget> = (0..targets_of(node))
			.map(|at| MorphTarget {
				name: named.get(at).cloned().unwrap_or_else(|| format!("morph{at}")),
				rest: weights.get(at).copied().unwrap_or(0.0),
			})
			.collect();
		let first = self.morphs.len();
		let lod = node.name().and_then(lod_of).or_else(|| mesh.name().and_then(lod_of));
		if let Some(lod) = lod.filter(|_| !targets.is_empty()) {
			let known = of_levels
				.get(&lod.group)
				.and_then(|known| Some((known.start, self.morphs.get(known.clone())?)));
			if let Some((start, known)) = known {
				let names = known.iter().map(|target| &target.name);
				if targets.len() <= known.len()
					&& targets
						.iter()
						.map(|target| &target.name)
						.zip(names)
						.all(|(a, b)| a == b)
				{
					return start;
				}
			} else {
				of_levels.insert(lod.group, first..first + targets.len());
			}
		}
		self.morphs.extend(targets);
		first
	}

	/// What the mesh of the node `index` follows.
	pub fn bound(&self, index: usize) -> Option<Bound> {
		self.bound.get(&index).copied()
	}

	pub const fn bones(&self) -> usize {
		self.bones.len()
	}

	pub const fn morphs(&self) -> usize {
		self.morphs.len()
	}

	/// The whole rig, with the clips of the glTF.
	pub fn into_rig(self, gltf: &Gltf, blob: Option<&[u8]>) -> Rig {
		let mut names = HashSet::new();
		let clips = gltf
			.animations()
			.filter_map(|animation| self.clip(&animation, blob, &mut names))
			.collect();
		Rig {
			joints: self.joints,
			bones: self.bones,
			morphs: self.morphs,
			clips,
			root: Mat4::from_scale(Vec3::splat(self.scale)),
		}
	}

	fn clip(&self, animation: &gltf::Animation<'_>, blob: Option<&[u8]>, names: &mut HashSet<String>) -> Option<Clip> {
		let mut tracks: HashMap<usize, Track> = HashMap::new();
		let mut morphs: Vec<MorphTrack> = Vec::new();
		for channel in animation.channels() {
			let node = channel.target().node().index();
			let reader = channel.reader(|buffer| data(&buffer, blob));
			let (Some(times), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else {
				continue;
			};
			let curve = Curve {
				times: times.collect(),
				interpolation: channel.sampler().interpolation(),
			};
			let joint = self.joint_of.get(&node).copied();
			let mut track = |change: &mut dyn FnMut(&mut Track)| {
				if let Some(joint) = joint {
					change(tracks.entry(joint).or_insert_with(|| Track {
						joint,
						..Track::default()
					}));
				}
			};
			match outputs {
				ReadOutputs::Translations(values) => {
					let keys = curve.of_vectors(values);
					track(&mut |track| track.translation.clone_from(&keys));
				}
				ReadOutputs::Scales(values) => {
					let keys = curve.of_vectors(values);
					track(&mut |track| track.scale.clone_from(&keys));
				}
				ReadOutputs::Rotations(values) => {
					let values: Vec<glam::Vec4> = values.into_f32().map(glam::Vec4::from_array).collect();
					let keys: Vec<Key<Quat>> = curve
						.keys(&values)
						.into_iter()
						.map(|(at, value)| (at, unit(Quat::from_vec4(value))))
						.collect();
					track(&mut |track| track.rotation.clone_from(&keys));
				}
				ReadOutputs::MorphTargetWeights(values) => {
					let Some(bound) = self.bound.get(&node) else {
						continue;
					};
					let values: Vec<f32> = values.into_f32().collect();
					let per_key = if curve.interpolation == Interpolation::CubicSpline {
						3
					} else {
						1
					};
					let count = values.len() / (curve.times.len() * per_key).max(1);
					for at in 0..count {
						let of_one: Vec<f32> = values.iter().copied().skip(at).step_by(count).collect();
						morphs.push(MorphTrack {
							target: bound.morph + at,
							weights: curve.keys(&of_one),
						});
					}
				}
			}
		}
		let mut tracks: Vec<Track> = tracks.into_values().collect();
		tracks.sort_by_key(|track| track.joint);
		// One track for each: levels of detail that share a target may each
		// have one.
		let mut moved = HashSet::new();
		morphs.retain(|track| {
			track.target < self.morphs.len() && !track.weights.is_empty() && moved.insert(track.target)
		});
		let name = animation
			.name()
			.map_or_else(|| format!("clip{}", animation.index()), str::to_string);
		starting_at_zero(Clip {
			name: unique(&name, names),
			duration: 0.0,
			tracks,
			morphs,
		})
	}
}

/// How many morph targets the mesh of `node` has.
fn targets_of(node: &gltf::Node<'_>) -> usize {
	node.mesh()
		.and_then(|mesh| {
			mesh.primitives()
				.map(|primitive| primitive.morph_targets().count())
				.max()
		})
		.unwrap_or(0)
}

fn too_many_bones() -> ZenithError {
	bad("more than 65535 bones")
}

/// The number the next bone gets.
fn next_bone(bones: &[Bone]) -> ZResult<u16> {
	u16::try_from(bones.len()).map_err(|_| too_many_bones())
}

fn unit(rotation: Quat) -> Quat {
	let length = rotation.length();
	if length.is_finite() && length > 0.0 {
		rotation / length
	} else {
		Quat::IDENTITY
	}
}

/// `name`, with a number if it is taken.
fn unique(name: &str, taken: &mut HashSet<String>) -> String {
	// A name ends at a zero in the files of the animation library.
	let name = name.replace('\0', "");
	let mut free = name.clone();
	let mut number = 2;
	while !taken.insert(free.clone()) {
		free = format!("{name}#{number}");
		number += 1;
	}
	free
}

/// `clip` moved so its first key is at 0, with its duration. An exporter that
/// counts frames from 1 would leave a hole at the start of a loop. `None`: it
/// moves nothing.
fn starting_at_zero(mut clip: Clip) -> Option<Clip> {
	let (mut first, mut last) = (f32::MAX, f32::MIN);
	each_time(&mut clip, &mut |time| {
		first = first.min(*time);
		last = last.max(*time);
	});
	if first > last {
		return None;
	}
	each_time(&mut clip, &mut |time| *time -= first);
	clip.duration = last - first;
	Some(clip)
}

fn each_time(clip: &mut Clip, change: &mut dyn FnMut(&mut f32)) {
	for track in &mut clip.tracks {
		track.translation.iter_mut().for_each(|(time, _)| change(time));
		track.rotation.iter_mut().for_each(|(time, _)| change(time));
		track.scale.iter_mut().for_each(|(time, _)| change(time));
	}
	for track in &mut clip.morphs {
		track.weights.iter_mut().for_each(|(time, _)| change(time));
	}
}

/// What a key can hold: a point of a space the curves are in.
trait Point: Copy + std::ops::Add<Output = Self> + std::ops::Mul<f32, Output = Self> {
	fn is_number(self) -> bool;
}

impl Point for f32 {
	fn is_number(self) -> bool {
		self.is_finite()
	}
}

impl Point for Vec3 {
	fn is_number(self) -> bool {
		self.is_finite()
	}
}

impl Point for glam::Vec4 {
	fn is_number(self) -> bool {
		self.is_finite()
	}
}

/// The times of a sampler, and what is between them.
struct Curve {
	times: Vec<f32>,
	interpolation: Interpolation,
}

impl Curve {
	fn of_vectors(&self, values: impl Iterator<Item = [f32; 3]>) -> Vec<Key<Vec3>> {
		let values: Vec<Vec3> = values.map(Vec3::from_array).collect();
		self.keys(&values)
	}

	/// The curve through `values` as straight lines. The times of the keys only
	/// go up.
	fn keys<T: Point>(&self, values: &[T]) -> Vec<Key<T>> {
		let mut keys: Vec<Key<T>> = Vec::new();
		let mut add = |time: f32, value: T| {
			if time.is_finite() && value.is_number() && keys.last().is_none_or(|(last, _)| *last < time) {
				keys.push((time, value));
			}
		};
		match self.interpolation {
			Interpolation::Linear => {
				for (time, value) in self.times.iter().zip(values) {
					add(*time, *value);
				}
			}
			Interpolation::Step => {
				let mut held: Option<Key<T>> = None;
				for (&time, &value) in self.times.iter().zip(values) {
					if let Some((from, before)) = held {
						add(time - JUMP.min((time - from) * 0.5), before);
					}
					add(time, value);
					held = Some((time, value));
				}
			}
			Interpolation::CubicSpline => {
				// Three values for each time: the way in, the value, the way
				// out.
				let points: Vec<(f32, [T; 3])> = self
					.times
					.iter()
					.copied()
					.zip(values.as_chunks::<3>().0.iter().copied())
					.collect();
				for pair in points.windows(2) {
					let [(from, [_, a, out]), (to, [into, b, _])] = pair else {
						continue;
					};
					let length = to - from;
					#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
					let steps = (length / CURVE_STEP).ceil().clamp(1.0, 10_000.0) as u16;
					for step in 0..steps {
						let t = f32::from(step) / f32::from(steps);
						let (t2, t3) = (t * t, t * t * t);
						let value = *a * 2.0f32.mul_add(t3, (-3.0f32).mul_add(t2, 1.0))
							+ *out * ((2.0f32.mul_add(-t2, t3) + t) * length)
							+ *b * (-2.0f32).mul_add(t3, 3.0 * t2)
							+ *into * ((t3 - t2) * length);
						add(length.mul_add(t, *from), value);
					}
				}
				if let Some((time, [_, value, _])) = points.last() {
					add(*time, *value);
				}
			}
		}
		keys
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn curve(interpolation: Interpolation, times: &[f32]) -> Curve {
		Curve {
			times: times.to_vec(),
			interpolation,
		}
	}

	#[test]
	fn a_step_holds_its_value_until_the_next_key() {
		let keys = curve(Interpolation::Step, &[0.0, 1.0, 2.0]).keys(&[1.0, 5.0, 3.0]);
		let at = |time| super::super::rig::sample(&keys, time, |a, b, t| (b - a).mul_add(t, a));
		assert_eq!(at(0.9), Some(1.0));
		assert_eq!(at(1.0), Some(5.0));
		assert_eq!(at(1.9), Some(5.0));
		assert_eq!(at(2.0), Some(3.0));
	}

	#[test]
	fn a_spline_goes_through_its_keys_and_is_smooth_between_them() {
		// From 0 to 1 with no slope at the ends.
		let values = [0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
		let keys = curve(Interpolation::CubicSpline, &[0.0, 1.0]).keys(&values);
		let at = |time| super::super::rig::sample(&keys, time, |a, b, t| (b - a).mul_add(t, a)).unwrap_or(f32::NAN);
		assert!((at(0.0)).abs() < 1e-6);
		assert!((at(0.5) - 0.5).abs() < 1e-3, "{}", at(0.5));
		// 3t^2 - 2t^3.
		assert!((at(0.25) - 0.156_25).abs() < 1e-3, "{}", at(0.25));
		assert!((at(1.0) - 1.0).abs() < 1e-6);
	}

	#[test]
	fn keys_that_go_back_or_are_no_numbers_are_left_out() {
		let keys = curve(Interpolation::Linear, &[0.0, 1.0, 1.0, 0.5, 2.0]).keys(&[1.0, 2.0, 9.0, 9.0, f32::NAN]);
		assert_eq!(keys, [(0.0, 1.0), (1.0, 2.0)]);
	}

	#[test]
	fn a_name_that_is_taken_gets_a_number() {
		let mut taken = HashSet::new();
		assert_eq!(unique("a", &mut taken), "a");
		assert_eq!(unique("a", &mut taken), "a#2");
		assert_eq!(unique("a", &mut taken), "a#3");
	}
}
