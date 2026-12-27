//! The systems: what is played is chosen ([`choose`]), the time goes on and the
//! poses are mixed ([`go_on`]), and they are bent to the goals and given to the
//! renderer ([`pose`]).
//!
//! The last two work on many entities at once, on all threads. What they share
//! is only read; the one that reads files is alone.

use std::{collections::HashMap, sync::Arc};

use bevy_ecs::{
	change_detection::{DetectChanges, Ref},
	component::Component,
	entity::Entity,
	query::{Or, With, Without},
	resource::Resource,
	system::{Commands, Query, Res, ResMut},
};
use glam::{DVec3, Mat4, Quat, Vec3};
use zenith_components::{IsActive, Name, Time, Transform};
use zenith_renderer::{
	ProjectRes,
	assets::{AssetId, AssetRegistry},
	components::{Model, Pose as ModelPose},
	places::{Place, Placed, Places},
};

use crate::{
	clip::{Motion as Moved, Variant},
	components::{Animator, Goal, Ik, Layer, Target},
	footing::{self, Footing, FootingState, Ground},
	ik::{self, Bent, GoalState},
	layers::{self, Cover, LayerState},
	locomotion::{Locomotion, LocomotionState},
	motion::Motion,
	ozz::Pose,
	playing::{Part, Passed, Playing},
	rigs::{Assets, LoadedRig, RigCache},
};

/// A clip got to a moment one of the [`ClipEvent`](crate::ClipEvent)s of its
/// animator waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationEvent {
	/// The entity of the animator.
	pub entity: Entity,
	pub clip: String,
	pub name: String,
}

/// What happened in the clips since the last frame. The systems of the game
/// read it; it is emptied when the animation goes on.
#[derive(Resource, Clone, Debug, Default)]
pub struct AnimationEvents(pub Vec<AnimationEvent>);

/// The time the animation is at.
#[derive(Resource, Default)]
pub struct AnimationClock {
	now: Option<f64>,
	/// How long the frame is, in seconds.
	step: f32,
}

impl AnimationClock {
	/// How long the frame is, in seconds.
	pub const fn step(&self) -> f32 {
		self.step
	}
}

/// Where the clips of an [`Animator`] are. The systems add it.
#[derive(Component, Default)]
pub struct AnimatorState {
	model: Option<AssetId>,
	generation: u64,
	rig: Option<Arc<LoadedRig>>,
	layers: Vec<LayerState>,
	goals: Vec<GoalState>,
	footing: FootingState,
	/// What the clips went over the ground in this frame.
	went: Moved,
	mixed: Pose,
	morphs: Vec<f32>,
	/// The clip and the name of what happened in this frame.
	happened: Vec<(String, String)>,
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
}

/// The clips the animators name are found, and those that are new start.
#[allow(clippy::needless_pass_by_value)] // a system
pub fn choose(
	project: Option<Res<ProjectRes>>,
	registry: Option<Res<AssetRegistry>>,
	mut cache: ResMut<RigCache>,
	mut animated: Query<(&Model, Ref<Animator>, &mut AnimatorState, Option<&IsActive>)>,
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
	for (model, animator, mut state, is_active) in &mut animated {
		if !active(is_active) {
			continue;
		}
		let bound = state.model == Some(model.mesh) && state.generation == cache.generation;
		if bound && !animator.is_changed() {
			continue;
		}
		let state = &mut *state;
		if !bound {
			bind(state, model.mesh, &mut cache, assets);
		}
		let Some(rig) = state.rig.clone() else {
			continue;
		};
		choose_clips(&animator, state, &rig, model.mesh, &mut cache, assets);
		state.moved = true;
	}
}

/// `state` is for the rig of `model` from now on.
fn bind(state: &mut AnimatorState, model: AssetId, cache: &mut RigCache, assets: Assets<'_>) {
	// The clips stay where they are when a model is read again.
	if state.model != Some(model) {
		state.layers.clear();
		state.goals.clear();
	}
	state.rig = cache.rig(assets, model);
	// It is not there yet: another try with the next frame.
	state.model = (state.rig.is_some() || assets.project.is_some()).then_some(model);
	state.generation = cache.generation;
	let Some(rig) = &state.rig else {
		return;
	};
	for layer in &mut state.layers {
		layer.remask(rig);
		for playing in &mut layer.playing {
			let motion = Arc::clone(&playing.motion);
			let clips = motion.clips();
			let variant = playing.variant;
			playing.rebind(rig.rig.joints.len(), |at| {
				cache.clip(assets, model, clips.get(at)?, variant)
			});
		}
	}
}

