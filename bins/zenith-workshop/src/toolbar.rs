use gpui::{
	Action, App, Context, Div, Rgba, Stateful, Window, WindowControlArea, deferred, div, linear_color_stop,
	linear_gradient, prelude::*, px, svg,
};

use crate::{
	NewProject, OpenProject, Quit, Redo, SaveProject, Undo, assets, layout, mcp,
	menu::{panel, row},
	theme::{self, ActiveTheme},
};

#[derive(Default)]
pub struct Toolbar {
	open: Option<usize>,
	/// Theme names, filled while the Theme submenu is open.
	themes: Option<Vec<String>>,
}

enum Entry {
	Run(&'static str, Box<dyn Action>),
	Themes,
}

fn menus(mcp_running: bool) -> Vec<(&'static str, Vec<Entry>)> {
	let mcp_label = if mcp_running {
		"Stop MCP Server"
	} else {
		"Start MCP Server"
	};

	vec![
		(
			"File",
			vec![
				Entry::Run("New Project", Box::new(NewProject)),
				Entry::Run("Open Project", Box::new(OpenProject)),
				Entry::Run("Save Project", Box::new(SaveProject)),
				Entry::Run("Quit", Box::new(Quit)),
			],
		),
		(
			"Edit",
			vec![Entry::Run("Undo", Box::new(Undo)), Entry::Run("Redo", Box::new(Redo))],
		),
		("Tools", vec![Entry::Run(mcp_label, Box::new(mcp::ToggleMcp))]),
		("Window", vec![Entry::Themes]),
	]
}

impl Toolbar {
	fn open_menu(&mut self, index: usize, cx: &mut Context<Self>) {
		self.open = Some(index);
		self.themes = None;
		cx.notify();
	}

	fn close(&mut self, cx: &mut Context<Self>) {
		self.open = None;
		self.themes = None;
		cx.notify();
	}

