//! Which level of detail of a model a view draws.
//!
//! The levels are meshes of the model named for it (`Tree_LOD0`, `Tree_LOD1`,
//! see [`lod_of`](crate::assets::import::mesh::lod_of)). The smaller the model
//! is on the screen, the further down the list
//! ([`ModelImport::lod_sizes`](crate::assets::import::mesh::ModelImport)) its
//! level is. A view draws one level of a model everywhere, in its shadows too:
//! a shadow from another shape would not fit the thing that casts it.
//!
//! A model that goes over to another level does it in a short time
//! ([`RenderSettings::lod_fade`](crate::RenderSettings)): the pixels of the one
//! turn into those of the other, a few each frame. Only then are two levels
//! drawn.

use std::collections::HashMap;

use bevy_ecs::entity::Entity;
use glam::{DVec3, Vec3};

use super::{culling::transformed_box, draw_lists::Standing, views::PreparedView};
use crate::{
	assets::AssetId,
	cache::{Bounds, GpuMesh},
	graph::ViewKey,
	prepare::InstanceData,
};

/// The eye that sees the models.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
	position: DVec3,
	/// The y scale of the projection.
	scale: f32,
	/// Things get smaller with the distance.
	perspective: bool,
}

impl Eye {
	pub const fn of(view: &PreparedView) -> Self {
		let proj = &view.uniform.proj;
		Self {
			position: view.position,
			scale: proj[1][1],
			// An orthographic matrix has 1 in the corner, a perspective one 0.
			perspective: proj[3][3] == 0.0,
		}
	}

	/// How much of the height of the view the sphere around the model covers;
	/// more than all of it for one the camera is inside of.
	fn size(&self, bounds: Bounds, stands: Standing) -> f32 {
		let model = InstanceData::model_matrix(stands, self.position);
		let (center, half) = transformed_box(model, bounds);
		let radius = half.length();
		if !self.perspective {
			return radius * self.scale;
		}
		let distance = center.distance(Vec3::ZERO);
		if distance > radius {
			radius * self.scale / distance
		} else {
			f32::INFINITY
		}
	}
}

/// The levels of a model a view draws.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
	pub now: u8,
	/// The one it had before, and the part of the pixels `now` has already.
	pub before: Option<(u8, f32)>,
}

/// Which instances of a mesh a batch has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fade {
	/// All their pixels are drawn.
	#[default]
	Whole,
	/// They come in the place of another level: a part of the pixels.
	Coming,
	/// They go: the other part.
	Going,
}

impl Levels {
	/// How a part of the model with `levels` is drawn, and the number for the
	/// shader (`is_faded` of `common.wesl`). `None`: not at all.
	pub fn fade_of(&self, has: impl Fn(u8) -> bool) -> Option<(Fade, f32)> {
		let now = has(self.now);
		let Some((before, share)) = self.before else {
			return now.then_some((Fade::Whole, 0.0));
		};
		// 0 would say that it does not fade.
		let share = share.clamp(1e-3, 1.0);
		match (now, has(before)) {
			(true, true) => Some((Fade::Whole, 0.0)),
			(true, false) => Some((Fade::Coming, share)),
			(false, true) => Some((Fade::Going, -share)),
			(false, false) => None,
		}
	}
}

/// What a view drew of a model in the frame before.
#[derive(Clone, Copy, Debug)]
struct Known {
	mesh: AssetId,
	levels: Levels,
	size: f32,
	frame: u64,
}

/// The levels the models had, by view.
#[derive(Default)]
pub struct LodMemory {
	known: HashMap<(ViewKey, Entity), Known>,
	frame: u64,
	/// The part of the way from one level to the next that a frame makes; 1:
	/// all.
	step: f32,
}

impl LodMemory {
	/// A frame begins, `delta` seconds after the last one. A change of the
	/// level takes `fade` seconds.
	pub fn begin(&mut self, delta: f32, fade: f32) {
		self.frame += 1;
		// Where the time stands still, no model may stay between two levels.
		self.step = if delta > 0.0 && fade > 0.0 { delta / fade } else { 1.0 };
	}

	/// What no view drew in this frame is forgotten.
	pub fn end(&mut self) {
		let frame = self.frame;
		self.known.retain(|_, known| known.frame == frame);
	}

	/// The levels the view `key` drew of the model of `entity`.
	pub fn get(&self, key: ViewKey, entity: Entity) -> Option<Levels> {
		self.known.get(&(key, entity)).map(|known| known.levels)
	}

	/// The levels to draw of `mesh`. The size is that of the model at rest, so
	/// a move of its arms does not change it.
	pub fn levels(
		&mut self,
		key: ViewKey,
		eye: Eye,
		of: (Entity, AssetId),
		mesh: &GpuMesh,
		stands: Standing,
	) -> Levels {
		if !mesh.has_levels() {
			return Levels::default();
		}
		let size = eye.size(mesh.bounds, stands);
		self.next((key, of.0), of.1, &mesh.lod_sizes, size)
	}

	fn next(&mut self, key: (ViewKey, Entity), mesh: AssetId, sizes: &[f32], size: f32) -> Levels {
		let last = self.known.get(&key).filter(|known| {
			// After a cut of the camera nothing of the old picture is left to
			// go over from.
			known.mesh == mesh && known.frame + 1 == self.frame && is_near(known.size, size)
		});
		let levels = last.map_or_else(
			|| Levels {
				now: level_at(sizes, size),
				before: None,
			},
			|last| after(last.levels, sizes, size, self.step),
		);
		self.known.insert(
			key,
			Known {
				mesh,
				levels,
				size,
				frame: self.frame,
			},
		);
		levels
	}
}

