//! What is far away is animated with less work: its pose is made anew only
//! every few frames, and its small joints stay as they are at rest.
//!
//! The time of the clips goes on in every frame, and so do the way of the
//! entity and the events: a game does not see how far away the camera is.

use bevy_ecs::{change_detection::Res, entity::Entity, resource::Resource, system::Query};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use zenith_renderer::{
	extract::ExtractedViews,
	places::{Place, Placed, Places},
};

use crate::player::{AnimationClock, AnimatorState};

/// How much work is done for the bodies that are small on the screen.
#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AnimationLod {
	/// From the largest to the smallest. The last one a body is small enough
	/// for counts; none: all of it is done.
	pub levels: Vec<Detail>,
	/// A joint is small if it and all that hangs on it are no further than this
	/// from the joint above it, in meters: fingers, the jaw, helpers of a skin.
	/// The head and the feet never are.
	pub small_joint: f32,
}

/// What is done for a body that is smaller than some size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Detail {
	/// The body covers less than this share of the height of the picture.
	pub below: f32,
	/// Its pose is made anew every so many frames. Not all bodies in the same
	/// one.
	pub every: u32,
	/// Its small joints are moved.
	pub small_joints: bool,
	/// Its goals ([`crate::Ik`]) are met and its feet are put on the ground.
	pub ik: bool,
}

impl Default for Detail {
	fn default() -> Self {
		Self {
			below: 0.0,
			every: 1,
			small_joints: true,
			ik: true,
		}
	}
}

impl Default for AnimationLod {
	fn default() -> Self {
		let level = |below, every, ik| Detail {
			below,
			every,
			small_joints: false,
			ik,
		};
		Self {
			// In a picture of 1080 lines: 160, 90, 45 and 20 of them.
			levels: vec![
				level(0.15, 1, true),
				level(0.08, 2, true),
				level(0.04, 4, true),
				level(0.02, 8, false),
			],
			small_joint: 0.17,
		}
	}
}

impl AnimationLod {
	/// All of it is done for each body, however small.
	pub const fn off() -> Self {
		Self {
			levels: Vec::new(),
			small_joint: 0.0,
		}
	}

	/// What is done for a body of `size`.
	fn detail(&self, size: f32) -> Detail {
		let level = self.levels.iter().rev().find(|level| size < level.below);
		level.copied().unwrap_or_default()
	}
}

/// What is done for a body in this frame.
#[derive(Clone, Copy, Debug)]
pub struct Work {
	pub detail: Detail,
	/// The share of the height of the picture it was given `detail` for.
	size: f32,
	/// Its pose is made anew in this frame.
	pub due: bool,
	/// The clips went on since its pose was made.
	pub behind: bool,
	/// How long ago the pose was made, in seconds.
	pub waited: f32,
}

impl Default for Work {
	fn default() -> Self {
		Self {
			detail: Detail::default(),
			size: f32::INFINITY,
			due: true,
			behind: false,
			waited: 0.0,
		}
	}
}

/// An eye that looks at the bodies.
struct Eye {
	position: DVec3,
	/// The y scale of the projection.
	scale: f32,
	perspective: bool,
}

/// The share of the height of the picture of `eye` that a ball of `radius`
/// around `center` covers.
#[allow(clippy::cast_possible_truncation)] // meters
fn share(eye: &Eye, center: DVec3, radius: f32) -> f32 {
	if !eye.perspective {
		return radius * eye.scale;
	}
	let distance = center.distance(eye.position) as f32;
	if distance > radius {
		radius * eye.scale / distance
	} else {
		f32::INFINITY
	}
}

/// The middle of a body and how far it reaches, in the world.
#[allow(clippy::cast_possible_truncation)] // a scale
fn ball(place: &Place, (center, radius): (Vec3, f32)) -> (DVec3, f32) {
	let linear = place.linear;
	let scale = [linear.x_axis, linear.y_axis, linear.z_axis]
		.into_iter()
		.map(DVec3::length)
		.fold(0.0, f64::max);
	(place.position + linear * center.as_dvec3(), radius * scale as f32)
}

/// Looks how large each body is for the camera that sees it best (where the
/// cameras were in the frame before).
#[allow(clippy::needless_pass_by_value)] // a system
pub fn measure(
	lod: Option<Res<AnimationLod>>,
	views: Option<Res<ExtractedViews>>,
	clock: Res<AnimationClock>,
	places: Places,
	mut animated: Query<(Entity, &mut AnimatorState, Placed)>,
) {
	/// It has to be so much larger or smaller for another detail, or a body on
	/// the border would go to and fro.
	const EDGE: f32 = 1.1;
	let eyes: Vec<Eye> = views
		.iter()
		.flat_map(|views| &views.0)
		.map(|view| {
			let projection = view.projection.reversed_matrix((1, 1));
			Eye {
				position: view.position,
				scale: projection.y_axis.y,
				perspective: projection.w_axis.w == 0.0,
			}
		})
		.collect();
	let lod = lod.as_deref().filter(|lod| !lod.levels.is_empty() && !eyes.is_empty());
	for (entity, mut state, placed) in &mut animated {
		let ball_of = state.ball();
		let work = &mut state.work;
		if let (Some(lod), Some(ball_of)) = (lod, ball_of) {
			let (center, radius) = ball(&places.of(placed), ball_of);
			let size = eyes.iter().map(|eye| share(eye, center, radius)).fold(0.0, f32::max);
			let far_enough = size > work.size * EDGE || size * EDGE < work.size;
			let detail = lod.detail(size);
			if detail != work.detail && far_enough || work.size.is_infinite() {
				(work.size, work.detail) = (size, detail);
			}
		} else {
			(work.size, work.detail) = (f32::INFINITY, Detail::default());
		}
		// Those that wait do not all go on in the same frame.
		let every = work.detail.every.max(1);
		work.due = clock.frame().wrapping_add(entity.index_u32()).is_multiple_of(every);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_smaller_a_body_is_the_less_is_done() {
		let lod = AnimationLod::default();
		let every = |size| lod.detail(size).every;
		assert_eq!(
			[f32::INFINITY, 0.5, 0.1, 0.05, 0.03, 0.001].map(every),
			[1, 1, 1, 2, 4, 8]
		);
		assert!(lod.detail(0.5).small_joints && !lod.detail(0.1).small_joints);
		assert_eq!(AnimationLod::off().detail(0.001), Detail::default());
	}

	#[test]
	fn a_body_is_as_large_as_it_looks() {
		let mut eye = Eye {
			position: DVec3::Z * 10.0,
			scale: 2.0,
			perspective: true,
		};
		assert!((share(&eye, DVec3::ZERO, 1.0) - 0.2).abs() < 1e-6);
		assert!(share(&eye, DVec3::Z * 9.5, 1.0).is_infinite());
		eye.perspective = false;
		assert!((share(&eye, DVec3::Z * 900.0, 0.25) - 0.5).abs() < 1e-6);
	}
}
