//! The skeletons and the clips of the models that move, read once.

use std::{collections::HashMap, sync::Arc};

use bevy_ecs::resource::Resource;
use glam::Mat4;
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::Project;
use zenith_renderer::assets::{AssetId, AssetKind, AssetRegistry, import::rig::Rig, load};

use crate::{
	clip::{Baked, Variant},
	graph::AnimatorGraph,
	motion::ClipRef,
	ozz::Skeleton,
	retarget::{Retarget, retarget},
	thin::Tolerance,
};

/// The rig of a model, and its joints for the library.
pub struct LoadedRig {
	pub rig: Rig,
	pub skeleton: Skeleton,
	/// The joints in the space of the model, when no clip moves them.
	pub rest: Vec<Mat4>,
	names: HashMap<String, usize>,
	/// The left ankle and the right one, as their names tell.
	feet: Option<[usize; 2]>,
}

impl LoadedRig {
	pub fn new(rig: Rig) -> ZResult<Self> {
		Ok(Self {
			skeleton: Skeleton::new(&rig.joints)?,
			rest: rig.rest(),
			names: rig
				.joints
				.iter()
				.enumerate()
				.map(|(at, joint)| (joint.name.clone(), at))
				.collect(),
			feet: Some([foot(&rig, Side::Left), foot(&rig, Side::Right)])
				.and_then(|[left, right]| Some([left?, right?])),
			rig,
		})
	}

	pub fn joint(&self, name: &str) -> Option<usize> {
		self.names.get(name).copied()
	}

	/// The joint `count` steps up from `joint`.
	pub fn above(&self, joint: usize, count: usize) -> Option<usize> {
		(0..count).try_fold(joint, |joint, _| self.rig.joints.get(joint)?.parent)
	}

	/// The toes of the foot whose ankle is `ankle`: the first joint on it.
	pub fn toe(&self, ankle: usize) -> Option<usize> {
		self.rig.joints.iter().position(|joint| joint.parent == Some(ankle))
	}

	/// The joints of the two ankles: those of `names`, or those that are called
	/// so.
	pub fn feet(&self, names: Option<&[String; 2]>) -> Option<[usize; 2]> {
		match names {
			Some([left, right]) => Some([self.joint(left)?, self.joint(right)?]),
			None => self.feet,
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
	Left,
	Right,
}

/// Which side of the body a joint is on, by its name: `LeftFoot`, `foot_l`,
/// `Bip01 L Foot`.
fn side_of(name: &str) -> Option<Side> {
	let name = name.to_ascii_lowercase();
	let is = |word: &str, letter: &str| {
		name.contains(word)
			|| name
				.split(|of: char| !of.is_ascii_alphanumeric())
				.any(|part| part == letter)
	};
	match (is("left", "l"), is("right", "r")) {
		(true, false) => Some(Side::Left),
		(false, true) => Some(Side::Right),
		_ => None,
	}
}

/// The ankle of `side`: the first joint from the root down that is called a
/// foot and is not a helper of one.
fn foot(rig: &Rig, side: Side) -> Option<usize> {
	rig.joints.iter().position(|joint| {
		let name = joint.name.to_ascii_lowercase();
		(name.contains("foot") || name.contains("ankle"))
			&& !["ik", "roll", "pole", "ctrl", "control", "end"].iter().any(|helper| {
				name.split(|of: char| !of.is_ascii_alphanumeric())
					.any(|part| part == *helper)
			})
			&& side_of(&joint.name) == Some(side)
	})
}

/// Where the rigs are read from.
#[derive(Clone, Copy)]
pub struct Assets<'a> {
	pub project: Option<&'a Project>,
	pub registry: Option<&'a AssetRegistry>,
}

/// What says which clip is played on which skeleton.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ClipKey {
	/// The model that moves.
	model: AssetId,
	/// The model the clip is in.
	source: AssetId,
	retarget: Option<AssetId>,
	clip: String,
	/// The clip whose first pose is taken off, for one that is added.
	from: Option<String>,
	variant: Variant,
}

