use gpui::{App, Deferred, Div, Pixels, Point, SharedString, Stateful, anchored, deferred, div, prelude::*};

use crate::theme;

/// The box of a drop-down list.
pub fn panel(cx: &App) -> Div {
	div()
		.flex_none()
		.w(theme::length(cx, "menu.width"))
		.py_1()
		.rounded(theme::length(cx, "menu.rounding"))
		.bg(theme::color(cx, "menu.background"))
		.text_color(theme::color(cx, "menu.text"))
		.shadow_lg()
		.occlude()
}

pub fn row(label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
	let label = label.into();
	let hover = theme::color(cx, "menu.hover");

	div()
		.id(label.clone())
		.px_3()
		.py_1()
		.hover(move |style| style.bg(hover))
		.child(label)
}

#[allow(dead_code)] // for the context menus, not wired yet
/// Puts a menu at a window position and keeps it inside the window.
pub fn popup(position: Point<Pixels>, content: Div) -> Deferred {
	deferred(anchored().position(position).snap_to_window().child(content))
}
