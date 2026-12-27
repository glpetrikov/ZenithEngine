//! What is put on an entity with a `Model` to make it move: [`Animator`] and
//! [`Ik`]. They are saved; [`crate::AnimatorState`] and [`crate::Skeleton`],
//! which the systems add, are not.

use std::collections::BTreeMap;

use bevy_ecs::component::Component;
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use zenith_renderer::assets::AssetId;

use crate::{
	curves::UserTrack,
	mask::MaskJoint,
	motion::{ClipRef, Motion},
};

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
	/// The states it goes through ([`crate::AnimatorGraph`], a
	/// `.zenithanimator` file). They come first, `layers` over them.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub graph: Option<AssetId>,
	pub layers: Vec<Layer>,
	/// What is told when a clip gets to a moment ([`crate::AnimationEvents`]).
	pub events: Vec<ClipEvent>,
	/// Values of their own the clips have, besides their joints.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub tracks: Vec<UserTrack>,
	/// The numbers the motions follow, by name; one that is not here is 0.
	pub parameters: BTreeMap<String, f32>,
	/// The joints of the left ankle and of the right one. `None`: they are
	/// found by their names.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub feet: Option<[String; 2]>,
}

impl Default for Animator {
	fn default() -> Self {
		Self {
			playing: true,
			speed: 1.0,
			root_motion: false,
			graph: None,
			layers: Vec::new(),
			events: Vec::new(),
			tracks: Vec::new(),
			parameters: BTreeMap::new(),
			feet: None,
		}
	}
}

impl Animator {
	/// Plays `clip` over and over.
	pub fn new(clip: impl Into<String>) -> Self {
		Self {
			layers: vec![Layer::new(clip)],
			..Self::default()
		}
	}

	/// Goes through the states of `graph`.
	pub fn with_graph(graph: AssetId) -> Self {
		Self {
			graph: Some(graph),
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
			layer.motion = None;
		}
	}

	/// Puts the trigger `name` of the graph on; the transition that waits for
	/// it takes it off.
	pub fn trigger(&mut self, name: &str) {
		self.set(name, 1.0);
	}

	/// The parameter `name`, as it was set.
	pub fn get(&self, name: &str) -> f32 {
		self.parameters.get(name).copied().unwrap_or(0.0)
	}

	pub fn set(&mut self, name: &str, value: f32) {
		if let Some(known) = self.parameters.get_mut(name) {
			*known = value;
		} else {
			self.parameters.insert(name.to_string(), value);
		}
	}
}

/// A clip of an [`Animator`], and how it is mixed with those under it.
#[allow(clippy::struct_excessive_bools)] // switches that do not hang together
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Layer {
	/// The name of the clip. Empty: nothing, the layer fades out.
	pub clip: String,
	/// The model the clip is in, if it is not that of the entity. Its joints
	/// and morph targets are matched by name.
	pub source: Option<AssetId>,
	/// Which joint of that model is which of this one, if the two are not the
	/// same skeleton ([`crate::Retarget`]).
	#[serde(skip_serializing_if = "Option::is_none")]
	pub retarget: Option<AssetId>,
	/// Clips that are mixed by parameters, instead of `clip`.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub motion: Option<Motion>,
	/// 0 to 1.
	pub weight: f32,
	/// How long it takes to go over to another `weight`, in seconds. 0 is for a
	/// game that moves the weight itself.
	pub weight_fade: f32,
	pub speed: f32,
	/// `false`: it stops at its last pose.
	pub looping: bool,
	/// The clip is not a pose but a difference: how it goes away from its first
	/// pose is added to what is under it (a breath, a hit, a lean).
	pub additive: bool,
	/// The joints it moves, each with all that hangs on it. Empty: all.
	pub mask: Vec<MaskJoint>,
	/// The turns of the joints in the mask are those of the clip in the space
	/// of the model, not relative to the joints under them: a chest that aims
	/// does not swing with the hips that walk.
	pub model_space: bool,
	/// How long it takes to go over to another clip, in seconds.
	pub fade: f32,
	/// The parameter that says how fast the body goes, in meters a second: the
	/// clip is played as fast as its steps need to be for that.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub match_speed: Option<String>,
	/// The parameter that says how far the body still has to turn, in degrees
	/// to the left ([`parameter::TURN`](crate::parameter::TURN)): the turn of the
	/// clip is made larger or smaller, so that it ends there.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub match_turn: Option<String>,
	/// Another clip starts as far as the one before it was, not at its start: a
	/// run goes on with the foot the walk had down.
	pub in_step: bool,
}

impl Default for Layer {
	fn default() -> Self {
		Self {
			clip: String::new(),
			source: None,
			retarget: None,
			motion: None,
			weight: 1.0,
			weight_fade: 0.2,
			speed: 1.0,
			looping: true,
			additive: false,
			mask: Vec::new(),
			model_space: false,
			fade: 0.2,
			match_speed: None,
			match_turn: None,
			in_step: false,
		}
	}
}