/// The rigs and the clips that were used. A model is read from the project
/// the first time something plays it; one that cannot be read is told about
/// once and stands still.
#[derive(Resource, Default)]
pub struct RigCache {
	rigs: HashMap<AssetId, Option<Arc<LoadedRig>>>,
	clips: HashMap<ClipKey, Option<Arc<Baked>>>,
	graphs: HashMap<AssetId, File<AnimatorGraph>>,
	tables: HashMap<AssetId, File<Retarget>>,
	tolerance: Tolerance,
	/// How many frames ago the files were looked at.
	looked: u32,
	/// Goes up when something in it is not valid any more.
	pub generation: u64,
}

/// What is in a file, and which file that was.
struct File<T> {
	/// `None`: it cannot be read.
	data: Option<Arc<T>>,
	/// `None`: it is not from a file, or that is not on a disk.
	stamp: Option<Stamp>,
}

impl<T> File<T> {
	fn given(data: T) -> Self {
		Self {
			data: Some(Arc::new(data)),
			stamp: None,
		}
	}

	fn read(assets: Assets<'_>, id: AssetId, read: Read<T>) -> Self {
		Self {
			stamp: stamp(assets, id),
			data: read(assets, id).map(Arc::new),
		}
	}

	/// Reads it again if it was written. One with an error changes nothing.
	fn look(&mut self, assets: Assets<'_>, id: AssetId, read: Read<T>) -> bool {
		let now = stamp(assets, id);
		if now.is_none() || now == self.stamp {
			return false;
		}
		self.stamp = now;
		let Some(data) = read(assets, id) else {
			return false;
		};
		self.data = Some(Arc::new(data));
		true
	}
}

