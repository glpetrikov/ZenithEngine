//! What a layer plays: a clip, or a mix of clips that follows parameters.

use serde::{Deserialize, Serialize};
use zenith_renderer::assets::AssetId;

/// A clip, and how it is played.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipRef {
	pub clip: String,
	/// The model the clip is in, if it is not that of the entity. Its joints
	/// and morph targets are matched by name.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub source: Option<AssetId>,
	/// Which joint of that model is which of this one ([`crate::Retarget`]), if
	/// the two are not the same skeleton. Without it the joints of the same
	/// name move alike.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub retarget: Option<AssetId>,
	pub speed: f32,
	/// When the feet come down, in seconds from the start of the clip, the
	/// first with the same foot in every clip that is mixed with this one. The
	/// clips are played so that these moments meet. Empty: they are looked for
	/// in the clip, by its feet ([`Animator::feet`](crate::Animator::feet)).
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub steps: Vec<f32>,
	/// For a layer that is added: the clip whose first pose is taken off.
	/// `None`: its own.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub from: Option<String>,
}

impl Default for ClipRef {
	fn default() -> Self {
		Self {
			clip: String::new(),
			source: None,
			retarget: None,
			speed: 1.0,
			steps: Vec::new(),
			from: None,
		}
	}
}

impl ClipRef {
	/// Whether nothing is said but the clip and the model it is in.
	pub const fn is_plain(&self) -> bool {
		self.steps.is_empty() && self.from.is_none() && self.speed.to_bits() == 1.0_f32.to_bits()
	}
}

impl<T: Into<String>> From<T> for ClipRef {
	fn from(clip: T) -> Self {
		Self {
			clip: clip.into(),
			..Self::default()
		}
	}
}

/// A clip of a [`Line`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinePoint {
	/// The value of the parameter at which it is alone.
	pub at: f32,
	#[serde(flatten)]
	pub clip: ClipRef,
}

/// A clip of a [`Plane`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanePoint {
	/// The values of the two parameters at which it is alone.
	pub at: [f32; 2],
	#[serde(flatten)]
	pub clip: ClipRef,
}

/// Clips along one parameter: idle, walk and run by the speed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
	pub parameter: String,
	pub points: Vec<LinePoint>,
	/// In how many seconds the mix follows the parameter most of the way.
	#[serde(default)]
	pub smooth: f32,
}

/// Clips over two parameters: a speed to the side and one forward.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plane {
	pub parameters: [String; 2],
	pub points: Vec<PlanePoint>,
	#[serde(default)]
	pub smooth: f32,
	/// The parameters are a direction and a strength, as a velocity is: between
	/// two directions the clips of both are mixed, whatever the strength.
	/// `false`: they are two things of their own.
	#[serde(default = "yes")]
	pub directional: bool,
}

const fn yes() -> bool {
	true
}

/// What is played.
///
/// In a file a clip is its name (`"Walk"`), or an object with its name and what
/// else is said of it (`{ "clip": "Walk", "speed": 1.2 }`); the others are
/// `{ "line": { … } }` and `{ "plane": { … } }`.
#[derive(Clone, Debug, PartialEq)]
pub enum Motion {
	Clip(ClipRef),
	Line(Line),
	Plane(Plane),
}

impl Serialize for Motion {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		#[derive(Serialize)]
		#[serde(rename_all = "snake_case")]
		enum Mix<'a> {
			Line(&'a Line),
			Plane(&'a Plane),
		}
		match self {
			Self::Clip(clip) if clip.is_plain() && clip.source.is_none() && clip.retarget.is_none() => {
				clip.clip.serialize(serializer)
			}
			Self::Clip(clip) => clip.serialize(serializer),
			Self::Line(line) => Mix::Line(line).serialize(serializer),
			Self::Plane(plane) => Mix::Plane(plane).serialize(serializer),
		}
	}
}

impl<'de> Deserialize<'de> for Motion {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		struct Object {
			line: Option<Line>,
			plane: Option<Plane>,
			#[serde(flatten)]
			clip: ClipRef,
		}

		struct Text;

		impl<'de> serde::de::Visitor<'de> for Text {
			type Value = Motion;

			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("the name of a clip, or an object with a `clip`, a `line` or a `plane`")
			}

			fn visit_str<E: serde::de::Error>(self, clip: &str) -> Result<Motion, E> {
				Ok(clip.into())
			}

			fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Motion, A::Error> {
				let object = Object::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
				Ok(match object {
					Object { line: Some(line), .. } => Motion::Line(line),
					Object { plane: Some(plane), .. } => Motion::Plane(plane),
					Object { clip, .. } => Motion::Clip(clip),
				})
			}
		}

		deserializer.deserialize_any(Text)
	}
}

impl Default for Motion {
	fn default() -> Self {
		Self::Clip(ClipRef::default())
	}
}

impl<T: Into<String>> From<T> for Motion {
	fn from(clip: T) -> Self {
		Self::Clip(clip.into().into())
	}
}

impl Motion {
	/// The clips in it, in the order of [`weights`](Self::weights).
	pub fn clips(&self) -> Vec<&ClipRef> {
		match self {
			Self::Clip(clip) => vec![clip],
			Self::Line(line) => line.points.iter().map(|point| &point.clip).collect(),
			Self::Plane(plane) => plane.points.iter().map(|point| &point.clip).collect(),
		}
	}

	/// The same, to change them.
	pub fn clips_mut(&mut self) -> Vec<&mut ClipRef> {
		match self {
			Self::Clip(clip) => vec![clip],
			Self::Line(line) => line.points.iter_mut().map(|point| &mut point.clip).collect(),
			Self::Plane(plane) => plane.points.iter_mut().map(|point| &mut point.clip).collect(),
		}
	}

	/// The parameters it follows; the second is empty for a line.
	pub fn parameters(&self) -> [&str; 2] {
		match self {
			Self::Clip(_) => ["", ""],
			Self::Line(line) => [&line.parameter, ""],
			Self::Plane(plane) => [&plane.parameters[0], &plane.parameters[1]],
		}
	}

	pub const fn smooth(&self) -> f32 {
		match self {
			Self::Clip(_) => 0.0,
			Self::Line(line) => line.smooth,
			Self::Plane(plane) => plane.smooth,
		}
	}

	/// How much each of its clips has at `value`; the sum is 1.
	pub fn weights(&self, value: [f32; 2]) -> Vec<f32> {
		match self {
			Self::Clip(_) => vec![1.0],
			Self::Line(line) => {
				let places: Vec<f32> = line.points.iter().map(|point| point.at).collect();
				along(&places, value[0])
			}
			Self::Plane(plane) => {
				let places: Vec<glam::Vec2> = plane.points.iter().map(|point| point.at.into()).collect();
				over(&places, value.into(), plane.directional)
			}
		}
	}
}

/// The weights of `places` on a line, in any order, at `value`: the two around
/// it, or the last one past the end.
fn along(places: &[f32], value: f32) -> Vec<f32> {
	let value = if value.is_finite() { value } else { 0.0 };
	let nearest = |side: &dyn Fn(f32) -> bool| {
		places
			.iter()
			.enumerate()
			.filter(|(_, place)| side(**place))
			.min_by(|(_, a), (_, b)| (*a - value).abs().total_cmp(&(*b - value).abs()))
			.map(|(at, _)| at)
	};
	let mut weights = vec![0.0; places.len()];
	match (nearest(&|place| place <= value), nearest(&|place| place > value)) {
		(Some(below), Some(above)) => {
			let part = (value - places[below]) / (places[above] - places[below]);
			weights[below] = 1.0 - part;
			weights[above] = part;
		}
		(Some(only), None) | (None, Some(only)) => weights[only] = 1.0,
		(None, None) => {}
	}
	weights
}

/// How much a turn counts next to a change of the strength.
const TURN: f32 = 2.0;

/// The weights of `places` on a plane at `value`: gradient bands (Rune Skovbo
/// Johansen, "Automated Semi-Procedural Animation", chapter 6). Each place has
/// all of the weight on itself and none on any other, the weights change
/// without a jump, and there is no net of triangles to keep.
fn over(places: &[glam::Vec2], value: glam::Vec2, directional: bool) -> Vec<f32> {
	use glam::Vec2;

	let value = if value.is_finite() { value } else { Vec2::ZERO };
	// From `a` to `b`: the difference of the strength, and the turn.
	let from = |a: Vec2, b: Vec2, strength: f32| {
		if !directional {
			return b - a;
		}
		let turn = if a.length_squared() < 1e-8 || b.length_squared() < 1e-8 {
			0.0
		} else {
			a.angle_to(b)
		};
		Vec2::new((b.length() - a.length()) / strength.max(1e-4), turn * TURN)
	};
	let mut weights: Vec<f32> = places
		.iter()
		.enumerate()
		.map(|(at, place)| {
			places
				.iter()
				.enumerate()
				.filter(|(other, _)| *other != at)
				.map(|(_, other)| {
					let strength = f32::midpoint(place.length(), other.length());
					let to_other = from(*place, *other, strength);
					let to_value = from(*place, value, strength);
					let length = to_other.length_squared();
					if length < 1e-8 {
						return 1.0;
					}
					(1.0 - to_value.dot(to_other) / length).clamp(0.0, 1.0)
				})
				.fold(1.0_f32, f32::min)
		})
		.collect();
	let sum: f32 = weights.iter().sum();
	if sum > 1e-6 {
		for weight in &mut weights {
			*weight /= sum;
		}
	} else if let Some(nearest) = (0..places.len()).min_by(|a, b| {
		places[*a]
			.distance_squared(value)
			.total_cmp(&places[*b].distance_squared(value))
	}) {
		weights[nearest] = 1.0;
	}
	weights
}