/// Whether a model can have grown from one size to the other in a frame.
fn is_near(a: f32, b: f32) -> bool {
	const MOST: f32 = 1.5;
	a.is_infinite() == b.is_infinite() && (a.is_infinite() || a < b * MOST && b < a * MOST)
}

/// The levels of the frame after one with `last`.
fn after(last: Levels, sizes: &[f32], size: f32, step: f32) -> Levels {
	let wanted = wanted(sizes, size, last.now);
	let Some((before, share)) = last.before else {
		return if wanted == last.now {
			last
		} else {
			gone(wanted, last.now, step)
		};
	};
	if wanted == before {
		// It turns back.
		gone(before, last.now, 1.0 - share + step)
	} else {
		// Another one has to wait until this is done.
		gone(last.now, before, share + step)
	}
}

fn gone(now: u8, before: u8, share: f32) -> Levels {
	Levels {
		now,
		before: (share < 1.0).then_some((before, share)),
	}
}

/// The level of a model of `size` that is at the level `now`. It has to be a
/// bit over the border to leave it, or it would go to and fro on it.
fn wanted(sizes: &[f32], size: f32, now: u8) -> u8 {
	const EDGE: f32 = 1.05;
	let level = level_at(sizes, size);
	if level > now {
		level_at(sizes, size * EDGE).max(now)
	} else {
		level_at(sizes, size / EDGE).min(now)
	}
}

/// The level of a model that covers `size` of the height of the view.
fn level_at(sizes: &[f32], size: f32) -> u8 {
	let level = sizes.iter().take_while(|begins| size < **begins).count();
	u8::try_from(level).unwrap_or(u8::MAX - 1)
}

#[cfg(test)]
mod tests {
	use glam::Mat3;

	use super::*;

	#[test]
	fn a_smaller_model_is_at_a_later_level() {
		let sizes = [0.5, 0.2, 0.1];
		let levels = [f32::INFINITY, 0.6, 0.5, 0.4, 0.15, 0.01].map(|size| level_at(&sizes, size));
		assert_eq!(levels, [0, 0, 0, 1, 2, 3]);
		assert_eq!(level_at(&sizes, f32::NAN), 0, "what has no size is drawn whole");
	}

	const SIZES: [f32; 2] = [0.5, 0.2];

	#[test]
	fn a_model_goes_over_to_the_next_level_in_a_while() {
		let mut memory = LodMemory::default();
		let key = (ViewKey(1), Entity::PLACEHOLDER);
		let mesh = AssetId::from_bytes([1; 16]);
		let mut frame = |size: f32, delta: f32| {
			memory.begin(delta, 0.4);
			let levels = memory.next(key, mesh, &SIZES, size);
			memory.end();
			(
				levels.now,
				levels.before.map(|(before, share)| (before, (share * 100.0).round())),
			)
		};
		// The first time at once.
		assert_eq!(frame(0.6, 0.1), (0, None));
		// Not on the border, but behind it.
		assert_eq!(frame(0.49, 0.1), (0, None));
		assert_eq!(frame(0.45, 0.1), (1, Some((0, 25.0))));
		assert_eq!(frame(0.45, 0.1), (1, Some((0, 50.0))));
		// And back again.
		assert_eq!(frame(0.6, 0.1), (0, Some((1, 75.0))));
		assert_eq!(frame(0.6, 0.1), (0, None));
		// The time stands still.
		assert_eq!(frame(0.45, 0.1), (1, Some((0, 25.0))));
		assert_eq!(frame(0.45, 0.0), (1, None));
		// A cut of the camera.
		assert_eq!(frame(0.1, 0.1), (2, None));
		assert_eq!(frame(f32::INFINITY, 0.1), (0, None));
	}

	#[test]
	fn two_levels_share_the_pixels() {
		let levels = Levels {
			now: 1,
			before: Some((0, 0.25)),
		};
		let fade = |of: &[u8]| levels.fade_of(|level| of.contains(&level));
		assert_eq!(fade(&[1]), Some((Fade::Coming, 0.25)));
		assert_eq!(fade(&[0]), Some((Fade::Going, -0.25)));
		assert_eq!(fade(&[0, 1]), Some((Fade::Whole, 0.0)), "a part both have");
		assert_eq!(fade(&[2]), None);
		assert_eq!(Levels::default().fade_of(|level| level == 0), Some((Fade::Whole, 0.0)));
	}

	#[test]
	fn the_size_is_a_share_of_the_height_of_the_view() {
		let bounds = ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
		let at = |z: f64| Standing {
			position: DVec3::new(0.0, 0.0, z),
			linear: Mat3::IDENTITY,
		};
		// 90 degrees: at 10 m the view is 20 m high.
		let mut eye = Eye {
			position: DVec3::ZERO,
			scale: 1.0,
			perspective: true,
		};
		assert!((eye.size(bounds, at(-10.0)) - 0.1).abs() < 1e-6);
		assert!(eye.size(bounds, at(-0.5)).is_infinite());
		// Flat: 8 m high, however far away.
		eye.perspective = false;
		eye.scale = 0.25;
		assert!((eye.size(bounds, at(-10.0)) - 0.25).abs() < 1e-6);
		assert!((eye.size(bounds, at(-900.0)) - 0.25).abs() < 1e-6);
	}
}
