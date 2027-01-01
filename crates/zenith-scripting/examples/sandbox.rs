use std::time::{Duration, Instant};

use zenith_filesystem::Project;
use zenith_log::Rotation;
use zenith_scripting::{PendingDestroy, ScriptRef, ScriptRuntime, Scripting, Scripts, add_systems, fixed_schedule};
use zenith_steam::{Steam, update_steam};
use zenith_world::World;

const FIXED_STEP: Duration = Duration::from_micros(16_666);
const PROJECT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/Test");

#[allow(clippy::unwrap_used)]
fn main() {
	let _log_guard = zenith_log::init("~/AppData/ZenithEngine/Logs", Rotation::HOURLY, 20);

	let project = Project::open(PROJECT).unwrap();
	let runtime = ScriptRuntime::new(&project).unwrap();

	let mut world = World::new("ScriptTest");
	zenith_scripting::install(world.world_mut(), runtime);
	world.keep_resource::<Scripting>();
	world.keep_resource::<PendingDestroy>();
	world.keep_resource::<Steam>();

	if let Some(steam) = Steam::new(480) {
		world.world_mut().insert_resource(steam);
	}
	world.schedule_mut().add_systems(update_steam);

	add_systems(world.schedule_mut());
	let mut fixed = fixed_schedule();

	let player = world.create_entity("Player");
	// let names = vec!["Counter".to_string(), "Greeter".to_string()];
	let list = vec![ScriptRef::new("rust", "Counter"), ScriptRef::new("rust", "Greeter")];
	world.add_component(player, Scripts { list }).unwrap();
	let list = vec![ScriptRef::new("ts", "Mover")];
	world.add_component(player, Scripts { list }).unwrap();

	let mover = world.create_entity("Mover");
	world
		.add_component(
			mover,
			Scripts {
				list: vec![ScriptRef::new("ts", "Mover")],
			},
		)
		.unwrap();

	let mut last = Instant::now();
	let mut accumulator = Duration::ZERO;

	for i in 0..10 {
		let now = Instant::now();
		let delta = now - last;
		last = now;
		accumulator += delta;

		while accumulator >= FIXED_STEP {
			fixed.run(world.world_mut());
			accumulator -= FIXED_STEP;
		}

		world.update_systems(delta.as_secs_f32());

		// The hook: Counter and Greeter get on_disable and on_destroy here
		if i == 5 {
			world.destroy_entity(player).unwrap();
		}

		std::thread::sleep(Duration::from_millis(16));
	}
}
