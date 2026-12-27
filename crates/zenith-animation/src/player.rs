//! The systems: the time of the clips goes on, their poses are mixed
//! ([`play`]), bent to the goals and given to the renderer ([`pose`]).

use std::sync::Arc;

use bevy_ecs::{
	change_detection::{DetectChanges, Ref},
	component::Component,
	entity::Entity,
	query::{Or, With, Without},
	resource::Resource,
	system::{Commands, Query, Res, ResMut},
};
use glam::{Mat4, Quat, Vec3};
use zenith_components::{IsActive, Name, Time, Transform};
use zenith_renderer::{
	ProjectRes,
	assets::{AssetId, AssetRegistry, import::rig::sample},
	components::{Model, Pose as ModelPose},
	places::{Placed, Places},
};

use crate::{
	clip::{Baked, Motion, Variant},
	components::{Animator, GoalKind, Ik, Layer, Target},
	ozz::{self, Look, Pose, Reach, Sampler},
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
pub struct AnimationClock(Option<f64>);

/// A clip that is played, or fades out under a newer one.
struct Playing {
	clip: String,
	source: AssetId,
	variant: Variant,
	/// `None`: nothing is played, or the clip is not there.
	baked: Option<Arc<Baked>>,
	sampler: Sampler,
	pose: Pose,
	/// In seconds from the start of the clip.
	time: f32,
	/// How long it is there, and how long it takes to be there fully.
	age: f32,
	fade: f32,
	speed: f32,
	looping: bool,
}

impl Playing {
	/// How much of it covers the clips before it, 0 to 1.
	fn presence(&self) -> f32 {
		if self.fade <= 0.0 || self.age >= self.fade {
			return 1.0;
		}
		let part = (self.age / self.fade).clamp(0.0, 1.0);
		part * part * 2.0f32.mul_add(-part, 3.0)
	}
}

#[derive(Default)]
struct LayerState {
	/// The newest is the last.
	playing: Vec<Playing>,
	/// The mask of the layer, and the weight it gives each joint.
	mask: Vec<String>,
	joints: Vec<f32>,
}

impl LayerState {
	/// How much each of the clips has in the layer; the sum is 1.
	fn shares(&self) -> Vec<f32> {
		let mut left = 1.0;
		let mut shares: Vec<f32> = self
			.playing
			.iter()
			.rev()
			.map(|playing| {
				let share = left * playing.presence();
				left -= share;
				share
			})
			.collect();
		// Nothing is under the oldest.
		if let Some(oldest) = shares.last_mut() {
			*oldest += left;
		}
		shares.reverse();
		shares
	}
}

/// Where the clips of an [`Animator`] are. The systems add it.
#[derive(Component, Default)]
pub struct AnimatorState {
	model: Option<AssetId>,
	generation: u64,
	rig: Option<Arc<LoadedRig>>,
	layers: Vec<LayerState>,
	mixed: Pose,
	morphs: Vec<f32>,
	/// The pose was mixed anew and the renderer does not have it yet.
	fresh: bool,
	/// The time was set from outside.
	moved: bool,
}

impl AnimatorState {
	/// Where the clip of `layer` is, in seconds from its start.
	pub fn time(&self, layer: usize) -> Option<f32> {
		self.newest(layer).map(|playing| playing.time)
	}

	/// How long the clip of `layer` is, in seconds.
	pub fn duration(&self, layer: usize) -> Option<f32> {
		self.newest(layer)?.baked.as_ref().map(|baked| baked.duration)
	}

	/// The clip of `layer` does not loop and is at its end.
	pub fn is_finished(&self, layer: usize) -> bool {
		self.newest(layer).is_some_and(|playing| {
			let duration = playing.baked.as_ref().map_or(0.0, |baked| baked.duration);
			!playing.looping
				&& if playing.speed < 0.0 {
					playing.time <= 0.0
				} else {
					playing.time >= duration
				}
		})
	}

	/// Goes to `time` in the clip of `layer`. No events are told and no way is
	/// gone.
	pub fn seek(&mut self, layer: usize, time: f32) {
		if let Some(playing) = self.layers.get_mut(layer).and_then(|layer| layer.playing.last_mut()) {
			let duration = playing.baked.as_ref().map_or(0.0, |baked| baked.duration);
			playing.time = time.clamp(0.0, duration);
			self.moved = true;
		}
	}

	fn newest(&self, layer: usize) -> Option<&Playing> {
		self.layers.get(layer)?.playing.last()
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

fn active(is_active: Option<&IsActive>) -> bool {
	is_active.is_none_or(IsActive::is_active)
}

/// The time goes on and the poses of the clips are mixed.
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments, clippy::type_complexity)] // a system
pub fn play(
	time: Option<Res<Time>>,
	project: Option<Res<ProjectRes>>,
	registry: Option<Res<AssetRegistry>>,
	mut cache: ResMut<RigCache>,
	mut clock: ResMut<AnimationClock>,
	mut events: ResMut<AnimationEvents>,
	mut animated: Query<(
		Entity,
		&Model,
		Ref<Animator>,
		&mut AnimatorState,
		Option<&mut Transform>,
		Option<&IsActive>,
	)>,
) {
	events.0.clear();
	// A frame can be drawn without the game going on, and the game can take
	// two steps for one frame: only the clock of the world counts.
	let now = time.map_or(0.0, |time| time.elapsed);
	#[allow(clippy::cast_possible_truncation)] // the time of a frame
	let step = clock
		.0
		.replace(now)
		.map_or(0.0, |before| (now - before).max(0.0) as f32);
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

	for (entity, model, animator, mut state, transform, is_active) in &mut animated {
		if !active(is_active) {
			continue;
		}
		let state = &mut *state;
		if state.model != Some(model.mesh) || state.generation != cache.generation {
			// The clips stay where they are when a model is read again.
			if state.model != Some(model.mesh) {
				state.layers.clear();
			}
			state.rig = cache.rig(assets, model.mesh);
			// It is not there yet: another try with the next frame.
			state.model = (state.rig.is_some() || assets.project.is_some()).then_some(model.mesh);
			state.generation = cache.generation;
			for layer in &mut state.layers {
				layer.mask.clear();
				layer.joints.clear();
				for playing in &mut layer.playing {
					playing.baked = cache.clip(assets, model.mesh, playing.source, &playing.clip, playing.variant);
					playing.sampler = Sampler::new(state.rig.as_ref().map_or(0, |rig| rig.rig.joints.len()));
				}
			}
			state.moved = true;
		}
		let Some(rig) = state.rig.clone() else {
			continue;
		};
		let step = if animator.playing { step * animator.speed } else { 0.0 };
		let still = step.abs() <= 0.0 && !animator.is_changed() && !state.moved;
		if still {
			continue;
		}

		choose_clips(&animator, state, &rig, |source, clip, variant| {
			cache.clip(assets, model.mesh, source.unwrap_or(model.mesh), clip, variant)
		});
		let motion = go_on(entity, &animator, state, step, &mut events.0);
		if let Some(mut transform) = transform
			&& motion != Motion::default()
		{
			let way = transform.scale * motion.place.as_dvec3();
			let way = transform.orientation.as_dquat() * way;
			transform.position += way;
			transform.orientation = (transform.orientation * Quat::from_rotation_y(motion.yaw)).normalize();
		}
		if let Err(error) = mix(&animator, state, &rig) {
			zenith_log::warn!("{entity} is not animated any more: {error}");
			state.rig = None;
			continue;
		}
		state.fresh = true;
		state.moved = false;
	}
}

/// The layers of `state` become those of `animator`: a clip that is new there
/// starts to fade in.
fn choose_clips(
	animator: &Animator,
	state: &mut AnimatorState,
	rig: &LoadedRig,
	mut find: impl FnMut(Option<AssetId>, &str, Variant) -> Option<Arc<Baked>>,
) {
	state.layers.resize_with(animator.layers.len(), LayerState::default);
	for (layer, of) in state.layers.iter_mut().zip(&animator.layers) {
		if layer.mask != of.mask || layer.joints.is_empty() {
			layer.joints = masked(rig, &of.mask);
			layer.mask.clone_from(&of.mask);
		}
		let variant = match (of.additive, animator.root_motion) {
			(true, _) => Variant::Additive,
			(false, true) => Variant::InPlace,
			(false, false) => Variant::Plain,
		};
		let source = of.source.or(state.model);
		if let Some(newest) = layer.playing.last_mut()
			&& newest.clip == of.clip
			&& (Some(newest.source) == source || newest.clip.is_empty())
		{
			newest.speed = of.speed;
			newest.looping = of.looping;
			if newest.variant != variant {
				newest.variant = variant;
				newest.baked = (!of.clip.is_empty())
					.then(|| find(of.source, &of.clip, variant))
					.flatten();
			}
			continue;
		}
		let Some(source) = source else {
			continue;
		};
		let baked = (!of.clip.is_empty())
			.then(|| find(of.source, &of.clip, variant))
			.flatten();
		layer.playing.push(Playing {
			time: match &baked {
				Some(baked) if animator.speed * of.speed < 0.0 => baked.duration,
				_ => 0.0,
			},
			clip: of.clip.clone(),
			source,
			variant,
			baked,
			sampler: Sampler::new(rig.rig.joints.len()),
			pose: Pose::default(),
			age: 0.0,
			// The first one is there at once.
			fade: if layer.playing.is_empty() { 0.0 } else { of.fade },
			speed: of.speed,
			looping: of.looping,
		});
	}
}

/// The weight of each joint for a mask; nothing for all of them.
fn masked(rig: &LoadedRig, mask: &[String]) -> Vec<f32> {
	if mask.is_empty() {
		return Vec::new();
	}
	let mut weights: Vec<f32> = Vec::with_capacity(rig.rig.joints.len());
	for joint in &rig.rig.joints {
		let above = joint
			.parent
			.and_then(|parent| weights.get(parent))
			.is_some_and(|weight| *weight > 0.0);
		weights.push(if above || mask.contains(&joint.name) { 1.0 } else { 0.0 });
	}
	weights
}

/// `time` after `step` seconds, and how often it went over the end of the clip
/// (under 0: over the start).
fn after(time: f32, step: f32, duration: f32, looping: bool) -> (f32, i32) {
	let next = time + step;
	if duration <= 0.0 {
		return (0.0, 0);
	}
	if !looping {
		return (next.clamp(0.0, duration), 0);
	}
	#[allow(clippy::cast_possible_truncation)] // as many loops as fit in a frame
	let loops = (next / duration).floor() as i32;
	(next.rem_euclid(duration).min(duration), loops)
}

/// The clips go on by `step` seconds. Returns the way the entity goes.
fn go_on(
	entity: Entity,
	animator: &Animator,
	state: &mut AnimatorState,
	step: f32,
	events: &mut Vec<AnimationEvent>,
) -> Motion {
	let mut motion = Motion::default();
	for (layer, of) in state.layers.iter_mut().zip(&animator.layers) {
		for playing in &mut layer.playing {
			playing.age += step.abs();
		}
		// What is covered fully is gone.
		if let Some(top) = layer.playing.iter().rposition(|playing| playing.presence() >= 1.0) {
			layer.playing.drain(..top);
		}
		let shares = layer.shares();
		let mut of_layer = Motion::default();
		let newest = layer.playing.len().saturating_sub(1);
		for (at, (playing, share)) in layer.playing.iter_mut().zip(shares).enumerate() {
			let Some(baked) = &playing.baked else {
				continue;
			};
			let before = playing.time;
			let (time, loops) = after(before, step * playing.speed, baked.duration, playing.looping);
			playing.time = time;
			if playing.variant == Variant::InPlace {
				let way = baked.travel(before, time, loops);
				of_layer.place += way.place * share;
				of_layer.yaw = way.yaw.mul_add(share, of_layer.yaw);
			}
			if at == newest {
				let told = animator.events.iter().filter(|event| {
					event.clip == playing.clip && is_passed(event.time, before, time, loops, step * playing.speed)
				});
				events.extend(told.map(|event| AnimationEvent {
					entity,
					clip: event.clip.clone(),
					name: event.name.clone(),
				}));
			}
		}
		// A layer for a part of the body does not carry it away.
		if !of.additive && layer.joints.is_empty() && layer.playing.iter().any(|playing| playing.baked.is_some()) {
			let weight = of.weight.clamp(0.0, 1.0);
			motion = Motion {
				place: motion.place.lerp(of_layer.place, weight),
				yaw: (of_layer.yaw - motion.yaw).mul_add(weight, motion.yaw),
			};
		}
	}
	motion
}

/// Whether a clip that went from `before` to `now` went over `moment`: from
/// the first (with it) to the second (without it).
fn is_passed(moment: f32, before: f32, now: f32, loops: i32, step: f32) -> bool {
	if step > 0.0 {
		match loops {
			0 => moment >= before && moment < now,
			1 => moment >= before || moment < now,
			_ => true,
		}
	} else if step < 0.0 {
		match loops {
			0 => moment <= before && moment > now,
			-1 => moment <= before || moment > now,
			_ => true,
		}
	} else {
		false
	}
}

/// Reads the poses of the clips and mixes them.
fn mix(animator: &Animator, state: &mut AnimatorState, rig: &LoadedRig) -> zenith_error::ZResult<()> {
	for playing in state.layers.iter_mut().flat_map(|layer| &mut layer.playing) {
		if let Some(baked) = &playing.baked {
			baked.sample(&mut playing.sampler, playing.time, &mut playing.pose)?;
		}
	}

	let joints = rig.rig.joints.len();
	// How much of each joint the layers above leave over.
	let mut left = vec![1.0_f32; joints];
	let mut covering: Vec<ozz::Layer<'_>> = Vec::new();
	let mut added: Vec<ozz::Layer<'_>> = Vec::new();
	// All joints have the same weights: the library has a faster way.
	let even = state.layers.iter().all(|layer| layer.joints.is_empty());
	for (layer, of) in state.layers.iter().zip(&animator.layers).rev() {
		let weight = of.weight.clamp(0.0, 1.0);
		let shares = layer.shares();
		let mut covered = 0.0;
		for (playing, share) in layer.playing.iter().zip(shares) {
			if playing.baked.is_none() || share * weight <= 0.0 {
				continue;
			}
			let of_joint = |joint: usize| layer.joints.get(joint).copied().unwrap_or(1.0);
			if of.additive {
				added.push(ozz::Layer {
					pose: &playing.pose,
					weight: share * weight,
					joints: (!layer.joints.is_empty()).then(|| layer.joints.clone()),
				});
				continue;
			}
			covered += share;
			covering.push(if even {
				ozz::Layer {
					pose: &playing.pose,
					weight: share * weight * left.first().copied().unwrap_or(1.0),
					joints: None,
				}
			} else {
				ozz::Layer {
					pose: &playing.pose,
					weight: share * weight,
					joints: Some(left.iter().enumerate().map(|(at, left)| left * of_joint(at)).collect()),
				}
			});
		}
		if !of.additive {
			for (at, left) in left.iter_mut().enumerate() {
				*left *= (covered * weight).mul_add(-layer.joints.get(at).copied().unwrap_or(1.0), 1.0);
			}
		}
	}
	// What is added is added from the first layer up.
	added.reverse();
	rig.skeleton.blend(&covering, &added, &mut state.mixed)?;

	state.morphs.clear();
	for (target, morph) in rig.rig.morphs.iter().enumerate() {
		let mut value = morph.rest;
		for (layer, of) in state.layers.iter().zip(&animator.layers) {
			value = mix_morph(layer, of, target, value, morph.rest);
		}
		state.morphs.push(value);
	}
	Ok(())
}

/// How much the morph target `target` is on with `layer` over `below`.
fn mix_morph(layer: &LayerState, of: &Layer, target: usize, below: f32, rest: f32) -> f32 {
	let tracks: Vec<_> = layer
		.playing
		.iter()
		.map(|playing| playing.baked.as_ref().and_then(|baked| baked.morphs.get(&target)))
		.collect();
	if tracks.iter().all(Option::is_none) {
		return below;
	}
	let weight = of.weight.clamp(0.0, 1.0);
	let mut value = 0.0;
	for ((playing, share), track) in layer.playing.iter().zip(layer.shares()).zip(tracks) {
		let line = |a: f32, b: f32, t: f32| (b - a).mul_add(t, a);
		let now = track.and_then(|keys| sample(keys, playing.time, line));
		let first = track.and_then(|keys| keys.first()).map_or(0.0, |(_, value)| *value);
		let now = if of.additive {
			now.map_or(0.0, |now| now - first)
		} else {
			now.unwrap_or(rest)
		};
		value = share.mul_add(now, value);
	}
	if of.additive {
		value.mul_add(weight, below)
	} else {
		(value - below).mul_add(weight, below)
	}
}

/// The mixed poses are bent to the goals and go to the renderer.
#[allow(clippy::needless_pass_by_value)] // a system
pub fn pose(
	mut animated: Query<(
		&mut AnimatorState,
		&mut Skeleton,
		&mut ModelPose,
		Option<&Ik>,
		Placed,
		Option<&IsActive>,
	)>,
	named: Query<(Entity, &Name, Placed, Option<&IsActive>)>,
	places: Places,
) {
	for (mut state, mut skeleton, mut out, ik, placed, is_active) in &mut animated {
		if !active(is_active) {
			continue;
		}
		let Some(rig) = state.rig.clone() else {
			// The model is drawn as it is.
			if !out.bones.is_empty() || !out.morphs.is_empty() {
				*out = ModelPose::default();
				*skeleton = Skeleton::default();
			}
			continue;
		};
		let goals = ik.map_or(&[][..], |ik| &ik.goals);
		if !state.fresh && goals.is_empty() {
			continue;
		}
		state.fresh = false;

		let mut joints = Vec::new();
		let mut local = None;
		let mut bent = rig.skeleton.to_model(&state.mixed, &rig.rig.root, &mut joints);
		if !goals.is_empty() {
			let place = places.of(placed);
			let back = place.linear.inverse();
			let pose = local.insert(state.mixed.clone());
			for goal in goals {
				let target = match &goal.target {
					Target::Place(target) => *target,
					Target::Named(name) => {
						let target = named
							.iter()
							.filter(|(_, of, _, is_active)| of.name == *name && active(*is_active))
							.min_by_key(|(entity, ..)| *entity);
						let Some((_, _, target, _)) = target else {
							continue;
						};
						places.of(target).position
					}
				};
				let target = (back * (target - place.position)).as_vec3();
				if target.is_finite()
					&& bend(
						&rig,
						pose,
						&joints,
						&goal.joint,
						goal.kind,
						target,
						goal.weight.clamp(0.0, 1.0),
					) {
					bent = bent.and_then(|()| rig.skeleton.to_model(pose, &rig.rig.root, &mut joints));
				}
			}
		}
		if let Err(error) = bent {
			zenith_log::warn!("A pose cannot be made: {error}");
			continue;
		}

		// The renderer sees that nothing moved by the pose being the same one.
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
	}
}

/// Turns the joints of `pose` for a goal. `false`: nothing to turn.
fn bend(
	rig: &LoadedRig,
	pose: &mut Pose,
	joints: &[Mat4],
	joint: &str,
	kind: GoalKind,
	target: Vec3,
	weight: f32,
) -> bool {
	let Some(end) = rig.joint(joint) else {
		return false;
	};
	let at = |joint: usize| joints.get(joint).copied().unwrap_or_default();
	match kind {
		GoalKind::Reach { pole, soften } => {
			let Some((middle, start)) = rig.rig.joints[end]
				.parent
				.and_then(|middle| Some((middle, rig.rig.joints[middle].parent?)))
			else {
				return false;
			};
			let turns = ozz::reach(&Reach {
				start: at(start),
				middle: at(middle),
				end: at(end),
				target,
				pole: Vec3::from_array(pole),
				soften,
				weight,
			});
			let Some((of_start, of_middle)) = turns else {
				return false;
			};
			pose.turn(start, of_start);
			pose.turn(middle, of_middle);
		}
		GoalKind::Look { forward, up } => {
			let Some(turn) = ozz::look(&Look {
				joint: at(end),
				target,
				forward: Vec3::from_array(forward),
				up: Vec3::from_array(up),
				weight,
			}) else {
				return false;
			};
			pose.turn(end, turn);
		}
	}
	true
}
