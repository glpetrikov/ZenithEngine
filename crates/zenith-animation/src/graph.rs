//! `AnimatorGraph`: the states a body goes through and what leads from one to
//! another, as a `.zenithanimator` file holds them.
//!
//! It is plain data, and what an editor will change: every part has a place for
//! what the editor keeps (`editor`), and what is not known here is kept and
//! written back. How it runs is in [`crate::states`].

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zenith_error::{ZResult, ZenithError};
use zenith_renderer::assets::{AssetId, AssetKind, json};

use crate::{
	curves::UserTrack,
	mask::MaskJoint,
	motion::{ClipRef, Motion},
};

/// What a [`Condition`] can ask for without a parameter: how long the state is
/// there in seconds, how far its motion is (0 to 1), and how many seconds are
/// left to its end.
pub const TIME: &str = "@time";
pub const PHASE: &str = "@phase";
pub const LEFT: &str = "@left";

/// The states of an animated body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimatorGraph {
	pub uuid: AssetId,
	#[serde(rename = "type")]
	pub kind: String,
	pub version: u32,
	#[serde(default)]
	pub name: String,
	/// The numbers the conditions and the motions follow. The game sets them on
	/// the [`Animator`](crate::Animator).
	#[serde(default)]
	pub parameters: Vec<Parameter>,
	/// The joints of the left ankle and of the right one, if their names do not
	/// tell.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub feet: Option<[String; 2]>,
	/// The model the clips are in, and which of its joints is which, for all
	/// clips that do not say it themselves.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub source: Option<AssetId>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub retarget: Option<AssetId>,
	/// Masks with names, for the layers.
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	pub masks: BTreeMap<String, Vec<MaskJoint>>,
	/// What is told when a clip gets to a moment, in every state that plays it.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub events: Vec<Event>,
	/// Values of their own the clips have.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub tracks: Vec<UserTrack>,
	/// From the first up; each covers what is under it.
	#[serde(default)]
	pub layers: Vec<StateLayer>,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

/// What a [`Parameter`] is for. All are numbers: 0 is off, anything else on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParameterKind {
	#[default]
	Float,
	Bool,
	/// It is on until a transition that asks for it is taken, and then off by
	/// itself.
	Trigger,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
	pub name: String,
	#[serde(default)]
	pub kind: ParameterKind,
	/// What it is while the game did not set it.
	#[serde(default)]
	pub value: f32,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

/// A moment of a clip that is told ([`crate::AnimationEvents`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Event {
	pub clip: String,
	/// In seconds from its start.
	pub time: f32,
	pub name: String,
}

/// The mask of a [`StateLayer`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MaskRef {
	/// One of [`AnimatorGraph::masks`].
	Named(String),
	Joints(Vec<MaskJoint>),
}

impl Default for MaskRef {
	fn default() -> Self {
		Self::Joints(Vec::new())
	}
}

const fn one() -> f32 {
	1.0
}

const fn soft() -> f32 {
	0.2
}

const fn yes() -> bool {
	true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde asks for it
const fn is_off(value: &bool) -> bool {
	!*value
}

/// States of which one is there at a time, for the body or a part of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateLayer {
	pub name: String,
	#[serde(default)]
	pub mask: MaskRef,
	/// 0 to 1.
	#[serde(default = "one")]
	pub weight: f32,
	/// A parameter that is multiplied with `weight`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub weight_parameter: Option<String>,
	/// How long it takes to get to another weight, in seconds.
	#[serde(default = "soft")]
	pub weight_fade: f32,
	/// The clips are added to what is under them, as differences.
	#[serde(default, skip_serializing_if = "is_off")]
	pub additive: bool,
	/// The joints of the mask keep the turns of the clip in the space of the
	/// model.
	#[serde(default, skip_serializing_if = "is_off")]
	pub model_space: bool,
	/// The state it begins with. `None`: the first.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub start: Option<String>,
	#[serde(default)]
	pub states: Vec<State>,
	/// The first one whose conditions hold is taken.
	#[serde(default)]
	pub transitions: Vec<Transition>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub editor: Option<Value>,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

/// What a body does until something leads away from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
	/// No other state of the layer has it.
	pub name: String,
	/// `None`: nothing, the layers under it are seen.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub motion: Option<Motion>,
	#[serde(default = "one")]
	pub speed: f32,
	/// A parameter that is multiplied with `speed`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub speed_parameter: Option<String>,
	/// As [`Layer::match_speed`](crate::Layer::match_speed).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub match_speed: Option<String>,
	/// As [`Layer::match_turn`](crate::Layer::match_turn).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub match_turn: Option<String>,
	/// `false`: it stops at the last pose.
	#[serde(default = "yes")]
	pub looping: bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub editor: Option<Value>,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

/// From one state to another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
	/// `None`: from any state.
	#[serde(default)]
	pub from: Option<String>,
	pub to: String,
	/// It is taken when all of them hold.
	#[serde(default)]
	pub when: Vec<Condition>,
	/// How long the new state takes to cover the old one, in seconds.
	#[serde(default = "soft")]
	pub fade: f32,
	/// The new state starts as far as the old one is, with the same foot down.
	#[serde(default, skip_serializing_if = "is_off")]
	pub in_step: bool,
	/// `false`: nothing leads away from the new state while it still fades in.
	#[serde(default = "yes")]
	pub interrupt: bool,
	/// From any state: also from the state it leads to, which starts again.
	#[serde(default, skip_serializing_if = "is_off")]
	pub again: bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub editor: Option<Value>,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

/// Something about a parameter. What is said has to hold, all of it; if
/// nothing is, the parameter has to be on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
	/// The name of a parameter, or [`TIME`], [`PHASE`] or [`LEFT`].
	pub parameter: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub greater: Option<f32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub less: Option<f32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub is: Option<Is>,
}

