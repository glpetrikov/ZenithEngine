//! Play, Pause and Stop floating over the viewport.

use gpui::{App, Div, Global, Stateful, div, prelude::*};

use crate::theme;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
	#[default]
	Stopped,
	Playing,
	Paused,
}

impl Global for PlayState {}

pub fn play_bar(cx: &App) -> Div {
	let state = *cx.global::<PlayState>();
	let pause = if state == PlayState::Stopped { "idle" } else { "pause" };
	let stop = if state == PlayState::Stopped { "idle" } else { "stop" };

	let bar = theme::styled(div(), cx, "play_bar")
		.flex()
		.gap_1()
		// Clicks on the bar must not reach the camera under it.
		.occlude()
		.child(button(cx, "play", "\u{e768}", "run", |_| PlayState::Playing))
		.child(button(cx, "pause", "\u{e769}", pause, |state| match state {
			PlayState::Playing => PlayState::Paused,
			PlayState::Paused => PlayState::Playing,
			PlayState::Stopped => PlayState::Stopped,
		}))
		.child(button(cx, "stop", "\u{e71a}", stop, |_| PlayState::Stopped));

	// Full-width strip only to center the bar.
	div()
		.absolute()
		.top_2()
		.left_0()
		.right_0()
		.flex()
		.justify_center()
		.child(bar)
}

fn button(
	cx: &App,
	id: &'static str,
	glyph: &'static str,
	tint: &str,
	next: impl Fn(PlayState) -> PlayState + 'static,
) -> Stateful<Div> {
	let hover = theme::color(cx, "play_bar.button.hover");

	theme::styled(div(), cx, "play_bar.button")
		.id(id)
		.font_family("Segoe Fluent Icons")
		.text_color(theme::color(cx, &format!("play_bar.button.{tint}")))
		.hover(move |style| style.bg(hover))
		.on_click(move |_, window, cx| {
			let state = *cx.global::<PlayState>();
			cx.set_global(next(state));
			window.refresh();
		})
		.child(glyph)
}
