//! Values of its own a clip has besides its joints: how much a hand holds on,
//! how hard a foot comes down, when a trail is on.

use glam::Vec4;
use serde::{Deserialize, Serialize};
use zenith_error::ZResult;

use crate::ozz::Curve;

/// The value of a [`UserTrack`] at a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TrackValue {
	One(f32),
	/// Up to four numbers.
	Many(Vec<f32>),
}

impl TrackValue {
	pub fn numbers(&self) -> &[f32] {
		match self {
			Self::One(value) => std::slice::from_ref(value),
			Self::Many(values) => values,
		}
	}
}

/// Values along a clip.
///
/// While the clip plays, [`AnimatorState::track`] gives the value, mixed as the
/// poses are; a clip without the track has zeros. A goal or the feet can take
/// their weight from it.
///
/// [`AnimatorState::track`]: crate::AnimatorState::track
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserTrack {
	pub clip: String,
	pub name: String,
	/// `[time in seconds, value]`, one after the other. A value is a number, or
	/// a list of up to four.
	pub keys: Vec<(f32, TrackValue)>,
	/// A value stays until the next key, instead of going over to it.
	#[serde(default, skip_serializing_if = "is_off")]
	pub step: bool,
	/// The four numbers are a rotation (a quaternion, `x y z w`).
	#[serde(default, skip_serializing_if = "is_off")]
	pub rotation: bool,
	/// It is told ([`crate::AnimationEvents`]) when the value gets over this
	/// and when it gets back. For tracks of one number.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub above: Option<f32>,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde asks for it
const fn is_off(value: &bool) -> bool {
	!*value
}

impl UserTrack {
	/// What is wrong with it.
	pub fn problem(&self) -> Option<String> {
		let size = self.keys.first().map_or(0, |(_, value)| value.numbers().len());
		let numbers = self
			.keys
			.iter()
			.flat_map(|(time, value)| value.numbers().iter().chain([time]));
		let problem = if self.keys.is_empty() {
			"it has no keys"
		} else if !(1..=4).contains(&size) || self.keys.iter().any(|(_, value)| value.numbers().len() != size) {
			"its values have to be 1 to 4 numbers, as many in each key"
		} else if !numbers.copied().all(f32::is_finite) {
			"not all in it are numbers"
		} else if !self.keys.is_sorted_by(|(a, _), (b, _)| a < b) || self.keys[0].0 < 0.0 {
			"its keys have to be one after the other"
		} else if self.rotation && size != 4 {
			"a rotation has 4 numbers"
		} else if self.above.is_some() && size != 1 {
			"only a track of one number can be `above` something"
		} else {
			return None;
		};
		Some(format!(
			"the track {:?} of the clip {:?}: {problem}",
			self.name, self.clip
		))
	}
}

/// A [`UserTrack`] of a clip that is played.
pub struct PartCurve {
	pub name: String,
	pub above: Option<f32>,
	rotation: bool,
	curve: Curve,
}

impl PartCurve {
	/// `track` for a clip that takes `duration` seconds.
	pub fn new(track: &UserTrack, duration: f32) -> ZResult<Self> {
		Ok(Self {
			name: track.name.clone(),
			above: track.above,
			rotation: track.rotation,
			curve: Curve::new(track, duration)?,
		})
	}

	/// The value at `ratio` of the clip.
	pub fn at(&self, ratio: f32) -> Vec4 {
		self.curve.sample(ratio)
	}

	/// Whether it went over what it is `above` (`true`) or back, each time from
	/// `from` to `to`, in lengths of the clip.
	pub fn edges(&self, from: f32, to: f32) -> Vec<bool> {
		self.above
			.map_or_else(Vec::new, |above| self.curve.edges(from, to, above))
	}

	/// `weight` of `value` more in `sum`.
	pub fn add(&self, sum: Vec4, value: Vec4, weight: f32) -> Vec4 {
		// Two quaternions can say the same turn.
		let side = if self.rotation && sum.dot(value) < 0.0 {
			-1.0
		} else {
			1.0
		};
		sum + value * (weight * side)
	}

	/// A mix is a rotation again.
	pub fn whole(&self, sum: Vec4) -> Vec4 {
		if self.rotation { sum.normalize_or(Vec4::W) } else { sum }
	}
}