/// A value of a [`Condition`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Is {
	On(bool),
	Number(f32),
}

impl Condition {
	pub fn holds(&self, value: f32) -> bool {
		let on = value != 0.0;
		if self.greater.is_none() && self.less.is_none() && self.is.is_none() {
			return on;
		}
		self.greater.is_none_or(|than| value > than)
			&& self.less.is_none_or(|than| value < than)
			&& self.is.is_none_or(|is| match is {
				Is::On(wanted) => on == wanted,
				Is::Number(wanted) => (value - wanted).abs() < 1e-4,
			})
	}
}

impl StateLayer {
	/// The number of the state `name`.
	pub fn state(&self, name: &str) -> Option<usize> {
		self.states.iter().position(|state| state.name == name)
	}
}

impl AnimatorGraph {
	pub const VERSION: u32 = 1;

	/// A graph without anything in it.
	pub fn new(uuid: AssetId, name: impl Into<String>) -> Self {
		Self {
			uuid,
			kind: AssetKind::Animator.type_name().into(),
			version: Self::VERSION,
			name: name.into(),
			parameters: Vec::new(),
			feet: None,
			source: None,
			retarget: None,
			masks: BTreeMap::new(),
			events: Vec::new(),
			tracks: Vec::new(),
			layers: Vec::new(),
			extra: Map::new(),
		}
	}

	/// # Errors
	/// `Json` for text that is not a graph, `InvalidAsset` for one of another
	/// type or a newer version, or one that does not fit together: the error
	/// says all that is wrong.
	pub fn parse(text: &str) -> ZResult<Self> {
		json::read_id(text, AssetKind::Animator)?;
		let graph: Self = serde_json::from_str(text).map_err(|e| ZenithError::Json(e.to_string()))?;
		if graph.version > Self::VERSION {
			return Err(ZenithError::InvalidAsset(format!(
				"the animator is of version {}, this engine reads up to {}",
				graph.version,
				Self::VERSION
			)));
		}
		let problems = graph.problems();
		if problems.is_empty() {
			Ok(graph)
		} else {
			Err(ZenithError::InvalidAsset(problems.join("; ")))
		}
	}

	/// # Errors
	/// `Json` if it cannot be written (it always can).
	pub fn to_text(&self) -> ZResult<String> {
		json::to_text(self)
	}

	/// The parameter `name`.
	pub fn parameter(&self, name: &str) -> Option<&Parameter> {
		self.parameters.iter().find(|parameter| parameter.name == name)
	}

	/// The joints of the mask of `layer`.
	pub fn mask<'a>(&'a self, layer: &'a StateLayer) -> &'a [MaskJoint] {
		match &layer.mask {
			MaskRef::Joints(joints) => joints,
			MaskRef::Named(name) => self.masks.get(name).map_or(&[], Vec::as_slice),
		}
	}

	/// It as it is played: each clip knows the model it is in.
	#[must_use]
	pub fn resolved(mut self) -> Self {
		let states = self.layers.iter_mut().flat_map(|layer| &mut layer.states);
		for clip in states
			.filter_map(|state| state.motion.as_mut())
			.flat_map(Motion::clips_mut)
		{
			clip.source = clip.source.or(self.source);
			clip.retarget = clip.retarget.or(self.retarget);
		}
		self
	}

