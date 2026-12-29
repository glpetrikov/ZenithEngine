use std::collections::VecDeque;

pub struct History<T> {
	items: VecDeque<T>,
	cap: usize,
}

impl<T> History<T> {
	pub fn new(cap: usize) -> Self {
		Self {
			items: VecDeque::with_capacity(cap),
			cap,
		}
	}

	pub fn len(&self) -> usize {
		self.items.len()
	}

	/// The newest entry.
	pub fn last(&self) -> Option<&T> {
		self.items.back()
	}

	/// Push a new entry, dropping the oldest one when full.
	pub fn push(&mut self, item: T) {
		if self.items.len() == self.cap {
			self.items.pop_front();
		}
		self.items.push_back(item);
	}

	/// Take the newest entry (for undo/redo).
	pub fn pop(&mut self) -> Option<T> {
		self.items.pop_back()
	}

	pub fn clear(&mut self) {
		self.items.clear();
	}
}
