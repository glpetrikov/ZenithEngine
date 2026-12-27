//! Numbers that follow others without a jerk.

/// A number on a critically damped spring: it goes to its target as fast as it
/// can without going past it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
	pub value: f32,
	speed: f32,
}

impl Spring {
	pub const fn at(value: f32) -> Self {
		Self { value, speed: 0.0 }
	}

	/// `step` seconds go by. From rest, 99 percent of the way are done after
	/// `time` seconds; 0 is at once.
	pub fn follow(&mut self, target: f32, time: f32, step: f32) {
		if time <= 0.0 || !self.value.is_finite() {
			*self = Self::at(target);
			return;
		}
		let stiff = 6.64 / time;
		let away = self.value - target;
		let push = away.mul_add(stiff, self.speed);
		let left = (-stiff * step).exp();
		self.value = push.mul_add(step, away).mul_add(left, target);
		self.speed = (push * stiff).mul_add(-step, self.speed) * left;
		// It would take forever to be there.
		if (self.value - target).abs() < 1e-4 && self.speed.abs() < 1e-3 {
			*self = Self::at(target);
		}
	}

	/// Whether it is at `target` and stays there.
	pub fn rests_at(self, target: f32) -> bool {
		self == Self::at(target)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn it_gets_there_in_time_and_does_not_go_past() {
		for steps in [5_u8, 60, 200] {
			let mut spring = Spring::default();
			let mut before = 0.0;
			for _ in 0..steps {
				spring.follow(1.0, 0.5, 0.5 / f32::from(steps));
				assert!(spring.value >= before && spring.value <= 1.0, "{spring:?}");
				before = spring.value;
			}
			assert!((spring.value - 0.99).abs() < 2e-3, "{steps} steps: {spring:?}");
		}
	}

	#[test]
	fn it_comes_to_rest() {
		let mut spring = Spring::at(3.0);
		(0..200).for_each(|_| spring.follow(1.0, 0.2, 0.02));
		assert!(spring.rests_at(1.0), "{spring:?}");
		spring.follow(-7.0, 0.0, 0.1);
		assert!(spring.rests_at(-7.0));
	}
}
