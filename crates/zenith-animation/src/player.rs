//! The systems: what is played is chosen ([`choose`]), the time goes on and the
//! poses are mixed ([`go_on`]), and they are bent to the goals and given to the
//! renderer ([`pose`]).
//!
//! The last two work on many entities at once, on all threads. What they share
//! is only read; the one that reads files is alone.

use std::{collections::HashMap, sync::Arc};

use bevy_ecs::{
	change_detection::{DetectChanges, DetectChangesMut},
	component::Component,
	entity::Entity,
	query::{Or, With, Without},
	resource::Resource,
	system::{Commands, Query, Res, ResMut},
};
use glam::{DVec3, Mat4, Quat, Vec3, Vec4};
use zenith_components::{IsActive, Name, Time, Transform};
use zenith_renderer::{
	ProjectRes,
	assets::AssetRegistry,
	components::{Model, Pose as ModelPose},
	places::{Place, Placed, Places},
};

use crate::{
	clip::{Motion as Moved, Variant},
	components::{Animator, Goal, Ik, Target},
	curves::{PartCurve, UserTrack},
	footing::{self, Footing, FootingState, Ground},
	graph::{AnimatorGraph, State, StateLayer},
	ik::{self, Bent, GoalState, turn_of},
	layers::{self, Cover, LayerState},
	locomotion::{Locomotion, LocomotionState},
	lod::{AnimationLod, Work},
	motion::Motion,
	ozz::Pose,
	playing::{Part, Passed, Playing},
	rigs::{Assets, Body, LoadedRig, RigCache},
	states::{GraphRun, LayerRun, triggers, value},
};

/// A clip got to a moment one of the [`ClipEvent`](crate::ClipEvent)s of its
/// animator waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationEvent {
	/// The entity of the animator.
	pub entity: Entity,
	pub clip: String,
	pub name: String,
	/// `false`: the value of a [`UserTrack`](crate::UserTrack) got back under
	/// what it was above.
	pub on: bool,
}

/// What happened in the clips since the last frame. The systems of the game
/// read it; it is emptied when the animation goes on.
#[derive(Resource, Clone, Debug, Default)]
pub struct AnimationEvents(pub Vec<AnimationEvent>);

/// The time the animation is at.
#[derive(Resource, Default)]
pub struct AnimationClock {
	now: Option<f64>,
	/// Goes up with every frame.
	frame: u32,
	/// How long the frame is, in seconds.
	step: f32,
}

impl AnimationClock {
	/// How long the frame is, in seconds.
	pub const fn step(&self) -> f32 {
		self.step
	}

	pub const fn frame(&self) -> u32 {
		self.frame
	}
}

/// Where the clips of an [`Animator`] are. The systems add it.
#[derive(Component, Default)]
pub struct AnimatorState {
	model: Option<Body>,
	generation: u64,
	/// The skeleton the clips move: far away it is without small joints.
	rig: Option<Arc<LoadedRig>>,
	/// How much is done for it, by how far away it is.
	pub work: Work,
	/// The joints of the two ankles.
	feet: Option<[usize; 2]>,
	/// Its first layers are those of the graph.
	graph: Option<GraphRun>,
	layers: Vec<LayerState>,
	goals: Vec<GoalState>,
	footing: FootingState,
	/// What the clips went over the ground in this frame.
	went: Moved,
	mixed: Pose,
	morphs: Vec<f32>,
	/// The values of the user tracks, by their names.
	tracks: Vec<(String, Vec4)>,
	/// The clip and the name of what happened in this frame, and whether it
	/// began.
	happened: Vec<(String, String, bool)>,
	/// The pose was mixed anew and the renderer does not have it yet.
	fresh: bool,
	/// Something was set from outside: the pose is not that of the last frame,
	/// though no time goes by.
	moved: bool,
}

impl AnimatorState {
	/// Where the clip of `layer` is, in seconds from its start. In a mix it is
	/// the clip that has the most.
	pub fn time(&self, layer: usize) -> Option<f32> {
		let playing = self.newest(layer)?;
		Some(playing.parts.get(playing.leading()?)?.time)
	}

	/// How long the clip of `layer` is, in seconds.
	pub fn duration(&self, layer: usize) -> Option<f32> {
		let playing = self.newest(layer)?;
		let part = playing.parts.get(playing.leading()?)?;
		part.baked.as_ref().map(|baked| baked.duration)
	}

	/// The clip of `layer` does not loop and is at its end.
	pub fn is_finished(&self, layer: usize) -> bool {
		self.newest(layer).is_some_and(Playing::is_finished)
	}

