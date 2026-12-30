use std::time::Duration;

use steamworks::{TimelineEventClipPriority, TimelineGameMode};

use crate::Steam;

pub struct Mark {
	/// "`steam_attack`", "`steam_explosion`", "`steam_crown`" and so on.
	pub icon: String,
	pub title: String,
	pub description: String,
	/// Steam suggests to make a clip from such moments.
	pub epic: bool,
}

impl Steam {
	/// Puts a mark on the game recording, right now.
	pub fn mark(&self, mark: &Mark) {
		let clip = if mark.epic {
			TimelineEventClipPriority::Featured
		} else {
			TimelineEventClipPriority::Standard
		};
		self.client.timeline().add_timeline_event(
			&mark.icon,
			&mark.title,
			&mark.description,
			0,
			0.0,
			Duration::ZERO,
			clip,
		);
	}

	/// The color of the recording: the game or a menu.
	pub fn set_playing(&self, playing: bool) {
		self.client.timeline().set_timeline_game_mode(if playing {
			TimelineGameMode::Playing
		} else {
			TimelineGameMode::Menus
		});
	}
}
