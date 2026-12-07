pub use glam::{DVec2, DVec3, Vec2, Vec3, Vec4};
use mimalloc::MiMalloc;

pub const FIXED_DELTATIME: f32 = 10.0;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

use std::time::{Duration, Instant};

pub struct Timer {
	start: Instant,
	last: Instant,
	dt: f32,
}

impl Timer {
	pub fn new() -> Self {
		let now = Instant::now();
		Self {
			start: now,
			last: now,
			dt: 0.0,
		}
	}

	pub fn tick(&mut self) {
		let now = Instant::now();
		self.dt = (now - self.last).as_secs_f32().min(0.1);
		self.last = now;
	}

	pub const fn set_dt(&mut self, dt: f32) {
		self.dt = dt;
	}

	pub const fn dt(&self) -> f32 {
		self.dt
	}

	pub fn elapsed(&self) -> Duration {
		self.start.elapsed()
	}
}

impl Default for Timer {
	fn default() -> Self {
		Self::new()
	}
}