	/// How much `layer` covers now, 0 to 1: it follows [`Layer::weight`].
	pub fn weight(&self, layer: usize) -> f32 {
		self.layers.get(layer).map_or(0.0, LayerState::weight)
	}

	/// The value of the user track `name` now; numbers it does not have are 0.
	/// `None`: no clip has such a track.
	pub fn track(&self, name: &str) -> Option<Vec4> {
		self.tracks.iter().find(|(of, _)| of == name).map(|(_, value)| *value)
	}

	/// How much a weight has by `track`.
	fn by_track(&self, track: Option<&String>) -> f32 {
		track.map_or(1.0, |track| self.track(track).map_or(0.0, |value| value.x))
	}

	/// The name of the state the layer `layer` of the graph is in, and for how
	/// many seconds.
	pub fn state(&self, layer: &str) -> Option<(&str, f32)> {
		let run = self.graph.as_ref()?;
		let at = run.graph.layers.iter().position(|of| of.name == layer)?;
		let now = run.layers.get(at)?;
		Some((run.graph.layers[at].states.get(now.state)?.name.as_str(), now.time))
	}

	/// The number of the layer `layer` of the graph, for the others here. The
	/// layers of the [`Animator`] itself come after those of the graph.
	pub fn layer(&self, layer: &str) -> Option<usize> {
		let run = self.graph.as_ref()?;
		run.graph.layers.iter().position(|of| of.name == layer)
	}

	/// What the clips went over the ground in this frame, in the space of the
	/// model: the way, and the turn to the left in radians. It is told to
	/// physics that moves the entity itself ([`Drive::Nothing`](crate::Drive)).
	pub const fn root_motion(&self) -> (Vec3, f32) {
		(self.went.place, self.went.yaw)
	}

	/// Goes to `time` in the clip of `layer`. No events are told and no way is
	/// gone.
	pub fn seek(&mut self, layer: usize, time: f32) {
		if let Some(playing) = self.layers.get_mut(layer).and_then(|layer| layer.playing.last_mut()) {
			playing.seek(time);
			self.moved = true;
		}
	}

	/// The target of the goal `at` in the space of the model, and how much of
	/// it is met.
	pub(crate) fn goal(&self, at: usize) -> Option<(Vec3, f32)> {
		self.goals.get(at)?.met
	}

	/// The ankles, the ground under them and whether they stand.
	pub(crate) fn feet(&self) -> Option<[(&str, (Vec3, bool)); 2]> {
		let rig = self.rig.as_ref()?;
		let [left, right] = self.feet?.map(|foot| rig.rig.joints[foot].name.as_str());
		let [on_left, on_right] = self.footing.stand();
		Some([(left, on_left), (right, on_right)])
	}

	/// What is played, for a person to read: a line for each layer with its
	/// state and its weight, and under it one for each clip with its time and
	/// its share.
	pub fn describe(&self) -> Vec<String> {
		let mut lines = Vec::new();
		for (at, layer) in self.layers.iter().enumerate() {
			let run = self.graph.as_ref().and_then(|run| {
				let (desc, now) = (run.graph.layers.get(at)?, run.layers.get(at)?);
				let state = desc.states.get(now.state).map_or("", |state| state.name.as_str());
				Some(format!("{}: {state} {:.1}s", desc.name, now.time))
			});
			let name = run.unwrap_or_else(|| format!("Layer {at} "));
			lines.push(format!("{name} {:.0}%", layer.weight() * 100.0));
			for (playing, share) in layer.playing.iter().zip(layer.shares()) {
				for (clip, part) in playing.motion.clips().iter().zip(&playing.parts) {
					let share = share * part.weight * 100.0;
					if share >= 0.5 && !clip.clip.is_empty() {
						lines.push(format!("  {} {:.2}s {share:.0}%", clip.clip, part.time));
					}
				}
			}
		}
		let detail = self.work.detail;
		if detail.every > 1 || !detail.small_joints || !detail.ik {
			let without = match (detail.small_joints, detail.ik) {
				(false, false) => " no fingers, no ik",
				(false, true) => " no fingers",
				(true, false) => " no ik",
				(true, true) => "",
			};
			lines.push(format!("Pose 1/{}{without}", detail.every));
		}
		lines
	}

	/// The middle of the body in the space of the model, and how far it
	/// reaches.
	pub(crate) fn ball(&self) -> Option<(Vec3, f32)> {
		self.rig.as_ref().map(|rig| rig.ball)
	}

	fn newest(&self, layer: usize) -> Option<&Playing> {
		self.layers.get(layer)?.newest()
	}
}

/// The joints of an entity that is animated, as they are drawn. The systems add
/// it.
#[derive(Component, Default)]
pub struct Skeleton {
	rig: Option<Arc<LoadedRig>>,
	joints: Vec<Mat4>,
}

