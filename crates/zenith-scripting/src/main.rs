use std::time::{Duration, Instant};

use zenith_filesystem::Project;
use zenith_log::Rotation;
use zenith_scripting::Scripting;

const FIXED_STEP: Duration = Duration::from_micros(16_666);

fn main() {
	let _log_guard = zenith_log::init("~/AppData/ZenithEngine/Logs", Rotation::HOURLY, 20);

	#[allow(clippy::unwrap_used)]
	let project = Project::open("../../Sandbox/Test").unwrap();

	#[allow(clippy::unwrap_used)]
	let mut scripting = Scripting::new(&project).unwrap();

	let mut last = Instant::now();
	let mut accumulator = Duration::ZERO;

	for _ in 0..10 {
		let now = Instant::now();
		let delta = now - last;
		last = now;
		accumulator += delta;

		while accumulator >= FIXED_STEP {
			scripting.fixed_frame(FIXED_STEP.as_secs_f32());
			accumulator -= FIXED_STEP;
		}

		scripting.frame(delta.as_secs_f32());
		scripting.late_frame();

		std::thread::sleep(Duration::from_millis(16));
	}
}
