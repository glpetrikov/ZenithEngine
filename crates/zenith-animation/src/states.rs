//! An [`AnimatorGraph`] while it runs: in which state each layer is, and what
//! leads it to the next one.

use std::{collections::BTreeMap, sync::Arc};

use crate::{
	graph::{AnimatorGraph, LEFT, PHASE, ParameterKind, StateLayer, TIME, Transition},
	playing::Playing,
};

/// Where a layer of a graph is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayerRun {
	/// The number of its state.
	pub state: usize,
	/// How long it is in it, in seconds.
	pub time: f32,
	/// How long nothing leads away from it.
	blocked: f32,
}

pub struct GraphRun {
	pub graph: Arc<AnimatorGraph>,
	pub layers: Vec<LayerRun>,
}

/// The parameter `name`: as the game set it, or as the graph has it.
pub fn value(graph: Option<&AnimatorGraph>, parameters: &BTreeMap<String, f32>, name: &str) -> f32 {
	parameters
		.get(name)
		.copied()
		.or_else(|| Some(graph?.parameter(name)?.value))
		.unwrap_or(0.0)
}

impl LayerRun {
	/// The layer begins, or begins again.
	pub fn start(layer: &StateLayer) -> Self {
		Self {
			state: layer.start.as_ref().and_then(|start| layer.state(start)).unwrap_or(0),
			..Self::default()
		}
	}

	/// It is as it is, in the state with another number.
	pub const fn in_state(self, state: usize) -> Self {
		Self { state, ..self }
	}

	/// `step` seconds go by. Returns the transition that is taken; the layer is
	/// in its new state then.
	pub fn go_on<'a>(
		&mut self,
		layer: &'a StateLayer,
		playing: Option<&Playing>,
		step: f32,
		value: impl Fn(&str) -> f32,
	) -> Option<&'a Transition> {
		self.time += step;
		self.blocked -= step;
		if self.blocked > 0.0 {
			return None;
		}
		let now = layer.states.get(self.state)?;
		let value = |name: &str| match name {
			TIME => self.time,
			PHASE => playing.map_or(0.0, Playing::phase),
			LEFT => playing.map_or(0.0, Playing::left),
			name => value(name),
		};
		let taken = layer.transitions.iter().find(|transition| {
			let leads = transition.from.as_ref().map_or_else(
				|| transition.again || transition.to != now.name,
				|from| *from == now.name,
			);
			leads
				&& transition
					.when
					.iter()
					.all(|condition| condition.holds(value(&condition.parameter)))
		})?;
		*self = Self {
			state: layer.state(&taken.to)?,
			time: 0.0,
			blocked: if taken.interrupt { 0.0 } else { taken.fade },
		};
		Some(taken)
	}
}

/// The triggers of `graph` that `transition` asked for.
pub fn triggers<'a>(graph: &AnimatorGraph, transition: &'a Transition) -> impl Iterator<Item = &'a str> {
	transition
		.when
		.iter()
		.map(|condition| condition.parameter.as_str())
		.filter(|name| {
			graph
				.parameter(name)
				.is_some_and(|parameter| parameter.kind == ParameterKind::Trigger)
		})
}
