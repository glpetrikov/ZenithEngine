mod assets;
mod theme;
mod toolbar;

use assets::Assets;
use gpui::{
	App, Bounds, Context, Entity, Hsla, Menu, MenuItem, SharedString, SystemMenuType, TaskExt, TitlebarOptions, Window,
	WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size, svg,
};
use toolbar::Toolbar;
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
			theme::watch(cx);
			cx.set_menus(add_menus());
			cx.on_action(|_: &Quit, cx: &mut App| cx.quit());

			let bounds = Bounds::centered(None, size(px(500.0), px(500.0)), cx);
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
					text: "World".into(),
					toolbar: cx.new(|_| Toolbar::default()),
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
	text: SharedString,
	toolbar: Entity<Toolbar>,
}

fn swatch(color: Hsla) -> gpui::Div {
	div()
		.rounded(px(10.0))
		.border_1()
		.border_color(Hsla::transparent_black())
		.size_8()
		.bg(color)
}
impl Render for WorkshopWindow {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let text = theme::color(cx, "text");

		let swatches = div()
			.flex()
			.gap_2()
			.child(swatch(gpui::red()).hover(|style| style.bg(gpui::green())))
			.child(swatch(gpui::green()))
			.child(swatch(gpui::blue()))
			.child(swatch(gpui::yellow()))
			.child(swatch(gpui::black()))
			.child(swatch(gpui::white()));

		let content = div()
			.flex_1()
			.flex()
			.flex_col()
			.gap_3()
			.justify_center()
			.items_center()
			.child(svg().path(assets::ICON).size(px(64.0)).text_color(text))
			.child(svg().path(assets::PLAY).size(px(24.0)).text_color(text))
			.child(format!("Hello, {}!", self.text))
			.child(swatches);

		div()
			.flex()
			.flex_col()
			.size_full()
			.bg(theme::color(cx, "background"))
			.text_color(text)
			.child(self.toolbar.clone())
			.child(content)
	}
}
