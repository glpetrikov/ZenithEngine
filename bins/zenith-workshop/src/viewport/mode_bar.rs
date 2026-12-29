//! Move, Rotate and Scale floating at the left of the viewport.

use gpui::{Context, Div, MouseButton, Stateful, div, prelude::*};

use super::{Viewport, gizmo::Mode};
use crate::theme;

pub fn mode_bar(current: Mode, cx: &Context<Viewport>) -> Div {
	theme::styled(div(), cx, "play_bar")
		.absolute()
		.top_2()
		.left_2()
		.flex()
		.flex_col()
		.gap_1()
		.occlude()
		// The viewport listens to the whole window, so stop the click here.
		.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
		.child(button("mode_move", "\u{e7c2}", Mode::Move, current, cx))
		.child(button("mode_rotate", "\u{e7ad}", Mode::Rotate, current, cx))
		.child(button("mode_scale", "\u{e740}", Mode::Scale, current, cx))
		.child(button("mode_all", "\u{e71d}", Mode::All, current, cx))
}

fn button(id: &'static str, glyph: &'static str, mode: Mode, current: Mode, cx: &Context<Viewport>) -> Stateful<Div> {
	let hover = theme::color(cx, "play_bar.button.hover");
	let tint = if mode == current { "pause" } else { "idle" };

	theme::styled(div(), cx, "play_bar.button")
		.id(id)
		.font_family("Segoe Fluent Icons")
		.text_color(theme::color(cx, &format!("play_bar.button.{tint}")))
		.hover(move |style| style.bg(hover))
		.on_click(cx.listener(move |this, _, window, cx| {
			this.mode = mode;
			// W, E and R keep working after the click.
			this.focus.focus(window, cx);
			cx.notify();
		}))
		.child(glyph)
}