	fn menu(&self, index: usize, name: &'static str, entries: Vec<Entry>, cx: &mut Context<Self>) -> Div {
		let hover = theme::color(cx, "toolbar.button.hover");

		let button = theme::styled(div(), cx, "toolbar.button")
			.id(name)
			.hover(move |style| style.bg(hover))
			.on_click(cx.listener(move |this, _, _, cx| this.open_menu(index, cx)))
			// While a menu is open, hovering a neighbor switches to it.
			.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
				if *hovered && this.open.is_some_and(|open| open != index) {
					this.open_menu(index, cx);
				}
			}))
			.child(theme::label(cx, "toolbar.button", name));

		let dropdown = (self.open == Some(index)).then(|| self.dropdown(entries, cx));
		div().relative().child(button).children(dropdown)
	}

	fn dropdown(&self, entries: Vec<Entry>, cx: &mut Context<Self>) -> gpui::Deferred {
		let mut list = panel(cx);

		for entry in entries {
			list = match entry {
				Entry::Run(label, action) => list.child(row(label, cx).on_click(cx.listener(
					move |this, _, window: &mut Window, cx| {
						this.close(cx);
						window.dispatch_action(action.boxed_clone(), cx);
					},
				))),
				Entry::Themes => list.child(row("Theme", cx).flex().justify_between().child("›").on_hover(
					cx.listener(|this, hovered: &bool, _, cx| {
						if *hovered && this.themes.is_none() {
							this.themes = Some(theme::list());
							cx.notify();
						}
					}),
				)),
			};
		}

		let submenu = self.themes.as_ref().map(|names| self.theme_list(names, cx));
		let columns = if submenu.is_some() { 2.0 } else { 1.0 };

		// Both lists share one wrapper, so a click in the submenu is not
		// "outside".
		let wrapper = div()
			.absolute()
			.top_full()
			.left_0()
			.flex()
			.items_start()
			.w(layout::MENU_WIDTH * columns)
			.on_mouse_down_out(cx.listener(|this, _, _, cx| {
				this.close(cx);
				// The click that closes the menu must not reach anything else.
				cx.stop_propagation();
			}))
			.child(list)
			.children(submenu);

		// Deferred: painted above the rest of the window.
		deferred(wrapper)
	}

	fn theme_list(&self, names: &[String], cx: &Context<Self>) -> Div {
		let current = cx.global::<ActiveTheme>().name.clone();
		let mut list = panel(cx);

		for name in names {
			let mark = if *name == current { "✓" } else { "" };
			let picked = name.clone();

			list = list.child(
				row(name.clone(), cx)
					.flex()
					.justify_between()
					.child(mark)
					.on_click(cx.listener(move |this, _, _, cx| {
						theme::select(&picked, cx);
						this.close(cx);
					})),
			);
		}

		list
	}
	/// File, Edit, ..., the drag area and the window buttons.
	fn title_row(&self, window: &Window, cx: &mut Context<Self>) -> Div {
		let buttons: Vec<_> = menus(mcp::is_running(cx))
			.into_iter()
			.enumerate()
			.map(|(index, (name, entries))| self.menu(index, name, entries, cx))
			.collect();

		div()
			.flex()
			.items_center()
			.gap_1()
			.h(layout::ROW_HEIGHT)
			.children(buttons)
			// Empty middle: drag, snap and double-click to maximize.
			.child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
			.child(window_buttons(window, cx))
	}

	/// Play, Pause and Stop in the middle.
	fn play_row(&self, cx: &mut Context<Self>) -> Div {
		div()
			.flex()
			.items_center()
			.justify_center()
			.gap_1()
			.h(layout::ROW_HEIGHT)
	}
	/// Second row: empty for now, tools will live here later.
	fn tools_row(&self, _cx: &mut Context<Self>) -> Div {
		div().flex().items_center().gap_1().h(layout::ROW_HEIGHT)
	}
}
impl Render for Toolbar {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		// Gradient behind the logo, as a layer that takes no space.
		let glow_width = theme::length(cx, "toolbar.logo.glow_width");
		let glow = (glow_width > px(0.0)).then(|| {
			div()
				.absolute()
				.top_0()
				.left_0()
				.h_full()
				.w(glow_width)
				.bg(linear_gradient(
					90.0,
					linear_color_stop(theme::color(cx, "toolbar.logo.glow"), 0.0),
					linear_color_stop(theme::color(cx, "toolbar.logo.glow_end"), 1.0),
				))
		});

		let logo = div().flex_none().px_2().child(
			svg()
				.path(assets::FULL)
				.w(px(70.0))
				.h(px(32.0))
				.text_color(theme::color(cx, "toolbar.logo.color")),
		);

		let rows = div()
			.flex_1()
			.min_w_0()
			.flex()
			.flex_col()
			.child(self.title_row(window, cx))
			.child(self.play_row(cx));

		theme::styled(div(), cx, "toolbar")
			.relative()
			.flex()
			.items_center()
			.children(glow)
			.child(logo)
			.child(rows)
	}
}

fn window_buttons(window: &Window, cx: &App) -> Div {
	let hover = theme::color(cx, "titlebar.button.hover");
	let close_hover = theme::color(cx, "titlebar.close.hover");
	let maximize = if window.is_maximized() { "\u{e923}" } else { "\u{e922}" };

	let button = |id: &'static str, glyph: &'static str| {
		div()
			.id(id)
			.flex()
			.items_center()
			.justify_center()
			.w(px(46.0))
			.h_full()
			.font_family("Segoe MDL2 Assets")
			.text_size(px(10.0))
			.child(glyph)
	};

	div()
		.flex()
		.h_full()
		.child(
			button("minimize", "\u{e921}")
				.hover(move |style| style.bg(hover))
				.on_click(|_, window, _| window.minimize_window()),
		)
		.child(
			button("maximize", maximize)
				.hover(move |style| style.bg(hover))
				.on_click(|_, window, _| window.zoom_window()),
		)
		.child(
			button("close", "\u{e8bb}")
				.hover(move |style| style.bg(close_hover))
				.on_click(|_, window, cx| window.dispatch_action(Box::new(Quit), cx)),
		)
}