impl Skeleton {
	/// The joints in the space of the model, by their number.
	pub fn joints(&self) -> &[Mat4] {
		&self.joints
	}

	/// The number of the joint `name`.
	pub fn find(&self, name: &str) -> Option<usize> {
		self.rig.as_ref()?.joint(name)
	}

	/// The joint `name` in the space of the model.
	pub fn joint(&self, name: &str) -> Option<Mat4> {
		self.joints.get(self.find(name)?).copied()
	}

	/// The name and the parent of each joint.
	pub fn names(&self) -> impl Iterator<Item = (&str, Option<usize>)> {
		self.rig
			.iter()
			.flat_map(|rig| rig.rig.joints.iter())
			.map(|joint| (joint.name.as_str(), joint.parent))
	}
}

/// Gives what is animated the components the other systems work on, and takes
/// them from what is not any more.
#[allow(clippy::type_complexity)] // the filter of a query
pub fn follow(
	mut commands: Commands,
	new: Query<Entity, (With<Animator>, With<Model>, Without<AnimatorState>)>,
	old: Query<Entity, (With<AnimatorState>, Or<(Without<Animator>, Without<Model>)>)>,
) {
	for entity in &new {
		commands
			.entity(entity)
			.insert((AnimatorState::default(), Skeleton::default(), ModelPose::default()));
	}
	for entity in &old {
		commands.entity(entity).remove::<(AnimatorState, Skeleton, ModelPose)>();
	}
}

pub fn active(is_active: Option<&IsActive>) -> bool {
	is_active.is_none_or(IsActive::is_active)
}

/// A frame begins: how long is it?
#[allow(clippy::needless_pass_by_value)] // a system
pub fn tick(time: Option<Res<Time>>, mut clock: ResMut<AnimationClock>, mut events: ResMut<AnimationEvents>) {
	events.0.clear();
	// A frame can be drawn without the game going on, and the game can take
	// two steps for one frame: only the clock of the world counts.
	let now = time.map_or(0.0, |time| time.elapsed);
	#[allow(clippy::cast_possible_truncation)] // the time of a frame
	let step = clock
		.now
		.replace(now)
		.map_or(0.0, |before| (now - before).max(0.0) as f32);
	clock.step = step;
	clock.frame = clock.frame.wrapping_add(1);
}

/// What new motions are made of.
struct Loader<'a> {
	cache: &'a mut RigCache,
	assets: Assets<'a>,
	model: Body,
	rig: Arc<LoadedRig>,
	feet: Option<[usize; 2]>,
	/// The clips move the entity.
	root_motion: bool,
	/// The user tracks of the animator and of its graph.
	tracks: [&'a [UserTrack]; 2],
}

/// How a motion is played.
#[allow(clippy::struct_excessive_bools)] // they do not hang together
struct Play<'a> {
	motion: Motion,
	additive: bool,
	speed: f32,
	looping: bool,
	match_speed: Option<&'a String>,
	match_turn: Option<&'a String>,
	/// It goes on where the one before it is.
	in_step: bool,
	/// Its steps have to be known.
	stepped: bool,
	/// The time goes backwards.
	backwards: bool,
}

