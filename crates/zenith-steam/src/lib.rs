mod leaderboards;
mod stats;
mod timeline;

use bevy_ecs::prelude::*;
use steamworks::{CallbackResult, Client};

use crate::{leaderboards::Leaderboards, stats::Stats};
pub use crate::{leaderboards::Score, timeline::Mark};

#[derive(Resource)]
pub struct Steam {
	client: Client,
	stats: Stats,
	leaderboards: Leaderboards,
	overlay_open: bool,
}

impl Steam {
	/// Returns `None` if Steam is not running, the game must work without it.
	pub fn new(app_id: u32) -> Option<Self> {
		// A call into a missing delay-loaded DLL would crash the game
		#[cfg(windows)]
		if unsafe { libloading::Library::new("steam_api64.dll") }.is_err() {
			zenith_log::warn!("There is no steam_api64.dll, running without Steam");
			return None;
		}

		match Client::init_app(app_id) {
			Ok(client) => Some(Self {
				client,
				stats: Stats::default(),
				leaderboards: Leaderboards::default(),
				overlay_open: false,
			}),
			Err(error) => {
				zenith_log::warn!("Steam is not available: {error}");
				None
			}
		}
	}

	/// Rich Presence, `None` removes the key.
	pub fn set_status(&self, key: &str, value: Option<&str>) -> bool {
		self.client.friends().set_rich_presence(key, value)
	}

	pub fn player_name(&self) -> String {
		self.client.friends().name()
	}

	/// The language of the Steam client, like "english" or "russian".
	pub fn language(&self) -> String {
		self.client.utils().ui_language()
	}

	pub fn is_steam_deck(&self) -> bool {
		self.client.utils().is_steam_running_on_steam_deck()
	}

	/// "friends", "achievements", "settings" and so on.
	pub fn open_overlay(&self, page: &str) {
		self.client.friends().activate_game_overlay(page);
	}

	pub const fn is_overlay_open(&self) -> bool {
		self.overlay_open
	}

	/// Call once per frame.
	pub fn update(&mut self) {
		self.client.process_callbacks(|callback| {
			if let CallbackResult::GameOverlayActivated(overlay) = callback {
				self.overlay_open = overlay.active;
			}
		});
		self.stats.update(&self.client.user_stats());
		self.leaderboards.update(&self.client);
	}
}

impl Drop for Steam {
	fn drop(&mut self) {
		self.stats.save(&self.client.user_stats());
	}
}

pub fn update_steam(steam: Option<ResMut<Steam>>) {
	if let Some(mut steam) = steam {
		steam.update();
	}
}

/// Pause for single player: `my_system.run_if(overlay_closed)`.
pub fn overlay_closed(steam: Option<Res<Steam>>) -> bool {
	steam.is_none_or(|steam| !steam.is_overlay_open())
}