	/// What in it does not fit together. A graph that is played has nothing.
	pub fn problems(&self) -> Vec<String> {
		let mut found = Vec::new();
		let mut names = HashSet::new();
		for Parameter { name, value, .. } in &self.parameters {
			if name.is_empty() || name.starts_with('@') {
				found.push(format!("a parameter cannot be called {name:?}"));
			}
			if !names.insert(name) {
				found.push(format!("there are two parameters {name:?}"));
			}
			if !value.is_finite() {
				found.push(format!("the parameter {name:?} is not a number"));
			}
		}
		found.extend(self.tracks.iter().filter_map(UserTrack::problem));
		let mut names = HashSet::new();
		for layer in &self.layers {
			if !names.insert(&layer.name) {
				found.push(format!("there are two layers {:?}", layer.name));
			}
			self.problems_of(layer, &mut |problem| {
				found.push(format!("layer {:?}: {problem}", layer.name));
			});
		}
		found
	}

	fn problems_of(&self, layer: &StateLayer, found: &mut dyn FnMut(String)) {
		let parameter = |name: &str, of: &str, found: &mut dyn FnMut(String)| {
			if self.parameter(name).is_none() {
				found(format!("{of} asks for the parameter {name:?}, which is not declared"));
			}
		};
		if let MaskRef::Named(mask) = &layer.mask
			&& !self.masks.contains_key(mask)
		{
			found(format!("there is no mask {mask:?}"));
		}
		if let Some(weight) = &layer.weight_parameter {
			parameter(weight, "the weight", found);
		}
		if layer.additive && layer.model_space {
			found("it cannot be `additive` and in `model_space`".into());
		}
		if layer.states.is_empty() {
			found("it has no states".into());
		}
		if let Some(start) = &layer.start
			&& layer.state(start).is_none()
		{
			found(format!("it starts with {start:?}, which is not a state of it"));
		}
		let mut names = HashSet::new();
		for state in &layer.states {
			if !names.insert(&state.name) {
				found(format!("there are two states {:?}", state.name));
			}
			let of = format!("the state {:?}", state.name);
			let motion = state.motion.as_ref();
			let followed = motion.map_or(["", ""], Motion::parameters);
			let given = [&state.speed_parameter, &state.match_speed, &state.match_turn];
			for name in followed
				.into_iter()
				.filter(|name| !name.is_empty())
				.chain(given.into_iter().flatten().map(String::as_str))
			{
				parameter(name, &of, found);
			}
			let clips = motion.map_or_default(Motion::clips);
			if motion.is_some() && (clips.is_empty() || clips.iter().any(|clip| clip.clip.is_empty())) {
				found(format!("{of} has a motion without a clip"));
			}
			if !state.speed.is_finite() || clips.iter().any(|ClipRef { speed, .. }| !speed.is_finite()) {
				found(format!("{of} has a speed that is not a number"));
			}
		}
		for transition in &layer.transitions {
			let from = transition.from.as_deref();
			let of = format!("the transition from {:?} to {:?}", from.unwrap_or("any"), transition.to);
			for end in from.into_iter().chain([transition.to.as_str()]) {
				if layer.state(end).is_none() {
					found(format!("{of}: there is no state {end:?}"));
				}
			}
			if !transition.fade.is_finite() || transition.fade < 0.0 {
				found(format!("{of} fades in {} seconds", transition.fade));
			}
			if transition.when.is_empty() {
				found(format!("{of} has no conditions: it would be taken at once"));
			}
			for condition in &transition.when {
				if condition.parameter.starts_with('@') {
					if ![TIME, PHASE, LEFT].contains(&condition.parameter.as_str()) {
						found(format!(
							"{of}: {:?} is none of {TIME}, {PHASE} and {LEFT}",
							condition.parameter
						));
					}
				} else {
					parameter(&condition.parameter, &of, found);
				}
			}
		}
	}

