//! What is put on an entity with a `Model` to make it move: [`Animator`] and
//! [`Ik`]. They are saved; [`crate::AnimatorState`] and [`crate::Skeleton`],
//! which the systems add, are not.

use bevy_ecs::component::Component;
use glam::DVec3;
use serde::{Deserialize, Serialize};
use zenith_renderer::assets::AssetId;

/// Plays the clips of the model of its entity.
///
/// The clips are mixed in layers, from the first up: each covers what is under
/// it as far as its weight and its mask go. To change what is played, change
/// [`Layer::clip`]: the new one fades in.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Animator {
	/// `false`: it stands still where it is.
	pub playing: bool,
	/// How fast the time of all layers goes. Under 0: backwards.
	pub speed: f32,
	/// The walk of a clip moves the entity, not the model away from it: the
	/// way of its first joint that moves over the ground, and its turn about
	/// the vertical. Up and down stays in the clip.
	pub root_motion: bool,
	pub layers: Vec<Layer>,
	/// What is told when a clip gets to a moment ([`crate::AnimationEvents`]).
	pub events: Vec<ClipEvent>,
}

impl Default for Animator {
	fn default() -> Self {
		Self {
			playing: true,
			speed: 1.0,
			root_motion: false,
			layers: Vec::new(),
			events: Vec::new(),
		}
	}
}

impl Animator {
	/// Plays `clip` over and over.
	pub fn new(clip: impl Into<String>) -> Self {
		Self {
			layers: vec![Layer {
				clip: clip.into(),
				..Layer::default()
			}],
			..Self::default()
		}
	}

	/// Goes over to `clip` on the first layer.
	pub fn play(&mut self, clip: impl Into<String>) {
		if self.layers.is_empty() {
			self.layers.push(Layer::default());
		}
		if let Some(layer) = self.layers.first_mut() {
			layer.clip = clip.into();
		}
	}
}

/// A clip of an [`Animator`], and how it is mixed with those under it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Layer {
	/// The name of the clip. Empty: nothing, the layer fades out.
	pub clip: String,
	/// The model the clip is in, if it is not that of the entity. Its joints
	/// and morph targets are matched by name.
	pub source: Option<AssetId>,
	/// 0 to 1.
	pub weight: f32,
	pub speed: f32,
	/// `false`: it stops at its last pose.
	pub looping: bool,
	/// The clip is not a pose but a difference: how it goes away from its first
	/// pose is added to what is under it (a breath, a hit, a lean).
	pub additive: bool,
	/// The joints it moves, each with all that hangs on it. Empty: all.
	pub mask: Vec<String>,
	/// How long it takes to go over to another clip, in seconds.
	pub fade: f32,
}

impl Default for Layer {
	fn default() -> Self {
		Self {
			clip: String::new(),
			source: None,
			weight: 1.0,
			speed: 1.0,
			looping: true,
			additive: false,
			mask: Vec::new(),
			fade: 0.2,
		}
	}
}

/// A moment of a clip that something waits for: a foot on the ground, a hand
/// that lets go.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ClipEvent {
	pub clip: String,
	/// In seconds from its start.
	pub time: f32,
	pub name: String,
}

/// Bends the pose of the clips to the world: hands and feet reach for places,
/// a head looks at something. The goals are met one after the other.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Ik {
	pub goals: Vec<Goal>,
}

/// One goal of an [`Ik`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Goal {
	/// The joint that gets there (a hand, a foot) or that looks (a head).
	pub joint: String,
	pub kind: GoalKind,
	pub target: Target,
	/// 0: as in the clip, 1: all the way.
	#[serde(default = "one")]
	pub weight: f32,
}

const fn one() -> f32 {
	1.0
}

/// What a joint does for its [`Goal`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GoalKind {
	/// It is brought to the target by the two joints above it.
	#[serde(rename_all = "PascalCase")]
	Reach {
		/// Where the joint in the middle (an elbow, a knee) points, in the
		/// space of the model.
		pole: [f32; 3],
		/// 0 to 1: from which part of its length on the limb is slowed down, so
		/// it does not snap straight. 1 is off.
		soften: f32,
	},
	/// It turns to the target.
	#[serde(rename_all = "PascalCase")]
	Look {
		/// Where it looks and what is up, in its own space.
		forward: [f32; 3],
		up: [f32; 3],
	},
}

/// Where a [`Goal`] is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Target {
	/// A place in the world.
	Place(DVec3),
	/// The entity with this `Name` (the first one, if there are more). While
	/// there is none, the pose is that of the clips.
	Named(String),
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn what_is_not_said_is_as_usual() -> Result<(), serde_json::Error> {
		let animator: Animator = serde_json::from_str(r#"{ "Layers": [{ "Clip": "Walk" }] }"#)?;
		assert_eq!(animator, Animator::new("Walk"));
		assert_eq!(
			serde_json::from_str::<Animator>(&serde_json::to_string(&animator)?)?,
			animator
		);
		Ok(())
	}

	#[test]
	fn goals_are_saved_and_loaded() -> Result<(), serde_json::Error> {
		let ik = Ik {
			goals: vec![
				Goal {
					joint: "Hand".into(),
					kind: GoalKind::Reach {
						pole: [0.0, 0.0, 1.0],
						soften: 0.9,
					},
					target: Target::Named("Door".into()),
					weight: 0.5,
				},
				Goal {
					joint: "Head".into(),
					kind: GoalKind::Look {
						forward: [0.0, 0.0, 1.0],
						up: [0.0, 1.0, 0.0],
					},
					target: Target::Place(DVec3::new(1.0, 2.0, 3.0)),
					weight: 1.0,
				},
			],
		};
		assert_eq!(serde_json::from_str::<Ik>(&serde_json::to_string(&ik)?)?, ik);
		Ok(())
	}
}
