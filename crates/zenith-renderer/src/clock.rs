//! How long a frame took, for what settles in the eye of the camera: the
//! exposure and the focus.
//!
//! That goes on while the game stands still, so it is not the `Time` of the
//! world. A window goes by the clock on the wall; a film
//! ([`FrameClock::step`]) by steps that are always the same, or its pictures
//! would depend on how long they took to draw.

use bevy_ecs::{resource::Resource, system::ResMut, world::World};
use web_time::Instant;

/// The clock of the frames.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct FrameClock {
	/// How many seconds a frame is long. `None`: as long as it takes.
	pub step: Option<f32>,
	now: f64,
	last: Option<Instant>,
}

impl FrameClock {
	/// The seconds up to this frame, of the clock in `world` (0 without one).
	pub(crate) fn now(world: &World) -> f64 {
		world.get_resource::<Self>().map_or(0.0, |clock| clock.now)
	}

	fn go_on(&mut self) {
		let now = Instant::now();
		let took = self
			.last
			.replace(now)
			.map_or(0.0, |last| now.duration_since(last).as_secs_f64());
		self.now += self.step.map_or(took, f64::from);
	}
}

/// A frame begins.
pub fn go_on(mut clock: ResMut<FrameClock>) {
	clock.go_on();
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_step_does_not_ask_how_long_a_frame_took() {
		let mut clock = FrameClock {
			step: Some(0.25),
			..FrameClock::default()
		};
		for _ in 0..4 {
			std::thread::sleep(std::time::Duration::from_millis(2));
			clock.go_on();
		}
		assert!((clock.now - 1.0).abs() < 1e-9, "{}", clock.now);
		clock.step = None;
		std::thread::sleep(std::time::Duration::from_millis(2));
		clock.go_on();
		assert!(clock.now > 1.0015, "{}", clock.now);
	}
}
