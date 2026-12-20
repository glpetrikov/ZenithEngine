use gpui::{App, Div, div, prelude::*};

use crate::{theme, undo::UndoStack};

/// The bar along the bottom of the window.
pub fn status_bar(cx: &App) -> Div {
	let stack = cx.global::<UndoStack>();
	let history = format!("Undo {}  ·  Redo {}", stack.undo_count(), stack.redo_count());
	let version = concat!("Zenith Workshop ", env!("CARGO_PKG_VERSION"));

	div()
		.flex_none()
		.flex()
		.justify_between()
		.px_2()
		.py_0p5()
		.border_t_1()
		.border_color(theme::color(cx, "border"))
		.bg(theme::color(cx, "panel.background"))
		.text_color(theme::color(cx, "text.muted"))
		.child(history)
		.child(version)
}
