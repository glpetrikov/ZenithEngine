use std::{thread::sleep, time::Duration};

use bevy_ecs::prelude::*;
use zenith_log::{Rotation, info};
use zenith_steam::{Mark, Steam, overlay_closed, update_steam};

fn factory() {
	info!("The factory works");
}

fn main() {
	let _guard = zenith_log::init("logs", Rotation::NEVER, 1);
	let mut world = World::new();
	let mut every_frame = Schedule::default();
	every_frame.add_systems(update_steam);
	let mut every_second = Schedule::default();
	every_second.add_systems(factory.run_if(overlay_closed));

	let Some(mut steam) = Steam::new(480) else { return };
	info!(
		"Hello, {}! Games before: {:?}",
		steam.player_name(),
		steam.counter("NumGames")
	);
	steam.set_playing(true);
	steam.add("NumGames", 1);
	steam.lock("ACH_WIN_ONE_GAME");
	steam.refresh_scores("Feet Traveled");
	world.insert_resource(steam);

	// 30 seconds of "game"
	for frame in 0..600 {
		every_frame.run(&mut world);
		if frame % 20 == 0 {
			every_second.run(&mut world);
		}

		if frame == 100
			&& let Some(mut steam) = world.get_resource_mut::<Steam>()
		{
			for score in steam.top_scores("Feet Traveled") {
				info!("{}. {}: {}", score.place, score.player, score.score);
			}
			info!("Games now: {:?}", steam.counter("NumGames"));
			steam.unlock("ACH_WIN_ONE_GAME");
			steam.mark(&Mark {
				icon: "steam_crown".to_string(),
				title: "Victory".to_string(),
				description: "The first won game".to_string(),
				epic: true,
			});
		}
		sleep(Duration::from_millis(50));
	}
}
