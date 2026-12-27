//! Things that hang on a joint: a sword in a hand, a hat, a rider.

use bevy_ecs::{component::Component, hierarchy::ChildOf, system::Query};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use zenith_components::{IsActive, Transform};

use crate::{
	ik::turn_of,
	player::{Skeleton, active},
};

/// Holds a child of an entity with an [`Animator`](crate::Animator) at one of
/// its joints: its `Transform` follows the joint. Its scale stays its own.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AttachTo {
	pub joint: String,
	/// Where it is from the joint, along the axes of the joint, in meters.
	pub position: Vec3,
	pub rotation: Quat,
}

impl AttachTo {
	pub fn new(joint: impl Into<String>) -> Self {
		Self {
			joint: joint.into(),
			..Self::default()
		}
	}
}

/// What is attached goes where its joint is.
pub fn attach(
	skeletons: Query<&Skeleton>,
	mut attached: Query<(&AttachTo, &ChildOf, &mut Transform, Option<&IsActive>)>,
) {
	for (to, parent, mut transform, is_active) in &mut attached {
		if !active(is_active) {
			continue;
		}
		let joint = skeletons
			.get(parent.parent())
			.ok()
			.and_then(|skeleton| skeleton.joint(&to.joint));
		let Some(joint) = joint else {
			continue;
		};
		// A model that was made in centimeters does not make the thing small.
		let turn = turn_of(&joint);
		let position = (joint.w_axis.truncate() + turn * to.position).as_dvec3();
		let orientation = (turn * to.rotation).normalize();
		if position.is_finite() && (transform.position != position || transform.orientation != orientation) {
			transform.position = position;
			transform.orientation = orientation;
		}
	}
}
