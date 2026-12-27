//! The skeletons and the clips of the models that move, read once.

use std::{collections::HashMap, sync::Arc};

use bevy_ecs::resource::Resource;
use zenith_error::ZResult;
use zenith_filesystem::Project;
use zenith_renderer::assets::{AssetId, AssetRegistry, import::rig::Rig, load};

use crate::{
	clip::{Baked, Variant},
	ozz::Skeleton,
};

/// The rig of a model, and its joints for the library.
pub struct LoadedRig {
	pub rig: Rig,
	pub skeleton: Skeleton,
}

impl LoadedRig {
	fn new(rig: Rig) -> ZResult<Self> {
		Ok(Self {
			skeleton: Skeleton::new(&rig.joints)?,
			rig,
		})
	}

	pub fn joint(&self, name: &str) -> Option<usize> {
		self.rig.joints.iter().position(|joint| joint.name == name)
	}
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
	clip: String,
	variant: Variant,
}

/// The rigs and the clips that were used. A model is read from the project
/// the first time something plays it; one that cannot be read is told about
/// once and stands still.
#[derive(Resource, Default)]
pub struct RigCache {
	rigs: HashMap<AssetId, Option<Arc<LoadedRig>>>,
	clips: HashMap<ClipKey, Option<Arc<Baked>>>,
	/// Goes up when something in it is not valid any more.
	pub generation: u64,
}

impl RigCache {
	/// The model `id` changed: it is read again.
	pub fn invalidate(&mut self, id: AssetId) {
		self.rigs.remove(&id);
		self.clips.retain(|key, _| key.model != id && key.source != id);
		self.generation += 1;
	}

	/// Everything is read again.
	pub fn clear(&mut self) {
		self.rigs.clear();
		self.clips.clear();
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

	/// The clip `clip` of the model `source` for the skeleton of `model`.
	pub fn clip(
		&mut self,
		assets: Assets<'_>,
		model: AssetId,
		source: AssetId,
		clip: &str,
		variant: Variant,
	) -> Option<Arc<Baked>> {
		let key = ClipKey {
			model,
			source,
			clip: clip.to_string(),
			variant,
		};
		if let Some(known) = self.clips.get(&key) {
			return known.clone();
		}
		let rig = self.rig(assets, model)?;
		let from = if source == model {
			Some(Arc::clone(&rig))
		} else {
			self.rig(assets, source)
		};
		let baked = from.and_then(|from| {
			let Some(found) = from.rig.clips.iter().find(|of| of.name == clip) else {
				let known: Vec<&str> = from.rig.clips.iter().map(|clip| clip.name.as_str()).collect();
				zenith_log::warn!("The model {source} has no clip \"{clip}\", only {known:?}");
				return None;
			};
			Baked::new(&rig.rig, &from.rig, found, variant)
				.map(Arc::new)
				.map_err(|error| {
					zenith_log::warn!("The clip \"{clip}\" of the model {source} cannot be played: {error}");
				})
				.ok()
		});
		self.clips.insert(key, baked.clone());
		baked
	}
}
