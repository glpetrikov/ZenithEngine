//! The scenes of the tests share one device, and take turns on it.

use std::{
	cell::Cell,
	sync::{Condvar, Mutex, PoisonError},
};

/// How many threads draw scenes at a time. The driver of Intel has an inner
/// limit for each device: with the scenes of 8 threads at once it said "out of
/// memory" while recording commands, with gigabytes free; with 7 it did not.
const DRAWING: usize = 4;

static FREE: Mutex<usize> = Mutex::new(DRAWING);
static FREED: Condvar = Condvar::new();

thread_local! {
	/// The scenes of this thread.
	static OWN: Cell<usize> = const { Cell::new(0) };
}

/// The turn of a thread to draw, for as long as one of these is there. A second
/// one in the same thread does not wait, or a test with two scenes could wait
/// for itself.
pub struct Turn(());

impl Turn {
	pub fn wait() -> Self {
		if OWN.get() == 0 {
			// A test that failed leaves the count as right as any other.
			let free = FREE.lock().unwrap_or_else(PoisonError::into_inner);
			let mut free = FREED
				.wait_while(free, |free| *free == 0)
				.unwrap_or_else(PoisonError::into_inner);
			*free -= 1;
		}
		OWN.set(OWN.get() + 1);
		Self(())
	}
}

impl Drop for Turn {
	fn drop(&mut self) {
		OWN.set(OWN.get() - 1);
		if OWN.get() == 0 {
			*FREE.lock().unwrap_or_else(PoisonError::into_inner) += 1;
			FREED.notify_one();
		}
	}
}
