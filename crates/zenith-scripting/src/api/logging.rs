use crate::{state::State, zenith::logging::log::Host};

impl Host for State {
	fn debug(&mut self, message: String) {
		zenith_log::debug!(target: "zenith_script", message = %message);
	}

	fn trace(&mut self, message: String) {
		zenith_log::trace!(target: "zenith_script", message = %message);
	}

	fn info(&mut self, message: String) {
		zenith_log::info!(target: "zenith_script", message = %message);
	}

	fn warn(&mut self, message: String) {
		zenith_log::warn!(target: "zenith_script", message = %message);
	}

	fn error(&mut self, message: String) {
		zenith_log::error!(target: "zenith_script", message = %message);
	}
}
