//! Which joints a layer moves, and how much of each.

use serde::{Deserialize, Serialize};
use zenith_renderer::assets::import::rig::Rig;

/// A joint of a mask, with all that hangs on it.
///
/// In a file the name alone will do: `["Spine", { "joint": "Head", "weight": 0
/// }]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "MaskJointText")]
pub struct MaskJoint {
	pub joint: String,
	/// How much of it the layer moves, 0 to 1. 0 takes it out of a joint above
	/// it that is in the mask.
	pub weight: f32,
	/// Over how many joints the weight grows to all of `weight`, down from
	/// `joint`. 1: `joint` has it at once. With more the border is soft: a
	/// waist bends over the whole spine, not in one joint of it.
	pub over: u8,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaskJointText {
	Name(String),
	Full {
		joint: String,
		#[serde(default = "one")]
		weight: f32,
		#[serde(default = "one_joint")]
		over: u8,
	},
}

const fn one() -> f32 {
	1.0
}

const fn one_joint() -> u8 {
	1
}

impl From<MaskJointText> for MaskJoint {
	fn from(text: MaskJointText) -> Self {
		match text {
			MaskJointText::Name(joint) => joint.into(),
			MaskJointText::Full { joint, weight, over } => Self { joint, weight, over },
		}
	}
}

impl<T: Into<String>> From<T> for MaskJoint {
	fn from(joint: T) -> Self {
		Self {
			joint: joint.into(),
			weight: 1.0,
			over: 1,
		}
	}
}

impl MaskJoint {
	/// `joint`, with the weight growing over `over` joints.
	#[must_use]
	pub fn soft(joint: impl Into<String>, over: u8) -> Self {
		Self {
			over,
			..joint.into().into()
		}
	}

	/// `joint` and what hangs on it is not in the mask.
	#[must_use]
	pub fn without(joint: impl Into<String>) -> Self {
		Self {
			weight: 0.0,
			..joint.into().into()
		}
	}
}

/// The weight of each joint of `rig` for `mask`; nothing for all of them.
///
/// A joint takes what the nearest joint of the mask above it says. A soft one
/// starts from what is there above it.
pub fn weights(rig: &Rig, mask: &[MaskJoint]) -> Vec<f32> {
	/// From one weight to another, over a number of joints.
	#[derive(Clone, Copy)]
	struct Ramp {
		from: f32,
		to: f32,
		over: f32,
		at: f32,
	}

	impl Ramp {
		fn weight(self) -> f32 {
			(self.to - self.from).mul_add((self.at / self.over).min(1.0), self.from)
		}
	}

	if mask.is_empty() {
		return Vec::new();
	}
	let mut ramps: Vec<Ramp> = Vec::with_capacity(rig.joints.len());
	for joint in &rig.joints {
		let above = joint.parent.and_then(|parent| ramps.get(parent)).copied();
		let of = mask.iter().rev().find(|of| of.joint == joint.name);
		ramps.push(match (of, above) {
			(Some(of), above) => Ramp {
				from: above.map_or(0.0, Ramp::weight),
				to: of.weight.clamp(0.0, 1.0),
				over: f32::from(of.over.max(1)),
				at: 1.0,
			},
			(None, Some(above)) => Ramp {
				at: above.at + 1.0,
				..above
			},
			(None, None) => Ramp {
				from: 0.0,
				to: 0.0,
				over: 1.0,
				at: 1.0,
			},
		});
	}
	ramps.into_iter().map(Ramp::weight).collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::person;

	fn weight(mask: &[MaskJoint], joint: &str) -> f32 {
		let rig = person::rig();
		let weights = weights(&rig, mask);
		rig.joints
			.iter()
			.position(|of| of.name == joint)
			.map_or(f32::NAN, |at| weights[at])
	}

	fn is(mask: &[MaskJoint], joints: &[(&str, f32)]) {
		for (joint, expected) in joints {
			let got = weight(mask, joint);
			assert!((got - expected).abs() < 1e-6, "{joint}: {got}, not {expected}");
		}
	}

	#[test]
	fn a_joint_brings_what_hangs_on_it() {
		is(
			&["Spine".into()],
			&[
				("Hips", 0.0),
				("LeftFoot", 0.0),
				("Spine", 1.0),
				("Head", 1.0),
				("RightHand", 1.0),
			],
		);
	}

	#[test]
	fn a_soft_border_grows_along_the_spine() {
		is(
			&[MaskJoint::soft("Spine", 4)],
			&[
				("Hips", 0.0),
				("Spine", 0.25),
				("Spine1", 0.5),
				("Spine2", 0.75),
				("Neck", 1.0),
				("LeftShoulder", 1.0),
				("LeftHand", 1.0),
				("LeftUpLeg", 0.0),
			],
		);
	}

	#[test]
	fn a_part_can_be_taken_out_again() {
		is(
			&["Spine".into(), MaskJoint::without("Neck")],
			&[("Spine2", 1.0), ("Neck", 0.0), ("Head", 0.0), ("LeftHand", 1.0)],
		);
		is(
			&[
				"Spine".into(),
				MaskJoint {
					joint: "LeftArm".into(),
					weight: 0.5,
					over: 2,
				},
			],
			&[
				("LeftShoulder", 1.0),
				("LeftArm", 0.75),
				("LeftForeArm", 0.5),
				("LeftHand", 0.5),
			],
		);
	}

	#[test]
	fn a_name_is_enough_in_a_file() -> Result<(), serde_json::Error> {
		let mask: Vec<MaskJoint> =
			serde_json::from_str(r#"["Spine", { "joint": "Head", "weight": 0 }, { "joint": "Neck", "over": 3 }]"#)?;
		assert_eq!(
			mask,
			["Spine".into(), MaskJoint::without("Head"), MaskJoint::soft("Neck", 3)]
		);
		let text = serde_json::to_string(&mask)?;
		assert_eq!(serde_json::from_str::<Vec<MaskJoint>>(&text)?, mask);
		Ok(())
	}
}