	/// What is in the file that nothing here knows: a wrong name of a field, or
	/// something of an editor or a newer engine.
	pub fn unknown(&self) -> Vec<String> {
		let mut found: Vec<String> = Vec::new();
		let mut add = |of: String, extra: &Map<String, Value>| {
			found.extend(extra.keys().map(|key| format!("{key:?} in {of}")));
		};
		add("the animator".into(), &self.extra);
		for parameter in &self.parameters {
			add(format!("the parameter {:?}", parameter.name), &parameter.extra);
		}
		for layer in &self.layers {
			add(format!("the layer {:?}", layer.name), &layer.extra);
			for state in &layer.states {
				add(format!("the state {:?}", state.name), &state.extra);
			}
			for transition in &layer.transitions {
				add(format!("a transition to {:?}", transition.to), &transition.extra);
			}
		}
		found
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const TEXT: &str = r#"{
		"uuid": "0191d7a0-0000-7000-8000-000000000001",
		"type": "animator",
		"version": 1,
		"name": "Person",
		"parameters": [{ "name": "Speed" }, { "name": "Wave", "kind": "trigger" }],
		"masks": { "upper": [{ "joint": "Spine", "over": 4 }] },
		"layers": [
			{
				"name": "Body",
				"states": [
					{ "name": "Idle", "motion": "Idle", "editor": { "pos": [10, 20] }, "color": "red" },
					{ "name": "Go", "motion": { "line": { "parameter": "Speed", "points": [
						{ "at": 1.5, "clip": "Walk" }, { "at": 4, "clip": "Run", "steps": [0.3, 0] }
					] } } }
				],
				"transitions": [
					{ "from": "Idle", "to": "Go", "when": [{ "parameter": "Speed", "greater": 0.1 }] },
					{ "from": "Go", "to": "Idle", "when": [{ "parameter": "Speed", "less": 0.1 }], "fade": 0.3 }
				]
			},
			{
				"name": "Arms", "mask": "upper",
				"states": [{ "name": "Free" }, { "name": "Wave", "motion": { "clip": "Wave", "speed": 1.5 }, "looping": false }],
				"transitions": [
					{ "to": "Wave", "when": [{ "parameter": "Wave" }] },
					{ "from": "Wave", "to": "Free", "when": [{ "parameter": "@left", "less": 0.2 }] }
				]
			}
		]
	}"#;

	#[test]
	fn a_file_is_read_and_written_as_it_was() -> ZResult<()> {
		let graph = AnimatorGraph::parse(TEXT)?;
		assert_eq!(graph.layers[1].states[0].motion, None);
		assert_eq!(graph.mask(&graph.layers[1]), [MaskJoint::soft("Spine", 4)]);
		assert_eq!(
			graph.layers[0].states[1]
				.motion
				.as_ref()
				.map(|motion| motion.clips().len()),
			Some(2)
		);
		assert_eq!(graph.unknown(), ["\"color\" in the state \"Idle\""]);
		let text = graph.to_text()?;
		assert!(
			text.contains("\"color\": \"red\"") && text.contains("\"motion\": \"Idle\""),
			"{text}"
		);
		assert_eq!(AnimatorGraph::parse(&text)?, graph);
		Ok(())
	}

	#[test]
	fn the_one_in_the_guide_works() -> ZResult<()> {
		let guide = include_str!("../../../docs/Animation.md");
		let text = guide
			.split("```json")
			.filter_map(|part| part.split("```").next())
			.find(|text| text.contains("\"animator\", \"version\""));
		let graph = AnimatorGraph::parse(text.unwrap_or_default())?;
		assert!(graph.unknown().is_empty(), "{:?}", graph.unknown());
		assert_eq!(graph.layers.len(), 2);
		Ok(())
	}

	#[test]
	fn what_does_not_fit_is_named() {
		for (from, to, expected) in [
			(r#""from": "Idle""#, r#""from": "Idel""#, "there is no state \"Idel\""),
			(r#""mask": "upper""#, r#""mask": "uper""#, "there is no mask \"uper\""),
			(
				r#"{ "parameter": "Wave" }"#,
				r#"{ "parameter": "Waev" }"#,
				"\"Waev\", which is not declared",
			),
			("@left", "@lefft", "none of @time"),
			(r#""less": 0.2"#, r#""les": 0.2"#, "unknown field `les`"),
			(r#""name": "Go""#, r#""name": "Idle""#, "two states \"Idle\""),
			(r#""clip": "Walk""#, r#""clib": "Walk""#, "without a clip"),
			(
				r#""type": "animator""#,
				r#""type": "material""#,
				"the file says it is a",
			),
			(r#""version": 1"#, r#""version": 9"#, "reads up to 1"),
			(r#""motion": "Idle""#, r#""motion": 5"#, "the name of a clip"),
		] {
			assert!(TEXT.contains(from), "{from}");
			let error = AnimatorGraph::parse(&TEXT.replace(from, to))
				.err()
				.map_or_else(String::new, |error| error.to_string());
			assert!(error.contains(expected), "{to}: {error}");
		}
	}

	#[test]
	fn conditions_hold() {
		let holds = |text: &str, value: f32| {
			serde_json::from_str::<Condition>(&format!(r#"{{ "parameter": "A" {text} }}"#))
				.is_ok_and(|condition| condition.holds(value))
		};
		assert!(holds("", 1.0) && !holds("", 0.0));
		assert!(holds(r#", "is": false"#, 0.0) && !holds(r#", "is": false"#, 2.0));
		assert!(holds(r#", "is": 2"#, 2.0) && !holds(r#", "is": 2"#, 1.0));
		assert!(holds(r#", "greater": 1, "less": 2"#, 1.5) && !holds(r#", "greater": 1, "less": 2"#, 2.5));
	}
}
