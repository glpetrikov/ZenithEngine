use std::{
	collections::HashMap,
	time::{Duration, Instant},
};

use steamworks::UserStats;

use crate::Steam;

const SAVE_EVERY: Duration = Duration::from_secs(60);
const GIVE_UP_AFTER: Duration = Duration::from_secs(10);

struct Change {
	achievement: String,
	unlocked: bool,
}

struct Counter {
	add: i32,
	since: Instant, // when it started waiting for Steam
}

#[derive(Default)]
pub struct Stats {
	achievements: Vec<Change>,
	counters: HashMap<String, Counter>,
	unsaved_since: Option<Instant>,
	save_now: bool,
}

impl Steam {
	pub fn unlock(&mut self, achievement: &str) {
		self.stats.change(achievement, true);
	}

	/// Takes the achievement back, meant for testing.
	pub fn lock(&mut self, achievement: &str) {
		self.stats.change(achievement, false);
	}

	/// `None` if there is no such counter or Steam has not loaded it yet.
	pub fn counter(&self, name: &str) -> Option<i32> {
		self.client.user_stats().get_stat_i32(name).ok()
	}

	/// Cheap, can be called every frame. Saved once a minute and at the exit.
	pub fn add(&mut self, counter: &str, add: i32) {
		let counter = self
			.stats
			.counters
			.entry(counter.to_string())
			.or_insert_with(|| Counter {
				add: 0,
				since: Instant::now(),
			});
		counter.add = counter.add.saturating_add(add);
	}
}

impl Stats {
	fn change(&mut self, achievement: &str, unlocked: bool) {
		self.achievements.push(Change {
			achievement: achievement.to_string(),
			unlocked,
		});
	}

	pub fn update(&mut self, steam: &UserStats) {
		self.apply_achievements(steam);
		self.apply_counters(steam);

		let too_long = self.unsaved_since.is_some_and(|since| since.elapsed() > SAVE_EVERY);
		if self.save_now || too_long {
			self.save(steam);
		}
	}

	pub fn save(&mut self, steam: &UserStats) {
		if self.unsaved_since.is_some() && steam.store_stats().is_ok() {
			self.unsaved_since = None;
			self.save_now = false;
		}
	}

	fn apply_achievements(&mut self, steam: &UserStats) {
		// `get_achievement_names` panics while the list is empty, so check the
		// count first. An empty list means Steam has not loaded it yet
		if self.achievements.is_empty() || steam.get_num_achievements().is_err() {
			return;
		}
		let known = steam.get_achievement_names().unwrap_or_default();

		self.achievements.retain(|change| {
			let name = &change.achievement;
			if !known.contains(name) {
				zenith_log::error!("There is no achievement {name}, Steam knows only {known:?}");
				return false;
			}
			let achievement = steam.achievement(name);
			let result = if change.unlocked {
				achievement.set()
			} else {
				achievement.clear()
			};
			if result.is_ok() {
				self.unsaved_since.get_or_insert_with(Instant::now);
				self.save_now = true;
			}
			result.is_err() // failed, try again next frame
		});
	}

	fn apply_counters(&mut self, steam: &UserStats) {
		self.counters.retain(|name, counter| {
			let done = steam
				.get_stat_i32(name)
				.and_then(|value| steam.set_stat_i32(name, value.saturating_add(counter.add)))
				.is_ok();
			if done {
				self.unsaved_since.get_or_insert_with(Instant::now);
				return false;
			}
			let give_up = counter.since.elapsed() > GIVE_UP_AFTER;
			if give_up {
				zenith_log::error!("There is no counter {name}, {} is lost", counter.add);
			}
			!give_up
		});
	}
}