impl Layer {
	/// Plays `clip` over and over.
	pub fn new(clip: impl Into<String>) -> Self {
		Self {
			clip: clip.into(),
			..Self::default()
		}
	}

	/// What it plays.
	pub fn plays(&self) -> Motion {
		self.motion.clone().unwrap_or_else(|| {
			Motion::Clip(ClipRef {
				clip: self.clip.clone(),
				source: self.source,
				retarget: self.retarget,
				..ClipRef::default()
			})
		})
	}

	/// Whether [`plays`](Self::plays) is `motion`.
	pub fn is_playing(&self, motion: &Motion) -> bool {
		match (&self.motion, motion) {
			(Some(own), motion) => own == motion,
			(None, Motion::Clip(clip)) => {
				clip.clip == self.clip
					&& ((clip.source, clip.retarget) == (self.source, self.retarget) || clip.clip.is_empty())
					&& clip.is_plain()
			}
			(None, _) => false,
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
	/// The user track that is multiplied with `weight`: the clip says when the
	/// hand holds on.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub weight_track: Option<String>,
	/// How long it takes to go over to another weight, in seconds, and to let
	/// go of a target that is not there any more.
	#[serde(default)]
	pub fade: f32,
}

const fn one() -> f32 {
	1.0
}

impl Goal {
	/// The body turns to `target`, so that `joint` (the head, or the chest with
	/// a weapon) faces it: `chain` are the joints that turn, each with its
	/// share.
	pub fn aim<'a>(joint: impl Into<String>, chain: impl IntoIterator<Item = (&'a str, f32)>, target: Target) -> Self {
		Self {
			joint: joint.into(),
			kind: GoalKind::Aim(Aim {
				chain: chain
					.into_iter()
					.map(|(joint, share)| ChainJoint {
						joint: joint.into(),
						share,
					})
					.collect(),
				..Aim::default()
			}),
			target,
			weight: 1.0,
			weight_track: None,
			fade: 0.3,
		}
	}
}

/// What a joint does for its [`Goal`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
	/// It turns to the target with a chain of joints under it, no further than
	/// a body can and not at once.
	Aim(Aim),
}

/// How the body turns to a target ([`GoalKind::Aim`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Aim {
	/// The joints that turn, from the hips up: spine, neck, head. Empty: the
	/// joint of the goal alone.
	pub chain: Vec<ChainJoint>,
	/// Where the joint of the goal faces when the model is at rest, in the
	/// space of the model.
	pub facing: [f32; 3],
	/// How far it turns to a side and up or down, in degrees from `facing`. A
	/// target further away is looked at as far as it goes.
	pub yaw: f32,
	pub pitch: f32,
	/// In how many seconds it gets to a target that jumps.
	pub time: f32,
}

impl Default for Aim {
	fn default() -> Self {
		Self {
			chain: Vec::new(),
			facing: [0.0, 0.0, 1.0],
			yaw: 90.0,
			pitch: 60.0,
			time: 0.3,
		}
	}
}

/// A joint of an [`Aim`], and which part of the turn it does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ChainJoint {
	pub joint: String,
	/// Next to those of the other joints: 1, 1 and 2 are a quarter, a quarter
	/// and a half.
	#[serde(default = "one")]
	pub share: f32,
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
	/// A place at another joint of the same body, along its axes, in meters:
	/// the left hand on the gun that the right one holds.
	#[serde(rename_all = "PascalCase")]
	Joint {
		joint: String,
		#[serde(default)]
		offset: Vec3,
	},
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
	fn a_layer_knows_what_it_plays() {
		let mut layer = Layer::new("Walk");
		assert!(layer.is_playing(&layer.plays()));
		assert!(!layer.is_playing(&"Run".into()));
		let clip = ClipRef {
			from: Some("Idle".into()),
			..ClipRef::from("Walk")
		};
		assert!(!layer.is_playing(&Motion::Clip(clip.clone())));
		layer.motion = Some(Motion::Clip(clip));
		assert!(layer.is_playing(&layer.plays()));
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
					weight_track: None,
					fade: 0.0,
				},
				Goal {
					joint: "Head".into(),
					kind: GoalKind::Look {
						forward: [0.0, 0.0, 1.0],
						up: [0.0, 1.0, 0.0],
					},
					target: Target::Place(DVec3::new(1.0, 2.0, 3.0)),
					weight: 1.0,
					weight_track: None,
					fade: 0.0,
				},
				Goal::aim("Head", [("Spine", 1.0), ("Head", 2.0)], Target::Named("Ball".into())),
			],
		};
		assert_eq!(serde_json::from_str::<Ik>(&serde_json::to_string(&ik)?)?, ik);
		// What was saved before a goal had a fade.
		let old = r#"{ "Goals": [{ "Joint": "Head", "Target": { "Named": "Ball" },
			"Kind": { "Look": { "Forward": [0, 0, 1], "Up": [0, 1, 0] } } }] }"#;
		assert!(serde_json::from_str::<Ik>(old)?.goals[0].fade <= 0.0);
		Ok(())
	}
}
