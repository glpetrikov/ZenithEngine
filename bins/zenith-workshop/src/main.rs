// The GUI code takes `&mut` and `self` the way GPUI asks for, and the draw
// code reads better with plain arithmetic.
#![allow(
	clippy::needless_pass_by_ref_mut,
	clippy::unused_self,
	clippy::missing_const_for_fn,
	clippy::suboptimal_flops,
	clippy::derive_partial_eq_without_eq // from the `actions!` macro of GPUI
)]

mod assets;
mod crash_log;
mod create;
mod files;
mod hierarchy;
mod history;
mod layout;
mod mcp;
mod menu;
mod play_bar;
mod resize;
mod selection;
mod status_bar;
mod text_input;
mod theme;
mod toolbar;
mod undo;
mod viewport;

use std::{
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};

use assets::Assets;
use files::Files;
use gpui::{
	App, Bounds, Context, Entity, KeyBinding, Menu, MenuItem, MouseButton, MouseDownEvent, MouseMoveEvent,
	MouseUpEvent, Pixels, SystemMenuType, TaskExt, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds,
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
	crash_log::install();
	let theme = theme::ActiveTheme::load("Zenith Dark")?;

	let interrupted = Arc::new(AtomicBool::new(false));
	let flag = interrupted.clone();
	ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst))?;

	gpui_platform::application()
		.with_assets(Assets)
		.run(move |cx: &mut App| {
			cx.set_global(theme);

			cx.set_global(undo::UndoStack::new(256));

			cx.set_global(selection::Selection::default());

			cx.set_global(play_bar::PlayState::default());

			cx.on_action(|_: &Undo, cx: &mut App| undo::undo(cx));
			cx.on_action(|_: &Redo, cx: &mut App| undo::redo(cx));
			cx.bind_keys([
				KeyBinding::new("ctrl-z", Undo, None),
				KeyBinding::new("ctrl-shift-z", Redo, None),
				KeyBinding::new("ctrl-y", Redo, None),
			]);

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

			cx.spawn(async move |cx| {
				loop {
					cx.background_executor().timer(Duration::from_millis(100)).await;
					if interrupted.load(Ordering::SeqCst) {
						cx.update(|cx| cx.quit());
						break;
					}
				}
			})
			.detach();

			cx.on_action(|_: &Quit, cx: &mut App| cx.quit());

			let bounds = Bounds::centered(None, size(px(1200.0), px(760.0)), cx);
			let options = WindowOptions {
				window_bounds: Some(WindowBounds::Windowed(bounds)),
				window_background: theme::appearance(cx),
				titlebar: Some(TitlebarOptions {
					title: Some("Zenith Workshop".into()),
					appears_transparent: true,
					..Default::default()
				}),
				app_id: Some("zenith-workshop".to_string()),
				window_decorations: Some(gpui::WindowDecorations::Client),
				..Default::default()
			};

			cx.open_window(options, |_, cx| {
				cx.new(|cx| {
					cx.observe_global::<undo::UndoStack>(|_, cx| cx.notify()).detach();
					let viewport = cx.new(Viewport::new);
					let hierarchy = cx.new(|_| hierarchy::Hierarchy::new(viewport.clone()));
					WorkshopWindow {
						toolbar: cx.new(|_| Toolbar::default()),
						files: cx.new(|cx| Files::new(files::default_root(), cx)),
						viewport,
						hierarchy,
						side_width: layout::SIDE_WIDTH,
						drag: None,
						appearance: theme::appearance(cx),
					}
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
			items: vec![MenuItem::action("Undo", Undo), MenuItem::action("Redo", Redo)],
			disabled: false,
		},
	]
}

struct WorkshopWindow {
	toolbar: Entity<Toolbar>,
	files: Entity<Files>,
	viewport: Entity<Viewport>,
	hierarchy: Entity<hierarchy::Hierarchy>,
	side_width: Pixels,
	/// Mouse x and panel width when the drag started.
	drag: Option<(Pixels, Pixels)>,

	appearance: WindowBackgroundAppearance,
}

impl WorkshopWindow {
	fn start_drag(&mut self, event: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
		self.drag = Some((event.position.x, self.side_width));
	}

	fn drag_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
		let Some((start_x, start_width)) = self.drag else {
			return;
		};
		let width = start_width + (start_x - event.position.x);
		self.side_width = width.clamp(px(180.0), px(600.0));
		cx.notify();
	}

	fn end_drag(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
		let Some((_, from)) = self.drag.take() else { return };
		if from == self.side_width {
			return;
		}
		let cmd = resize::ResizeSide {
			window: cx.entity().downgrade(),
			from,
			to: self.side_width,
		};
		undo::record(Box::new(cmd), cx);
	}
}
/// A titled panel that is still empty.
fn pane(title: &'static str, cx: &App) -> gpui::Div {
	let header = theme::styled(div(), cx, "panel.header").child(theme::label(cx, "panel.header", title));
	let panel = theme::styled(div(), cx, "panel")
		.flex_1()
		.min_h_0()
		.flex()
		.flex_col()
		.child(header);
	theme::corners(panel, cx, "panel")
}

impl Render for WorkshopWindow {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		// Only on change: the theme can switch it at any time.
		let appearance = theme::appearance(cx);
		if appearance != self.appearance {
			window.set_background_appearance(appearance);
			self.appearance = appearance;
		}

		// 0 in Dark keeps the old edge-to-edge grid.
		let gap = theme::length(cx, "window.gap");

		let viewport = theme::styled(div(), cx, "viewport")
			.relative()
			.flex_1()
			.min_h_0()
			.overflow_hidden()
			.child(self.viewport.clone())
			.child(play_bar::play_bar(cx));
		let viewport = theme::corners(viewport, cx, "viewport");

		let left = div()
			.flex_1()
			.min_w_0()
			.flex()
			.flex_col()
			.gap(gap)
			.child(viewport)
			.child(theme::corners(div().flex_none().child(self.files.clone()), cx, "files"));

		// Wide enough to grab, and it doubles as the gap between columns.
		let handle = div()
			.flex_none()
			.w(gap.max(px(4.0)))
			.h_full()
			.cursor_col_resize()
			.hover(|style| style.bg(theme::color(cx, "border")))
			.on_mouse_down(MouseButton::Left, cx.listener(Self::start_drag));

		let right = theme::styled(div(), cx, "side")
			.flex_none()
			.w(self.side_width)
			.h_full()
			.flex()
			.flex_col()
			.gap(gap)
			.child(self.hierarchy.clone())
			.child(pane("Details", cx));

		let root = theme::styled(div(), cx, "window")
			.flex()
			.flex_col()
			.size_full()
			.p(gap)
			.gap(gap)
			.on_mouse_move(cx.listener(Self::drag_move))
			.on_mouse_up(MouseButton::Left, cx.listener(Self::end_drag))
			.on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_drag))
			.child(self.toolbar.clone())
			.child(div().flex_1().min_h_0().flex().child(left).child(handle).child(right))
			.child(status_bar::status_bar(cx));
		root.text_size(theme::length(cx, "font_size"))
	}
}
