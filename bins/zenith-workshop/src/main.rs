// The GUI code takes `&mut` and `self` the way GPUI asks for, and the draw
// code reads better with plain arithmetic.
#![allow(
	clippy::needless_pass_by_ref_mut,
	clippy::needless_pass_by_value,
	clippy::unused_self,
	clippy::suboptimal_flops,
	clippy::missing_const_for_fn,
	clippy::derive_partial_eq_without_eq,
	clippy::option_if_let_else,
	clippy::assigning_clones
)]

mod assets;
mod files;
#[allow(dead_code)] // for the undo stack, not wired yet
mod history;
mod mcp;
mod menu;
mod text_input;
mod theme;
mod toolbar;
mod viewport;

use assets::Assets;
use files::Files;
use gpui::{
	App, Bounds, Context, Entity, Menu, MenuItem, SystemMenuType, TaskExt, TitlebarOptions, Window, WindowBounds,
	WindowOptions, actions, div, prelude::*, px, size,
};
use toolbar::Toolbar;
use viewport::Viewport;
use zenith_error::Report;

actions!(
	zenith_workshop,
	[NewProject, OpenProject, SaveProject, Undo, Redo, Quit]
);

fn main() -> Result<(), Report> {
	zenith_error::install()?;
	let theme = theme::ActiveTheme::load("Zenith Dark")?;

	gpui_platform::application()
		.with_assets(Assets)
		.run(move |cx: &mut App| {
			cx.set_global(theme);
			let font = include_bytes!("../Resources/Fonts/Michroma-Regular.ttf");
			if let Err(error) = cx
				.text_system()
				.add_fonts(vec![std::borrow::Cow::Borrowed(font.as_slice())])
			{
				eprintln!("failed to load the font: {error}");
			}
			theme::watch(cx);
			text_input::init(cx);
			mcp::init(cx);
			cx.set_menus(add_menus());
			cx.on_action(|_: &Quit, cx: &mut App| cx.quit());

			let bounds = Bounds::centered(None, size(px(1200.0), px(760.0)), cx);
			let options = WindowOptions {
				window_bounds: Some(WindowBounds::Windowed(bounds)),
				titlebar: Some(TitlebarOptions {
					title: Some("Zenith Workshop".into()),
					..Default::default()
				}),
				app_id: Some("zenith-workshop".to_string()),
				..Default::default()
			};

			cx.open_window(options, |_, cx| {
				cx.new(|cx| WorkshopWindow {
					toolbar: cx.new(|_| Toolbar::default()),
					files: cx.new(|cx| Files::new(files::default_root(), cx)),
					viewport: cx.new(Viewport::new),
				})
			})
			.detach_and_log_err(cx);
		});

	Ok(())
}

fn add_menus() -> Vec<Menu> {
	vec![
		Menu {
			name: "Zenith Workshop".into(),
			items: vec![
				MenuItem::os_submenu("Services", SystemMenuType::Services),
				MenuItem::separator(),
				MenuItem::action("Quit", Quit),
			],
			disabled: false,
		},
		Menu {
			name: "File".into(),
			items: vec![],
			disabled: false,
		},
		Menu {
			name: "Edit".into(),
			items: vec![],
			disabled: false,
		},
	]
}

struct WorkshopWindow {
	toolbar: Entity<Toolbar>,
	files: Entity<Files>,
	viewport: Entity<Viewport>,
}

/// A titled panel that is still empty.
fn pane(title: &'static str, cx: &App) -> gpui::Div {
	div()
		.flex_1()
		.min_h_0()
		.flex()
		.flex_col()
		.border_t_1()
		.border_color(theme::color(cx, "border"))
		.bg(theme::color(cx, "panel.background"))
		.child(
			div()
				.px_2()
				.py_1()
				.border_b_1()
				.border_color(theme::color(cx, "border"))
				.text_color(theme::color(cx, "text.muted"))
				.child(title),
		)
}
impl Render for WorkshopWindow {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let viewport = div().flex_1().min_h_0().overflow_hidden().child(self.viewport.clone());

		let left = div()
			.flex_1()
			.min_w_0()
			.flex()
			.flex_col()
			.child(viewport)
			.child(self.files.clone());

		let right = div()
			.flex_none()
			.w(theme::length(cx, "side.width"))
			.h_full()
			.flex()
			.flex_col()
			.border_l_1()
			.border_color(theme::color(cx, "border"))
			.child(pane("Hierarchy", cx))
			.child(pane("Details", cx));

		div()
			.flex()
			.flex_col()
			.size_full()
			.font_family("Michroma")
			.bg(theme::color(cx, "background"))
			.text_color(theme::color(cx, "text"))
			.text_size(theme::length(cx, "font_size"))
			.child(self.toolbar.clone())
			.child(div().flex_1().min_h_0().flex().child(left).child(right))
	}
}
