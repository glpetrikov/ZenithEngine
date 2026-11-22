use zenith_sdk::prelude::*;

struct Counter {
	number: f32,
}

impl Script for Counter {
	fn new() -> Self {
		Self { number: 42.0 }
	}

	fn ready_to_go(&mut self) {
		info!("Counter is ready to go");
	}

	fn frame(&mut self) {
		self.number += 10.0 * time::delta();
		info!("Number is {}", self.number);

		info!("Fixed Delta is {}", time::fixed_delta())
	}
}

struct Greeter;

impl Script for Greeter {
	fn new() -> Self {
		Self
	}

	fn on_enable(&mut self) {
		info!("Greeter enabled");
	}

	fn on_destroy(&mut self) {
		warn!("Greeter destroyed");
	}
}

register_scripts!(Counter, Greeter);
