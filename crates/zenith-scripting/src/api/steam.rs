use zenith_steam::{Mark, Steam};

use crate::{
	state::State,
	zenith::steam::steam::{Host, Score},
};

impl State {
	/// `None` if the game runs without Steam
	fn steam<T>(&self, f: impl FnOnce(&mut Steam) -> T) -> Option<T> {
		self.steam.lock().ok()?.as_mut().map(f)
	}
}

impl Host for State {
	fn is_available(&mut self) -> bool {
		self.steam(|_| ()).is_some()
	}

	fn player_name(&mut self) -> Option<String> {
		self.steam(|steam| steam.player_name())
	}

	fn language(&mut self) -> Option<String> {
		self.steam(|steam| steam.language())
	}

	fn is_steam_deck(&mut self) -> bool {
		self.steam(|steam| steam.is_steam_deck()).unwrap_or_default()
	}

	fn open_overlay(&mut self, page: String) {
		self.steam(|steam| steam.open_overlay(&page));
	}

	fn is_overlay_open(&mut self) -> bool {
		self.steam(|steam| steam.is_overlay_open()).unwrap_or_default()
	}

	fn set_status(&mut self, key: String, value: Option<String>) -> bool {
		self.steam(|steam| steam.set_status(&key, value.as_deref()))
			.unwrap_or_default()
	}

	fn unlock(&mut self, achievement: String) {
		self.steam(|steam| steam.unlock(&achievement));
	}

	fn lock(&mut self, achievement: String) {
		self.steam(|steam| steam.lock(&achievement));
	}

	fn counter(&mut self, name: String) -> Option<i32> {
		self.steam(|steam| steam.counter(&name)).flatten()
	}

	fn add(&mut self, counter: String, amount: i32) {
		self.steam(|steam| steam.add(&counter, amount));
	}

	fn submit_score(&mut self, leaderboard: String, score: i32) {
		self.steam(|steam| steam.submit_score(&leaderboard, score));
	}

	fn refresh_scores(&mut self, leaderboard: String) {
		self.steam(|steam| steam.refresh_scores(&leaderboard));
	}

	fn top_scores(&mut self, leaderboard: String) -> Vec<Score> {
		let top = self.steam(|steam| steam.top_scores(&leaderboard)).unwrap_or_default();
		top.into_iter()
			.map(|score| Score {
				place: score.place,
				player: score.player,
				score: score.score,
			})
			.collect()
	}

	fn mark(&mut self, icon: String, title: String, description: String, epic: bool) {
		let mark = Mark {
			icon,
			title,
			description,
			epic,
		};
		self.steam(|steam| steam.mark(&mark));
	}

	fn set_playing(&mut self, playing: bool) {
		self.steam(|steam| steam.set_playing(playing));
	}
}