/// The clips the animators name are found, and those that are new start.
#[allow(clippy::needless_pass_by_value)] // a system
pub fn choose(
	clock: Res<AnimationClock>,
	project: Option<Res<ProjectRes>>,
	registry: Option<Res<AssetRegistry>>,
	lod: Option<Res<AnimationLod>>,
	mut cache: ResMut<RigCache>,
	mut animated: Query<(&Model, &mut Animator, &mut AnimatorState, Option<&IsActive>)>,
) {
	if project
		.as_ref()
		.is_some_and(|project| project.is_changed() && !project.is_added())
	{
		cache.clear();
	}
	let assets = Assets {
		project: project.as_ref().map(|project| &*project.0),
		registry: registry.as_deref(),
	};
	cache.look(assets);
	cache.set_small_joint(lod.map_or(0.0, |lod| lod.small_joint));
	for (model, mut animator, mut state, is_active) in &mut animated {
		if !active(is_active) {
			continue;
		}
		let graph = animator.graph.and_then(|graph| cache.graph(assets, graph));
		let model = Body {
			model: model.mesh,
			whole: state.work.detail.small_joints,
		};
		let mut same = state.model == Some(model) && state.generation == cache.generation;
		let state = &mut *state;
		if !same {
			bind(state, model, &mut cache, assets);
		}
		let Some(rig) = state.rig.clone() else {
			continue;
		};
		same &= !animator.is_changed();
		let feet = animator
			.feet
			.as_ref()
			.or_else(|| graph.as_ref().and_then(|graph| graph.feet.as_ref()));
		state.feet = rig.feet(feet);
		let mut loader = Loader {
			cache: &mut cache,
			assets,
			model,
			rig,
			feet: state.feet,
			root_motion: animator.root_motion,
			tracks: [
				&animator.tracks,
				graph.as_ref().map_or(&[], |graph| graph.tracks.as_slice()),
			],
		};
		let known = state.graph.as_ref().map(|run| Arc::as_ptr(&run.graph));
		if known != graph.as_ref().map(Arc::as_ptr) {
			change_graph(&animator, state, graph.clone(), &mut loader);
			same = false;
		}
		if !same {
			choose_clips(&animator, state, &mut loader);
			for playing in state.layers.iter_mut().flat_map(|layer| &mut layer.playing) {
				loader.give_curves(playing);
			}
			state.tracks = loader
				.tracks
				.iter()
				.flat_map(|tracks| tracks.iter())
				.map(|track| (track.name.clone(), Vec4::ZERO))
				.collect();
			state.tracks.sort_by(|(a, _), (b, _)| a.cmp(b));
			state.tracks.dedup_by(|(a, _), (b, _)| a == b);
			state.moved = true;
		}
		if state.graph.is_some() && animator.playing && clock.step > 0.0 {
			let used = go_through_states(&animator, state, clock.step, &mut loader);
			// That a trigger is used up is nothing to tell.
			let animator = animator.bypass_change_detection();
			for trigger in used {
				animator.set(&trigger, 0.0);
			}
		}
	}
}

/// `state` is for the rig of `model` from now on.
fn bind(state: &mut AnimatorState, model: Body, cache: &mut RigCache, assets: Assets<'_>) {
	// The clips stay where they are when a model is read again.
	if state.model.is_none_or(|before| before.model != model.model) {
		state.layers.clear();
		state.goals.clear();
		state.graph = None;
	}
	state.rig = cache.body(assets, model);
	// It is not there yet: another try with the next frame.
	state.model = (state.rig.is_some() || assets.project.is_some()).then_some(model);
	state.generation = cache.generation;
	let Some(rig) = &state.rig else {
		return;
	};
	for layer in &mut state.layers {
		layer.remask(rig);
		for playing in &mut layer.playing {
			rebind(playing, playing.variant, rig, model, cache, assets);
		}
	}
}

/// The clips of `playing` are those for `rig` as `variant`.
fn rebind(
	playing: &mut Playing,
	variant: Variant,
	rig: &LoadedRig,
	model: Body,
	cache: &mut RigCache,
	assets: Assets<'_>,
) {
	playing.variant = variant;
	let motion = Arc::clone(&playing.motion);
	let clips = motion.clips();
	playing.rebind(rig.rig.joints.len(), |at| {
		cache.clip(assets, model, clips.get(at)?, variant)
	});
}

/// The layers of the animator itself become those of `animator`: a motion that
/// is new there starts to fade in. Those of its graph are first and stay.
fn choose_clips(animator: &Animator, state: &mut AnimatorState, loader: &mut Loader<'_>) {
	let states = state.graph.as_ref().map_or(0, |run| run.layers.len());
	for layer in &mut state.layers[..states] {
		if let Some(newest) = layer.playing.last_mut() {
			loader.vary(newest, layer.cover.additive);
		}
	}
	state
		.layers
		.resize_with(states + animator.layers.len(), LayerState::default);
	for (layer, of) in state.layers[states..].iter_mut().zip(&animator.layers) {
		layer.cover_as(
			&loader.rig,
			&Cover {
				weight: of.weight,
				weight_fade: of.weight_fade,
				additive: of.additive,
				model_space: of.model_space,
				mask: of.mask.clone(),
			},
		);
		if let Some(newest) = layer.playing.last_mut()
			&& of.is_playing(&newest.motion)
		{
			newest.speed = of.speed;
			newest.match_speed.clone_from(&of.match_speed);
			newest.match_turn.clone_from(&of.match_turn);
			newest.set_looping(of.looping);
			loader.vary(newest, of.additive);
			continue;
		}
		let play = Play {
			motion: of.plays(),
			additive: of.additive,
			speed: of.speed,
			looping: of.looping,
			match_speed: of.match_speed.as_ref(),
			match_turn: of.match_turn.as_ref(),
			in_step: of.in_step,
			stepped: of.in_step,
			backwards: animator.speed * of.speed < 0.0,
		};
		loader.start(layer, play, of.fade);
	}
}

