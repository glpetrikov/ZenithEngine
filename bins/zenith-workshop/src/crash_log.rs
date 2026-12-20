use std::{fs, panic, time::SystemTime};

/// Writes every panic to `logs/crash-<unix time>.txt`, then runs the previous
/// hook.
pub fn install() {
	let previous = panic::take_hook();
	panic::set_hook(Box::new(move |info| {
		let secs = SystemTime::now()
			.duration_since(SystemTime::UNIX_EPOCH)
			.map_or(0, |d| d.as_secs());
		let backtrace = std::backtrace::Backtrace::force_capture();
		let text = format!("Zenith Workshop {}\n{info}\n\n{backtrace}", env!("CARGO_PKG_VERSION"));

		if fs::create_dir_all("logs").is_ok() {
			let _ = fs::write(format!("logs/crash-{secs}.txt"), text);
		}
		previous(info);
	}));
}
