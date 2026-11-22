use crate::{state::State, zenith::time::time::Host};

impl Host for State {
	fn delta(&mut self) -> f32 {
		self.delta
	}
	fn fixed_delta(&mut self) -> f32 {
		self.fixed_delta
	}
}
