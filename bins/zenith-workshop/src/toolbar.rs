use gpui::{Action, App, Context, SharedString, Stateful, Window, deferred, div, prelude::*, px, svg};

use crate::{
	NewProject, OpenProject, Quit, Redo, SaveProject, Undo, assets,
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

fn menus() -> Vec<(&'static str, Vec<Entry>)> {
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
		("Window", vec![Entry::Themes]),
	]
}

/// The box of a drop-down list.
fn panel(cx: &App) -> gpui::Div {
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

fn row(label: impl Into<SharedString>, cx: &App) -> Stateful<gpui::Div> {
	let label = label.into();
	let hover = theme::color(cx, "menu.hover");

	div()
		.id(label.clone())
		.px_3()
		.py_1()
		.hover(move |style| style.bg(hover))
		.child(label)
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

	fn menu(&self, index: usize, name: &'static str, entries: Vec<Entry>, cx: &mut Context<Self>) -> gpui::Div {
		let hover = theme::color(cx, "toolbar.hover");

		let button = div()
			.id(name)
			.px_2()
			.py_1()
			.rounded(theme::length(cx, "toolbar.rounding"))
			.hover(move |style| style.bg(hover))
			.on_click(cx.listener(move |this, _, _, cx| this.open_menu(index, cx)))
			// While a menu is open, hovering a neighbor switches to it.
			.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
				if *hovered && this.open.is_some_and(|open| open != index) {
					this.open_menu(index, cx);
				}
			}))
			.child(name);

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
			.w(theme::length(cx, "menu.width") * columns)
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

	fn theme_list(&self, names: &[String], cx: &mut Context<Self>) -> gpui::Div {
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
}

impl Render for Toolbar {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let buttons: Vec<_> = menus()
			.into_iter()
			.enumerate()
			.map(|(index, (name, entries))| self.menu(index, name, entries, cx))
			.collect();

		div()
			.flex()
			.items_center()
			.gap_1()
			.h(theme::length(cx, "toolbar.height"))
			.px_2()
			.bg(theme::color(cx, "toolbar.background"))
			.text_color(theme::color(cx, "toolbar.text"))
			.text_size(theme::length(cx, "toolbar.font_size"))
			.child(
				svg()
					.path(assets::FULL)
					.w(px(70.0))
					.h(px(32.0))
					.mr_2()
					.text_color(theme::color(cx, "toolbar.logo")),
			)
			.children(buttons)
	}
}
