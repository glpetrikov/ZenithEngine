//! Skeletal animation: from the clips of a model and the time to the pose it
//! is drawn in. The plan is in `docs/renderer-plan.md`, stage 28.
//!
//! An entity with a `Model` gets an [`Animator`], which names the clips to
//! play and how they are mixed, and an [`Ik`] if its hands and feet have to
//! get to places of the world. The systems turn them into a `Pose`, which the
//! renderer draws the model in; it knows nothing of clips.
//!
//! A host registers the components, gives the world what the systems need and
//! puts them in front of the renderer:
//!
//! ```ignore
//! zenith_animation::register_components(world.registry_mut());
//! zenith_animation::install(&mut world);
//! let mut render = zenith_renderer::schedule();
//! zenith_animation::add_systems(&mut render);
//! ```
//!
//! The clips go on with the `Time` of the world: when the game stands still
//! they do too, and the first pose is there without it.

mod attach;
mod clip;
mod components;
mod curves;
mod debug;
mod footing;
pub mod graph;
mod ik;
mod layers;
mod locomotion;
mod lod;
mod mask;
mod motion;
mod ozz;
mod player;
mod playing;
pub mod retarget;
mod rigs;
mod spring;
mod states;
mod thin;

pub use attach::AttachTo;
use bevy_ecs::{
	schedule::{IntoScheduleConfigs, Schedule, SystemSet, common_conditions::resource_exists},
	world::World,
};
use bevy_tasks::{ComputeTaskPool, TaskPool};
pub use components::{Aim, Animator, ChainJoint, ClipEvent, Goal, GoalKind, Ik, Layer, Target};
pub use curves::{TrackValue, UserTrack};
pub use debug::{AnimationDebug, Show, ShowAnimation};
pub use footing::{Footing, Ground, GroundHit, GroundRay};
pub use graph::AnimatorGraph;
pub use locomotion::{Drive, Locomotion, LocomotionState, parameter};
pub use lod::{AnimationLod, Detail};
pub use mask::MaskJoint;
pub use motion::{ClipRef, Line, LinePoint, Motion, Plane, PlanePoint};
pub use player::{AnimationClock, AnimationEvent, AnimationEvents, AnimatorState, Skeleton};
pub use retarget::Retarget;
pub use rigs::RigCache;
pub use thin::Tolerance;
use zenith_registry::ComponentRegistry;
use zenith_renderer::RenderSet;
use zenith_types::Version;

/// The step of the schedule in which the poses of the frame are made.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnimationSet;

/// Gives `registry` the components that are saved.
pub fn register_components(registry: &mut ComponentRegistry) {
	let version = Version::new(1, 0, 0);
	registry.register::<Animator>("zenith_engine.animator", version.clone());
	registry.register::<Ik>("zenith_engine.ik", version.clone());
	registry.register::<Locomotion>("zenith_engine.locomotion", version.clone());
	registry.register::<Footing>("zenith_engine.footing", version.clone());
	registry.register::<AttachTo>("zenith_engine.attach_to", version);
}

/// The resources of the systems.
pub fn insert_resources(world: &mut World) {
	// The poses are made on all threads.
	ComputeTaskPool::get_or_init(TaskPool::default);
	world.init_resource::<RigCache>();
	world.init_resource::<AnimationClock>();
	world.init_resource::<AnimationEvents>();
	world.init_resource::<AnimationLod>();
	world.init_resource::<AnimationDebug>();
}

/// Gives `world` what the systems need. It outlives `clear_world`.
pub fn install(world: &mut zenith_world::World) {
	world.keep_resource::<RigCache>();
	world.keep_resource::<AnimationClock>();
	world.keep_resource::<AnimationEvents>();
	world.keep_resource::<AnimationLod>();
	world.keep_resource::<AnimationDebug>();
	insert_resources(world.world_mut());
}

/// Adds the systems to `schedule`, before the renderer looks at the world. They
/// do nothing in a world without [`install`].
pub fn add_systems(schedule: &mut Schedule) {
	schedule.configure_sets(
		AnimationSet
			.before(RenderSet::Extract)
			.run_if(resource_exists::<RigCache>),
	);
	schedule.add_systems(
		(
			player::follow,
			player::tick,
			lod::measure,
			locomotion::walk,
			player::choose,
			player::go_on,
			player::tell,
			player::pose,
			attach::attach,
			debug::show,
		)
			.chain()
			.in_set(AnimationSet),
	);
}

/// A person of bones alone, and its clips.
#[cfg(test)]
#[path = "../tests/common/person.rs"]
mod person;
/// The model of the tests, which the renderer has too.
#[cfg(test)]
#[path = "../../zenith-renderer/tests/common/rigged.rs"]
mod rigged;
#[cfg(test)]
mod tests;