#[cfg(test)]
mod tests {
	use glam::Vec2;

	use super::*;

	#[test]
	fn a_line_mixes_the_two_around_the_value() {
		let places = [4.0, 0.0, 1.5];
		let is = |value: f32, expected: [f32; 3]| {
			let got = along(&places, value);
			assert!(
				got.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6),
				"{value}: {got:?}"
			);
		};
		is(0.0, [0.0, 1.0, 0.0]);
		is(0.75, [0.0, 0.5, 0.5]);
		is(1.5, [0.0, 0.0, 1.0]);
		is(9.0, [1.0, 0.0, 0.0]);
		is(-1.0, [0.0, 1.0, 0.0]);
		is(f32::NAN, [0.0, 1.0, 0.0]);
	}

	/// Standing, and walking in four directions, forward also faster.
	const PLACES: [Vec2; 6] = [
		Vec2::ZERO,
		Vec2::new(0.0, 1.5),
		Vec2::new(0.0, 4.0),
		Vec2::new(1.2, 0.0),
		Vec2::new(-1.2, 0.0),
		Vec2::new(0.0, -1.2),
	];

	#[test]
	fn a_clip_is_alone_at_its_own_place() {
		for directional in [true, false] {
			for (at, place) in PLACES.iter().enumerate() {
				let weights = over(&PLACES, *place, directional);
				assert!((weights[at] - 1.0).abs() < 1e-5, "{place}: {weights:?}");
			}
		}
	}

	#[test]
	fn the_weights_change_without_a_jump() {
		for directional in [true, false] {
			let mut before: Option<Vec<f32>> = None;
			// Once around at 1 m/s, in steps of half a degree. The far side of
			// the plane, where a turn goes from 180 to -180, is on the way.
			for step in 0..=720_u16 {
				let angle = f32::from(step) * std::f32::consts::PI / 360.0;
				let weights = over(&PLACES, Vec2::from_angle(angle), directional);
				let sum: f32 = weights.iter().sum();
				assert!((sum - 1.0).abs() < 1e-5, "{sum}");
				if let Some(before) = &before {
					let jump = weights
						.iter()
						.zip(before)
						.map(|(a, b)| (a - b).abs())
						.fold(0.0, f32::max);
					assert!(jump < 0.03, "{jump} at {angle}: {before:?} {weights:?}");
				}
				before = Some(weights);
			}
		}
	}

	#[test]
	fn between_two_directions_both_are_mixed_however_fast() {
		for speed in [1.0, 1.3, 3.0] {
			let weights = over(&PLACES, Vec2::new(speed, speed) * std::f32::consts::FRAC_1_SQRT_2, true);
			let (forward, side) = (weights[1] + weights[2], weights[3]);
			assert!(forward > 0.25 && side > 0.25, "at {speed}: {weights:?}");
			assert!(weights[4] < 0.05 && weights[5] < 0.05, "at {speed}: {weights:?}");
		}
	}

	#[test]
	fn a_motion_is_saved_and_loaded() -> Result<(), serde_json::Error> {
		let text = r#"{ "line": { "parameter": "speed", "points": [
			{ "at": 0, "clip": "Idle" }, { "at": 1.5, "clip": "Walk", "steps": [0.1, 0.6] }] } }"#;
		let motion: Motion = serde_json::from_str(text)?;
		let Motion::Line(line) = &motion else {
			return Err(serde::de::Error::custom("a line"));
		};
		assert_eq!(line.points[1].clip.steps, [0.1, 0.6]);
		assert_eq!(line.points[0].clip, "Idle".into());
		assert_eq!(
			serde_json::from_str::<Motion>(&serde_json::to_string(&motion)?)?,
			motion
		);
		Ok(())
	}
}
