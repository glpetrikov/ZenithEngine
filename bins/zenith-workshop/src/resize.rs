use gpui::{App, Pixels, WeakEntity};

use crate::{WorkshopWindow, undo::Command};

/// Changing the width of the right side panel.
pub struct ResizeSide {
	pub window: WeakEntity<WorkshopWindow>,
	pub from: Pixels,
	pub to: Pixels,
}

impl ResizeSide {
	fn set(&self, width: Pixels, cx: &mut App) {
		self.window
			.update(cx, |window, cx| {
				window.side_width = width;
				cx.notify();
			})
			.ok();
	}
}

impl Command for ResizeSide {
	fn name(&self) -> String {
		"Resize panel".to_string()
	}

	fn apply(&mut self, cx: &mut App) {
		self.set(self.to, cx);
	}

	fn revert(&mut self, cx: &mut App) {
		self.set(self.from, cx);
	}
}
