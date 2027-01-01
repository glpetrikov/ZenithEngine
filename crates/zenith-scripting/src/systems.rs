use bevy_ecs::{
	change_detection::Mut,
	entity::Entity,
	query::Without,
	schedule::{IntoScheduleConfigs, Schedule, ScheduleLabel, SystemSet},
	world::World,
};
use zenith_components::Time;
use zenith_steam::Steam;

use crate::{
	ScriptRef,
	components::{PendingDestroy, Scripts, ScriptsCreated},
	module::Hook,
	scripting::{ScriptRuntime, Scripting},
};

/// Where the script systems sit in the game schedule.
/// Engine systems go `.after(ScriptSet::Frame).before(ScriptSet::LateFrame)`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptSet {
	Frame,
	LateFrame,
}

/// The fixed-step schedule: the host runs it at a fixed rate, before physics
#[derive(ScheduleLabel, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedFrame;

/// Adds `frame` and `late_frame` to the game schedule
pub fn add_systems(schedule: &mut Schedule) {
	schedule.configure_sets((ScriptSet::Frame, ScriptSet::LateFrame).chain());
	schedule.add_systems((frame.in_set(ScriptSet::Frame), late_frame.in_set(ScriptSet::LateFrame)));
}

/// A schedule with `fixed_frame`; the host keeps it and runs it on the world
pub fn fixed_schedule() -> Schedule {
	let mut schedule = Schedule::new(FixedFrame);
	schedule.add_systems(fixed_frame);
	schedule
}

/// Makes instances for entities that got `Scripts` since the last frame
fn create_new(world: &mut World, runtime: &mut ScriptRuntime) {
	let mut query = world.query_filtered::<(Entity, &Scripts), Without<ScriptsCreated>>();
	let new: Vec<(Entity, Vec<ScriptRef>)> = query.iter(world).map(|(e, s)| (e, s.list.clone())).collect();

	for (entity, scripts) in new {
		runtime.spawn(entity, &scripts);
		world.entity_mut(entity).insert(ScriptsCreated);
	}
}

/// Destroys the scripts of entities removed while the runtime was busy
fn destroy_pending(world: &mut World, runtime: &mut ScriptRuntime) {
	let pending = world
		.get_resource_mut::<PendingDestroy>()
		.map_or_default(|mut p| std::mem::take(&mut p.0));

	for entity in pending {
		runtime.despawn(entity);
	}
}

fn run_hook(runtime: &mut ScriptRuntime, hook: Hook) {
	for instance in runtime.instances.iter_mut().filter(|i| i.enabled) {
		let Some(module) = runtime.modules.get_mut(instance.module) else {
			continue;
		};

		if !instance.started {
			if hook != Hook::Frame {
				continue;
			}
			instance.started = true;
			module.run(&instance.name, instance.entity, instance.resource, Hook::ReadyToGo);
		}

		module.run(&instance.name, instance.entity, instance.resource, hook);
	}
}

fn push_time(world: &World, runtime: &mut ScriptRuntime) {
	let time = world.get_resource::<Time>().copied().unwrap_or_default();
	for module in &mut runtime.modules {
		module.push_time(time.delta, time.fixed_delta);
	}
}
/// Takes the runtime and Steam out of the world, so scripts can use them
fn with_scripts(world: &mut World, f: impl FnOnce(&mut World, &mut ScriptRuntime)) {
	world.try_resource_scope(|world, mut scripting: Mut<Scripting>| {
		let runtime = scripting.get();
		runtime.swap_steam(world.remove_resource::<Steam>());
		f(world, runtime);
		destroy_pending(world, runtime);
		if let Some(steam) = runtime.swap_steam(None) {
			world.insert_resource(steam);
		}
	});
}

pub fn frame(world: &mut World) {
	with_scripts(world, |world, runtime| {
		create_new(world, runtime);
		push_time(world, runtime);
		run_hook(runtime, Hook::Frame);
	});
}

pub fn late_frame(world: &mut World) {
	with_scripts(world, |_, runtime| run_hook(runtime, Hook::LateFrame));
}

pub fn fixed_frame(world: &mut World) {
	with_scripts(world, |world, runtime| {
		push_time(world, runtime);
		run_hook(runtime, Hook::FixedFrame);
	});
}