/// Reads an asset; what is wrong is told.
type Read<T> = fn(Assets<'_>, AssetId) -> Option<T>;

/// What changes when a file is written.
type Stamp = (std::time::SystemTime, u64);

/// So many frames are between two looks at the files.
const LOOK: u32 = 30;

fn stamp(assets: Assets<'_>, id: AssetId) -> Option<Stamp> {
	let path = assets.project?.disk_path(assets.registry?.path(id)?)?;
	let file = std::fs::metadata(path).ok()?;
	Some((file.modified().ok()?, file.len()))
}

impl RigCache {
	/// Gives the graph `graph.uuid` a graph that is not from a project.
	///
	/// # Errors
	/// `InvalidAsset` if it does not fit together.
	pub fn insert_graph(&mut self, graph: AnimatorGraph) -> ZResult<()> {
		let problems = graph.problems();
		if !problems.is_empty() {
			return Err(ZenithError::InvalidAsset(problems.join("; ")));
		}
		self.graphs.insert(graph.uuid, File::given(graph.resolved()));
		Ok(())
	}

	/// Gives the table `table.uuid` a table that is not from a project.
	///
	/// # Errors
	/// `InvalidAsset` if it names a joint twice.
	pub fn insert_retarget(&mut self, table: Retarget) -> ZResult<()> {
		let problems = table.problems();
		if !problems.is_empty() {
			return Err(ZenithError::InvalidAsset(problems.join("; ")));
		}
		self.forget_table(table.uuid);
		self.tables.insert(table.uuid, File::given(table));
		Ok(())
	}

	/// The clips that were made with the table `id` are made again.
	fn forget_table(&mut self, id: AssetId) {
		self.clips.retain(|key, _| key.retarget != Some(id));
		self.generation += 1;
	}

	/// The graph `id`. `None`: it cannot be read, which was told.
	pub fn graph(&mut self, assets: Assets<'_>, id: AssetId) -> Option<Arc<AnimatorGraph>> {
		if let Some(known) = self.graphs.get(&id) {
			return known.data.clone();
		}
		if assets.project.is_none() || assets.registry.is_none() {
			return None;
		}
		let file = File::read(assets, id, read_graph);
		let graph = file.data.clone();
		self.graphs.insert(id, file);
		graph
	}

	fn table(&mut self, assets: Assets<'_>, id: AssetId) -> Option<Arc<Retarget>> {
		if let Some(known) = self.tables.get(&id) {
			return known.data.clone();
		}
		if assets.project.is_none() || assets.registry.is_none() {
			return None;
		}
		let file = File::read(assets, id, read_table);
		let table = file.data.clone();
		self.tables.insert(id, file);
		table
	}

	/// A frame begins: now and then the files are looked at, and those that
	/// were written are read again. One with an error changes nothing.
	pub fn look(&mut self, assets: Assets<'_>) {
		self.looked += 1;
		if self.looked < LOOK {
			return;
		}
		self.looked = 0;
		for (id, file) in &mut self.graphs {
			file.look(assets, *id, read_graph);
		}
		let tables = self.tables.iter_mut();
		let changed: Vec<AssetId> = tables
			.filter_map(|(id, file)| file.look(assets, *id, read_table).then_some(*id))
			.collect();
		for id in changed {
			self.forget_table(id);
		}
	}

	/// The model `id` changed: it is read again.
	pub fn invalidate(&mut self, id: AssetId) {
		self.rigs.remove(&id);
		self.clips.retain(|key, _| key.model != id && key.source != id);
		self.generation += 1;
	}

	/// How far the clips may be from what was made: the more, the fewer keys
	/// they have. All are made again.
	pub fn set_tolerance(&mut self, tolerance: Tolerance) {
		self.tolerance = tolerance;
		self.clips.clear();
		self.generation += 1;
	}

	/// How many keys the clips that are played had, and how many are left.
	pub fn keys(&self) -> [usize; 2] {
		self.clips.values().flatten().fold([0, 0], |[before, now], clip| {
			[before + clip.keys[0], now + clip.keys[1]]
		})
	}

	/// Everything is read again.
	pub fn clear(&mut self) {
		self.rigs.clear();
		self.clips.clear();
		self.graphs.clear();
		self.tables.clear();
		self.generation += 1;
	}

	/// Gives the model `id` a rig that is not from a project.
	///
	/// # Errors
	/// `InvalidAsset` if its joints are no skeleton.
	pub fn insert(&mut self, id: AssetId, rig: Rig) -> ZResult<()> {
		self.invalidate(id);
		self.rigs.insert(id, Some(Arc::new(LoadedRig::new(rig)?)));
		Ok(())
	}

	/// The names of the clips of the model `id`, if it was used, and how long
	/// they are, in seconds.
	pub fn clips_of(&self, id: AssetId) -> Vec<(&str, f32)> {
		let Some(Some(loaded)) = self.rigs.get(&id) else {
			return Vec::new();
		};
		loaded
			.rig
			.clips
			.iter()
			.map(|clip| (clip.name.as_str(), clip.duration))
			.collect()
	}

	/// The rig of the model `id`. `None`: it has none.
	pub fn rig(&mut self, assets: Assets<'_>, id: AssetId) -> Option<Arc<LoadedRig>> {
		if let Some(known) = self.rigs.get(&id) {
			return known.clone();
		}
		let (Some(project), Some(registry)) = (assets.project, assets.registry) else {
			return None;
		};
		let loaded = load::rig(project, registry, id)
			.and_then(|rig| rig.map(LoadedRig::new).transpose())
			.unwrap_or_else(|error| {
				zenith_log::warn!("The model {id} cannot be animated: {error}");
				None
			})
			.map(Arc::new);
		self.rigs.insert(id, loaded.clone());
		loaded
	}

	/// `clip` for the skeleton of `model`. `None`: it has no name, or it is not
	/// there.
	pub fn clip(&mut self, assets: Assets<'_>, model: AssetId, clip: &ClipRef, variant: Variant) -> Option<Arc<Baked>> {
		if clip.clip.is_empty() {
			return None;
		}
		let source = clip.source.unwrap_or(model);
		let key = ClipKey {
			model,
			source,
			retarget: clip.retarget,
			clip: clip.clip.clone(),
			from: clip.from.clone().filter(|_| variant == Variant::Additive),
			variant,
		};
		if let Some(known) = self.clips.get(&key) {
			return known.clone();
		}
		let rig = self.rig(assets, model)?;
		let source_rig = if source == model {
			Some(Arc::clone(&rig))
		} else {
			self.rig(assets, source)
		};
		let table = clip.retarget.and_then(|table| self.table(assets, table));
		let baked = source_rig.and_then(|source_rig| bake(&rig, &source_rig, &key, table.as_deref(), &self.tolerance));
		self.clips.insert(key, baked.clone());
		baked
	}
}

fn read_graph(assets: Assets<'_>, id: AssetId) -> Option<AnimatorGraph> {
	let graph = load::text(assets.project?, assets.registry?, id, AssetKind::Animator)
		.and_then(|text| AnimatorGraph::parse(&text))
		.map_err(|error| zenith_log::warn!("The animator {id} cannot be used: {error}"))
		.ok()?;
	let unknown = graph.unknown();
	if !unknown.is_empty() {
		zenith_log::warn!("The animator {id} has what is not known here: {}", unknown.join(", "));
	}
	Some(graph.resolved())
}

fn read_table(assets: Assets<'_>, id: AssetId) -> Option<Retarget> {
	load::text(assets.project?, assets.registry?, id, AssetKind::Retarget)
		.and_then(|text| Retarget::parse(&text))
		.map_err(|error| zenith_log::warn!("The table {id} cannot be used: {error}"))
		.ok()
}

fn bake(
	rig: &LoadedRig,
	source: &LoadedRig,
	key: &ClipKey,
	table: Option<&Retarget>,
	tolerance: &Tolerance,
) -> Option<Arc<Baked>> {
	let find = |name: &str| {
		let found = source.rig.clips.iter().find(|clip| clip.name == name);
		if found.is_none() {
			let known: Vec<&str> = source.rig.clips.iter().map(|clip| clip.name.as_str()).collect();
			zenith_log::warn!("The model {} has no clip \"{name}\", only {known:?}", key.source);
		}
		found
	};
	let clip = find(&key.clip)?;
	let from = key.from.as_deref().and_then(find);
	let made = table.map_or_else(
		|| Baked::new(&rig.rig, &source.rig, clip, key.variant, from, tolerance),
		|table| {
			let clip = retarget(source, rig, clip, table)?;
			let from = from.map(|from| retarget(source, rig, from, table)).transpose()?;
			Baked::new(&rig.rig, &rig.rig, &clip, key.variant, from.as_ref(), tolerance)
		},
	);
	made.map(Arc::new)
		.map_err(|error| {
			zenith_log::warn!(
				"The clip \"{}\" of the model {} cannot be played: {error}",
				key.clip,
				key.source
			);
		})
		.ok()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_side_of_a_joint_is_in_its_name() {
		for name in [
			"LeftFoot",
			"mixamorig:LeftFoot",
			"foot_l",
			"Bip01 L Foot",
			"l_ankle",
			"foot.L",
		] {
			assert!(side_of(name) == Some(Side::Left), "{name}");
		}
		for name in ["RightFoot", "foot_r", "ankle.R"] {
			assert!(side_of(name) == Some(Side::Right), "{name}");
		}
		for name in ["Hips", "Collar", "ball"] {
			assert!(side_of(name).is_none(), "{name}");
		}
	}

	#[test]
	fn the_feet_are_found() -> ZResult<()> {
		let rig = LoadedRig::new(crate::person::rig())?;
		assert_eq!(
			rig.feet(None),
			Some(["LeftFoot", "RightFoot"].map(crate::person::number))
		);
		let names = ["LeftHand".to_string(), "RightHand".to_string()];
		assert_eq!(
			rig.feet(Some(&names)),
			Some(["LeftHand", "RightHand"].map(crate::person::number))
		);
		Ok(())
	}
}
