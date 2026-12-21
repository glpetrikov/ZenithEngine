use gpui::{App, Deferred, Div, Pixels, Point, SharedString, Stateful, anchored, deferred, div, prelude::*};

use crate::{layout, theme};

/// The box of a drop-down list.
pub fn panel(cx: &App) -> Div {
	// The theme's glow, if any, replaces this shadow.
	theme::styled(div().shadow_lg(), cx, "menu")
		.flex_none()
		.w(layout::MENU_WIDTH)
		.occlude()
}

pub fn row(label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
	let label: SharedString = label.into();
	let hover = theme::color(cx, "menu.row.hover");
	let text = theme::label(cx, "menu.row", &label);

	theme::styled(div(), cx, "menu.row")
		.id(label)
		.hover(move |style| style.bg(hover))
		.child(text)
}

#[allow(dead_code)] // for the context menus, not wired yet
/// Puts a menu at a window position and keeps it inside the window.
pub fn popup(position: Point<Pixels>, content: Div) -> Deferred {
	deferred(anchored().position(position).snap_to_window().child(content))
}