/// The layers for `graph` come in front of those of the animator. A state that
/// the graph before had too goes on.
fn change_graph(
	animator: &Animator,
	state: &mut AnimatorState,
	graph: Option<Arc<AnimatorGraph>>,
	loader: &mut Loader<'_>,
) {
	/// How long it takes to go over to a state that is another now.
	const FADE: f32 = 0.2;
	let before = state.graph.take();
	let states = before.as_ref().map_or(0, |run| run.layers.len());
	let own = state.layers.split_off(states.min(state.layers.len()));
	let mut old = std::mem::take(&mut state.layers);
	if let Some(graph) = graph {
		let mut layers = Vec::with_capacity(graph.layers.len());
		for desc in &graph.layers {
			let known = before.as_ref().and_then(|before| {
				let at = before.graph.layers.iter().position(|layer| layer.name == desc.name)?;
				let run = before.layers[at];
				Some((at, run, before.graph.layers[at].states.get(run.state)?))
			});
			let mut layer = known.map_or_else(LayerState::default, |(at, ..)| std::mem::take(&mut old[at]));
			layer.cover_as(
				&loader.rig,
				&Cover {
					weight: weight_of(desc, &graph, animator),
					weight_fade: desc.weight_fade,
					additive: desc.additive,
					model_space: desc.model_space,
					mask: graph.mask(desc).to_vec(),
				},
			);
			let goes_on = known.and_then(|(_, run, was)| {
				let state = desc.state(&was.name)?;
				Some((run.in_state(state), desc.states[state].motion == was.motion))
			});
			let run = goes_on.map_or_else(|| LayerRun::start(desc), |(run, _)| run);
			if let (Some((_, true)), Some(newest)) = (goes_on, layer.playing.last_mut()) {
				let of = &desc.states[run.state];
				newest.match_speed.clone_from(&of.match_speed);
				newest.match_turn.clone_from(&of.match_turn);
				newest.set_looping(of.looping);
				loader.vary(newest, desc.additive);
			} else {
				start_state(animator, &graph, desc, &mut layer, run.state, (FADE, false), loader);
			}
			state.layers.push(layer);
			layers.push(run);
		}
		state.graph = Some(GraphRun { graph, layers });
	}
	state.layers.extend(own);
}

/// The weight of a layer of a graph.
fn weight_of(layer: &StateLayer, graph: &AnimatorGraph, animator: &Animator) -> f32 {
	layer.weight
		* layer
			.weight_parameter
			.as_ref()
			.map_or(1.0, |name| value(Some(graph), &animator.parameters, name))
}

/// The speed of a state of a graph.
fn speed_of(state: &State, graph: &AnimatorGraph, animator: &Animator) -> f32 {
	state.speed
		* state
			.speed_parameter
			.as_ref()
			.map_or(1.0, |name| value(Some(graph), &animator.parameters, name))
}

/// `layer` goes over to the state with the number `to`.
fn start_state(
	animator: &Animator,
	graph: &AnimatorGraph,
	desc: &StateLayer,
	layer: &mut LayerState,
	to: usize,
	(fade, in_step): (f32, bool),
	loader: &mut Loader<'_>,
) {
	let Some(state) = desc.states.get(to) else {
		return;
	};
	let speed = speed_of(state, graph, animator);
	let play = Play {
		motion: state.motion.clone().unwrap_or_default(),
		additive: desc.additive,
		speed,
		looping: state.looping,
		match_speed: state.match_speed.as_ref(),
		match_turn: state.match_turn.as_ref(),
		in_step,
		stepped: desc.transitions.iter().any(|transition| transition.in_step),
		backwards: animator.speed * speed < 0.0,
	};
	loader.start(layer, play, fade);
}

/// `step` seconds go by for the states of the graph: those that lead on do.
/// Returns the triggers that are used up.
fn go_through_states(
	animator: &Animator,
	state: &mut AnimatorState,
	step: f32,
	loader: &mut Loader<'_>,
) -> Vec<String> {
	let Some(run) = &mut state.graph else {
		return Vec::new();
	};
	let graph = Arc::clone(&run.graph);
	let step = (step * animator.speed).abs();
	// A trigger is there for all layers of a frame.
	let mut used: Vec<String> = Vec::new();
	for (at, (desc, layer)) in graph.layers.iter().zip(&mut state.layers).enumerate() {
		let get = |name: &str| value(Some(&graph), &animator.parameters, name);
		let now = &mut run.layers[at];
		if let Some(taken) = now.go_on(desc, layer.newest(), step, get) {
			let to = now.state;
			used.extend(triggers(&graph, taken).map(str::to_string));
			start_state(animator, &graph, desc, layer, to, (taken.fade, taken.in_step), loader);
		}
		layer.cover.weight = weight_of(desc, &graph, animator);
		if let (Some(newest), Some(state)) = (layer.playing.last_mut(), desc.states.get(run.layers[at].state)) {
			newest.speed = speed_of(state, &graph, animator);
		}
	}
	used
}

