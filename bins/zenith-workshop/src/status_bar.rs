use gpui::{App, Div, div, prelude::*};

use crate::{theme, undo::UndoStack};

/// The bar along the bottom of the window.
pub fn status_bar(cx: &App) -> Div {
	let stack = cx.global::<UndoStack>();
	let history = format!("Undo {}  ·  Redo {}", stack.undo_count(), stack.redo_count());
	let version = concat!("Zenith Workshop ", env!("CARGO_PKG_VERSION"));

	theme::styled(div(), cx, "status_bar")
		.flex_none()
		.flex()
		.justify_between()
		.child(history)
		.child(version)
}
