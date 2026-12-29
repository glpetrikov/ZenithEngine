use gpui::{App, Div, SharedString, Stateful, div, prelude::*};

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
