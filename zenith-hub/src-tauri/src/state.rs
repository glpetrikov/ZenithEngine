use std::{
	collections::HashSet,
	sync::{Mutex, MutexGuard},
};

use zenith_hub_core::config::Config;

pub struct HubState {
	pub config: Mutex<Config>,
	/// Versions being installed right now.
	pub installing: Mutex<HashSet<String>>,
}

impl HubState {
	pub fn load() -> Self {
		let config = Config::load().unwrap_or_else(|e| {
			eprintln!("can't read config, using defaults: {e}");
			Config::default()
		});
		Self {
			config: Mutex::new(config),
			installing: Mutex::default(),
		}
	}

	pub fn config(&self) -> MutexGuard<'_, Config> {
		// A panic while holding the lock leaves valid data here, so ignore
		// poisoning.
		self.config.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	pub fn installing(&self) -> MutexGuard<'_, HashSet<String>> {
		self.installing
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}
}