impl Loader<'_> {
	const fn variant(&self, additive: bool) -> Variant {
		match (additive, self.root_motion) {
			(true, _) => Variant::Additive,
			(false, true) => Variant::InPlace,
			(false, false) => Variant::Plain,
		}
	}

	/// The clips of `playing` are made for how it is played now.
	fn vary(&mut self, playing: &mut Playing, additive: bool) {
		let variant = self.variant(additive);
		if playing.variant != variant {
			rebind(playing, variant, &self.rig, self.model, self.cache, self.assets);
		}
	}

	/// The clips of `playing` get their user tracks.
	fn give_curves(&self, playing: &mut Playing) {
		let motion = Arc::clone(&playing.motion);
		for (clip, part) in motion.clips().into_iter().zip(&mut playing.parts) {
			part.curves = part.baked.as_ref().map_or_else(Vec::new, |baked| {
				self.tracks
					.iter()
					.flat_map(|tracks| tracks.iter())
					.filter(|track| track.clip == clip.clip)
					.filter_map(|track| {
						PartCurve::new(track, baked.duration)
							.map_err(|error| zenith_log::warn!("{error}"))
							.ok()
					})
					.collect()
			});
		}
	}

	/// `play` fades in on `layer`.
	fn start(&mut self, layer: &mut LayerState, play: Play<'_>, fade: f32) {
		let variant = self.variant(play.additive);
		// Only what is mixed with others has to know its steps.
		let stepped = play.stepped || !matches!(play.motion, Motion::Clip(_));
		let parts = play
			.motion
			.clips()
			.into_iter()
			.map(|clip| {
				let baked = self.cache.clip(self.assets, self.model, clip, variant);
				let found = match (&baked, self.feet) {
					(Some(baked), Some(feet)) if stepped && clip.steps.is_empty() && variant != Variant::Additive => {
						baked.steps(&self.rig.skeleton, &self.rig.rig.root, feet)
					}
					_ => clip.steps.clone(),
				};
				Part::new(baked, clip.speed, &found, self.rig.rig.joints.len())
			})
			.collect();
		let mut playing = Playing::new(Arc::new(play.motion), variant, parts, play.looping);
		playing.speed = play.speed;
		playing.match_speed = play.match_speed.cloned();
		playing.match_turn = play.match_turn.cloned();
		self.give_curves(&mut playing);
		if let Some(before) = layer.newest().filter(|before| play.in_step && !before.is_empty()) {
			playing.in_step_with(before);
		} else if play.backwards {
			playing.seek_ratio(1.0);
		}
		layer.start(playing, fade);
	}
}

/// The time goes on and the poses of the clips are mixed.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)] // a system
pub fn go_on(
	clock: Res<AnimationClock>,
	mut animated: Query<(
		Entity,
		&Animator,
		&mut AnimatorState,
		Option<&mut Transform>,
		Option<(&Locomotion, &LocomotionState)>,
		Option<&IsActive>,
	)>,
) {
	let step = clock.step;
	animated
		.par_iter_mut()
		.for_each(|(entity, animator, mut state, transform, body, is_active)| {
			if !active(is_active) {
				return;
			}
			let state = &mut *state;
			state.went = Moved::default();
			let Some(rig) = state.rig.clone() else {
				return;
			};
			let step = if animator.playing { step * animator.speed } else { 0.0 };
			if step.abs() <= 0.0 && !state.moved && !state.work.behind {
				return;
			}
			state.went = advance(animator, state, step);
			state.work.behind = true;
			// What was changed from outside is seen at once.
			state.work.due |= state.moved;
			let moved = body.map_or(state.went, |(body, now)| body.lets(now, state.went));
			if let Some(mut transform) = transform
				&& moved != Moved::default()
			{
				let way = transform.scale * moved.place.as_dvec3();
				let way = transform.orientation.as_dquat() * way;
				transform.position += way;
				transform.orientation = (transform.orientation * Quat::from_rotation_y(moved.yaw)).normalize();
			}
			if !state.work.due {
				return;
			}
			if let Err(error) = mix(state, &rig) {
				zenith_log::warn!("{entity} is not animated any more: {error}");
				state.rig = None;
				return;
			}
			state.fresh = true;
			state.moved = false;
			state.work.behind = false;
		});
}

