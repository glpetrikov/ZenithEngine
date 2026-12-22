//! What the renderer counted in the last frames, for the editor and for
//! tests: how many models a view has, how many of them the camera draws.
//!
//! Counted on the processor in `prepare` (the frustum and the distance), and
//! on the GPU (the occlusion test), whose count comes a frame or two late,
//! when the GPU has finished and the processor has read it.

use std::{
	collections::HashMap,
	sync::{Arc, Mutex},
};

use bevy_ecs::resource::Resource;

use crate::graph::ViewKey;

/// The counts of one view, in instances (a model is one; what is left of a
/// large model that was cut is counted by its parts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewStats {
	/// Every opaque and transparent model of the world.
	pub models: u32,
	/// The ones left after the frustum and the distance: what the camera is
	/// given.
	pub in_view: u32,
	/// The opaque ones among them that the occlusion test kept: what the camera
	/// draws. `None` while there is no count yet, or no occlusion test.
	pub drawn: Option<u32>,
	/// The same for the models that blend: the ones the occlusion test kept.
	pub transparent_drawn: Option<u32>,
	/// The models the shadow map is drawn from: the ones that touch the box of
	/// the light, not the ones the camera sees. 0 while there is no shadow.
	pub shadow_casters: u32,
}

/// The counts by view. A clone shares the numbers: the GPU callbacks keep one.
#[derive(Resource, Clone, Default)]
pub struct RenderStats {
	views: Arc<Mutex<HashMap<ViewKey, ViewStats>>>,
}

impl RenderStats {
	/// The counts of `view`.
	pub fn get(&self, view: ViewKey) -> Option<ViewStats> {
		self.views.lock().ok()?.get(&view).copied()
	}

	/// Changes the counts of `view`, made if there are none.
	pub fn update(&self, view: ViewKey, change: impl FnOnce(&mut ViewStats)) {
		if let Ok(mut views) = self.views.lock() {
			change(views.entry(view).or_default());
		}
	}

	/// Forgets the views that are not in `keep`.
	pub fn retain(&self, keep: impl Fn(&ViewKey) -> bool) {
		if let Ok(mut views) = self.views.lock() {
			views.retain(|key, _| keep(key));
		}
	}
}