/// The layers of `state` become those of `animator`: a motion that is new there
/// starts to fade in.
fn choose_clips(
	animator: &Animator,
	state: &mut AnimatorState,
	rig: &LoadedRig,
	model: AssetId,
	cache: &mut RigCache,
	assets: Assets<'_>,
) {
	let feet = rig.feet(animator.feet.as_ref());
	state.layers.resize_with(animator.layers.len(), LayerState::default);
	for (layer, of) in state.layers.iter_mut().zip(&animator.layers) {
		layer.cover_as(
			rig,
			&Cover {
				weight: of.weight,
				weight_fade: of.weight_fade,
				additive: of.additive,
				model_space: of.model_space,
				mask: of.mask.clone(),
			},
		);
		let variant = match (of.additive, animator.root_motion) {
			(true, _) => Variant::Additive,
			(false, true) => Variant::InPlace,
			(false, false) => Variant::Plain,
		};
		if let Some(newest) = layer.playing.last_mut()
			&& of.is_playing(&newest.motion)
		{
			newest.speed = of.speed;
			newest.match_speed.clone_from(&of.match_speed);
			newest.set_looping(of.looping);
			if newest.variant != variant {
				newest.variant = variant;
				let motion = Arc::clone(&newest.motion);
				let clips = motion.clips();
				newest.rebind(rig.rig.joints.len(), |at| {
					cache.clip(assets, model, clips.get(at)?, variant)
				});
			}
			continue;
		}
		let mut playing = begin(of.plays(), variant, of, rig, model, feet, cache, assets);
		playing.speed = of.speed;
		playing.match_speed.clone_from(&of.match_speed);
		if let Some(turn) = &of.match_turn {
			playing.turn_by(animator.get(turn).to_radians());
		}
		if let Some(before) = layer.newest().filter(|before| of.in_step && !before.is_empty()) {
			playing.in_step_with(before);
		} else if animator.speed * of.speed < 0.0 {
			playing.seek_ratio(1.0);
		}
		layer.start(playing, of.fade);
	}
}

/// `motion`, ready to be played from its start.
#[allow(clippy::too_many_arguments)]
fn begin(
	motion: Motion,
	variant: Variant,
	of: &Layer,
	rig: &LoadedRig,
	model: AssetId,
	feet: Option<[usize; 2]>,
	cache: &mut RigCache,
	assets: Assets<'_>,
) -> Playing {
	// Only what is mixed with others has to know its steps.
	let steps = of.in_step || !matches!(motion, Motion::Clip(_));
	let parts = motion
		.clips()
		.into_iter()
		.map(|clip| {
			let baked = cache.clip(assets, model, clip, variant);
			let found = match (&baked, feet) {
				(Some(baked), Some(feet)) if steps && clip.steps.is_empty() && variant != Variant::Additive => {
					baked.steps(&rig.skeleton, &rig.rig.root, feet)
				}
				_ => clip.steps.clone(),
			};
			Part::new(baked, clip.speed, &found, rig.rig.joints.len())
		})
		.collect();
	Playing::new(Arc::new(motion), variant, parts, of.looping)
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
			if step.abs() <= 0.0 && !state.moved {
				return;
			}
			state.went = advance(animator, state, step);
			let moved = body.map_or(state.went, |(body, now)| body.lets(now, state.went));
			if let Some(mut transform) = transform
				&& moved != Moved::default()
			{
				let way = transform.scale * moved.place.as_dvec3();
				let way = transform.orientation.as_dquat() * way;
				transform.position += way;
				transform.orientation = (transform.orientation * Quat::from_rotation_y(moved.yaw)).normalize();
			}
			if let Err(error) = mix(state, &rig) {
				zenith_log::warn!("{entity} is not animated any more: {error}");
				state.rig = None;
				return;
			}
			state.fresh = true;
			state.moved = false;
		});
}

/// The clips go on by `step` seconds. Returns the way the entity goes.
fn advance(animator: &Animator, state: &mut AnimatorState, step: f32) -> Moved {
	let mut moved = Moved::default();
	let happened = &mut state.happened;
	for layer in &mut state.layers {
		let of_layer = layer.go_on(
			step,
			|name| animator.get(name),
			|clip, passed, at_end| {
				let told = animator
					.events
					.iter()
					.filter(|event| event.clip == clip.clip && is_passed(event.time, passed, at_end));
				happened.extend(told.map(|event| (event.clip.clone(), event.name.clone())));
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
					.map(|(clip, name)| AnimationEvent { entity, clip, name }),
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
		&Animator,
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
		|(entity, animator, mut state, mut skeleton, mut out, ik, footing, placed, is_active)| {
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
			let goals = ik.map_or(&[][..], |ik| &ik.goals);
			let footing = footing
				.zip(ground)
				.and_then(|(footing, ground)| Some((footing, ground, rig.feet(animator.feet.as_ref())?)));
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
		footing::stand(
			&mut bent,
			footing,
			&mut state.footing,
			feet,
			ground,
			(entity, &place),
			step,
		)?;
	}
	let back = place.linear.inverse();
	state.goals.resize(goals.len(), GoalState::default());
	for (goal, state) in goals.iter().zip(&mut state.goals) {
		let target = match &goal.target {
			Target::Place(target) => Some(*target),
			Target::Named(name) => targets.get(name).copied(),
		};
		let target = target
			.map(|target| (back * (target - place.position)).as_vec3())
			.filter(|target| target.is_finite());
		if let Some((target, weight)) = state.follow(target, goal.weight, goal.fade, step) {
			ik::meet(&mut bent, state, &goal.joint, &goal.kind, target, weight, step)?;
		}
	}
	Ok(bent.joints)
}