/// The clips go on by `step` seconds. Returns the way the entity goes.
fn advance(animator: &Animator, state: &mut AnimatorState, step: f32) -> Moved {
	let mut moved = Moved::default();
	let happened = &mut state.happened;
	let graph = state.graph.as_ref().map(|run| &*run.graph);
	for layer in &mut state.layers {
		let of_layer = layer.go_on(
			step,
			|name| value(graph, &animator.parameters, name),
			|clip, part, passed, at_end| {
				let own = animator.events.iter().map(|of| (&of.clip, of.time, &of.name));
				let shared = graph.into_iter().flat_map(|graph| &graph.events);
				let told = own
					.chain(shared.map(|of| (&of.clip, of.time, &of.name)))
					.filter(|(of, time, _)| **of == clip.clip && is_passed(*time, passed, at_end));
				happened.extend(told.map(|(clip, _, name)| (clip.clone(), name.clone(), true)));
				if let Some(baked) = &part.baked {
					let duration = baked.duration.max(1e-3);
					#[allow(clippy::cast_precision_loss)] // a few
					let to = passed.now / duration + passed.loops as f32;
					for curve in &part.curves {
						let edges = curve.edges(passed.before / duration, to).into_iter();
						happened.extend(edges.map(|on| (clip.clip.clone(), curve.name.clone(), on)));
					}
				}
			},
		);
		// A layer for a part of the body does not carry it away.
		if layer.carries() {
			let weight = layer.weight();
			moved = Moved {
				place: moved.place.lerp(of_layer.place, weight),
				yaw: (of_layer.yaw - moved.yaw).mul_add(weight, moved.yaw),
			};
		}
	}
	moved
}

/// Whether a clip went over `moment`: from where it was (with it) to where it
/// is (without it, but at the end of a clip that stops there).
fn is_passed(moment: f32, passed: Passed, at_end: bool) -> bool {
	let Passed {
		before,
		now,
		loops,
		step,
	} = passed;
	if step > 0.0 {
		match loops {
			0 => moment >= before && (moment < now || at_end && before < now && moment <= now),
			1 => moment >= before || moment < now,
			_ => true,
		}
	} else if step < 0.0 {
		match loops {
			0 => moment <= before && (moment > now || at_end && before > now && moment >= now),
			-1 => moment <= before || moment > now,
			_ => true,
		}
	} else {
		false
	}
}

/// Reads the poses of the clips and mixes them.
fn mix(state: &mut AnimatorState, rig: &LoadedRig) -> zenith_error::ZResult<()> {
	for layer in &mut state.layers {
		layer.sample()?;
	}
	layers::mix(rig, &state.layers, &mut state.mixed)?;
	state.morphs.clear();
	for (target, morph) in rig.rig.morphs.iter().enumerate() {
		let value = state
			.layers
			.iter()
			.fold(morph.rest, |below, layer| layer.morph(target, below, morph.rest));
		state.morphs.push(value);
	}
	for (name, value) in &mut state.tracks {
		*value = layers::track(&state.layers, name);
	}
	Ok(())
}

/// What happened on all threads is told in one place.
pub fn tell(mut events: ResMut<AnimationEvents>, mut animated: Query<(Entity, &mut AnimatorState)>) {
	for (entity, mut state) in &mut animated {
		if !state.happened.is_empty() {
			events.0.extend(
				state
					.happened
					.drain(..)
					.map(|(clip, name, on)| AnimationEvent { entity, clip, name, on }),
			);
		}
	}
}

