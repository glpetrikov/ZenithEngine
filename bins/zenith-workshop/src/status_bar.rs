use gpui::{App, Div, PathBuilder, canvas, div, point, prelude::*, px};

use crate::{theme, undo::UndoStack};

/// The bar along the bottom of the window.
pub fn status_bar(cx: &App) -> Div {
	let stack = cx.global::<UndoStack>();
	let history = format!(
		"Undo {} ({}) · Redo {} ({})",
		stack.undo_name().unwrap_or_else(|| "-".to_string()),
		stack.undo_count(),
		stack.redo_name().unwrap_or_else(|| "-".to_string()),
		stack.redo_count(),
	);
	let version = concat!("Zenith Workshop ", env!("CARGO_PKG_VERSION"));

	div()
		.flex_none()
		.h(px(22.0))
		.flex()
		.items_center()
		.justify_between()
		.pr_2()
		.border_t_1()
		.border_color(theme::color(cx, "border"))
		.bg(theme::color(cx, "panel.background"))
		.text_color(theme::color(cx, "text.muted"))
		.child(stripes(cx))
		.child(div().flex().gap_4().child(history).child(version))
}

/// Three slanted stripes over the full bar height.
fn stripes(cx: &App) -> impl IntoElement {
	let color = theme::color(cx, "status_bar.stripes");

	canvas(
		|_, _, _| {},
		move |bounds, (), window, _| {
			let h = bounds.size.height;
			let slant = h * 0.5;
			let width = px(6.0);
			let step = px(10.0);

			for i in 0..3 {
				let x = bounds.origin.x + px(8.0) + step * i as f32;
				let top = bounds.origin.y;
				let bottom = top + h;

				let mut path = PathBuilder::fill();
				path.move_to(point(x, bottom));
				path.line_to(point(x + slant, top));
				path.line_to(point(x + slant + width, top));
				path.line_to(point(x + width, bottom));
				path.close();
				if let Ok(path) = path.build() {
					window.paint_path(path, color);
				}
			}
		},
	)
	.w(px(50.0))
	.h_full()
}