/// The mixed poses are bent to the goals and go to the renderer.
#[allow(clippy::needless_pass_by_value, clippy::type_complexity)] // a system
pub fn pose(
	clock: Res<AnimationClock>,
	mut animated: Query<(
		Entity,
		&mut AnimatorState,
		&mut Skeleton,
		&mut ModelPose,
		Option<&Ik>,
		Option<&Footing>,
		Placed,
		Option<&IsActive>,
	)>,
	ground: Option<Res<Ground>>,
	goals: Query<&Ik, With<AnimatorState>>,
	named: Query<(Entity, &Name, Placed, Option<&IsActive>)>,
	places: Places,
) {
	let step = clock.step;
	let targets = targets(&goals, &named, &places);
	let ground = ground.as_deref();
	animated.par_iter_mut().for_each(
		|(entity, mut state, mut skeleton, mut out, ik, footing, placed, is_active)| {
			if !active(is_active) {
				return;
			}
			let state = &mut *state;
			let Some(rig) = state.rig.clone() else {
				// The model is drawn as it is.
				if !out.bones.is_empty() || !out.morphs.is_empty() {
					*out = ModelPose::default();
					*skeleton = Skeleton::default();
				}
				return;
			};
			state.work.waited += step;
			if !state.work.due {
				return;
			}
			let step = std::mem::take(&mut state.work.waited);
			let ik = ik.filter(|_| state.work.detail.ik);
			let footing = footing.filter(|_| state.work.detail.ik);
			let goals = ik.map_or(&[][..], |ik| &ik.goals);
			let footing = footing
				.zip(ground)
				.and_then(|(footing, ground)| Some((footing, ground, state.feet?)));
			if !state.fresh && goals.is_empty() && footing.is_none() {
				return;
			}
			state.fresh = false;

			let joints = match bend(state, &rig, (entity, places.of(placed)), footing, goals, &targets, step) {
				Ok(joints) => joints,
				Err(error) => {
					zenith_log::warn!("A pose cannot be made: {error}");
					return;
				}
			};
			let (rig, joints) = rig.whole(joints);
			// The renderer sees that nothing moved by the pose being the same
			// one.
			if out.bones.len() != rig.rig.bones.len()
				|| skeleton.joints != joints
				|| *out.morphs != *state.morphs
				|| !skeleton.rig.as_ref().is_some_and(|before| Arc::ptr_eq(before, &rig))
			{
				*out = ModelPose {
					bones: rig.rig.bones.iter().map(|bone| bone.matrix(&joints)).collect(),
					morphs: state.morphs.as_slice().into(),
				};
				skeleton.joints = joints;
				skeleton.rig = Some(rig);
			}
		},
	);
}

/// Where the entities are that goals name, by their name.
fn targets(
	goals: &Query<&Ik, With<AnimatorState>>,
	named: &Query<(Entity, &Name, Placed, Option<&IsActive>)>,
	places: &Places,
) -> HashMap<String, DVec3> {
	let mut wanted: HashMap<&str, Option<(Entity, DVec3)>> = HashMap::new();
	for goal in goals.iter().flat_map(|ik| &ik.goals) {
		if let Target::Named(name) = &goal.target {
			wanted.insert(name, None);
		}
	}
	if wanted.is_empty() {
		return HashMap::new();
	}
	for (entity, name, placed, is_active) in named {
		if let Some(found) = wanted.get_mut(name.name.as_str())
			&& active(is_active)
			&& found.is_none_or(|(first, _)| entity < first)
		{
			*found = Some((entity, places.of(placed).position));
		}
	}
	wanted
		.into_iter()
		.filter_map(|(name, found)| Some((name.to_string(), found?.1)))
		.collect()
}

/// The mixed pose of `state`, bent to `goals`: the joints in the space of the
/// model.
fn bend(
	state: &mut AnimatorState,
	rig: &LoadedRig,
	(entity, place): (Entity, Place),
	footing: Option<(&Footing, &Ground, [usize; 2])>,
	goals: &[Goal],
	targets: &HashMap<String, DVec3>,
	step: f32,
) -> zenith_error::ZResult<Vec<Mat4>> {
	if footing.is_none() {
		state.footing = FootingState::default();
	}
	if goals.is_empty() && footing.is_none() {
		state.goals.clear();
		let mut joints = Vec::new();
		rig.skeleton.to_model(&state.mixed, &rig.rig.root, &mut joints)?;
		return Ok(joints);
	}
	let mut bent = Bent::new(rig, state.mixed.clone())?;
	// The hips move, and everything with them: before the hands reach for
	// something.
	if let Some((footing, ground, feet)) = footing {
		let by_track = state.by_track(footing.weight_track.as_ref());
		footing::stand(
			&mut bent,
			footing,
			&mut state.footing,
			feet,
			ground,
			(entity, &place),
			step,
			by_track,
		)?;
	}
	let back = place.linear.inverse();
	state.goals.resize(goals.len(), GoalState::default());
	for (at, goal) in goals.iter().enumerate() {
		let in_model = |target: DVec3| (back * (target - place.position)).as_vec3();
		let target = match &goal.target {
			Target::Place(target) => Some(in_model(*target)),
			Target::Named(name) => targets.get(name).copied().map(in_model),
			Target::Joint { joint, offset } => rig.joint(joint).map(|joint| {
				let joint = bent.joint(joint);
				joint.w_axis.truncate() + turn_of(&joint) * *offset
			}),
		};
		let target = target.filter(|target| target.is_finite());
		let weight = goal.weight * state.by_track(goal.weight_track.as_ref());
		let state = &mut state.goals[at];
		state.met = state.follow(target, weight, goal.fade, step);
		if let Some((target, weight)) = state.met {
			ik::meet(&mut bent, state, &goal.joint, &goal.kind, target, weight, step)?;
		}
	}
	Ok(bent.joints)
}
