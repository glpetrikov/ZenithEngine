use std::collections::HashSet;

use bevy_ecs::{
	entity::Entity,
	hierarchy::{ChildOf, Children},
	query::With,
	world::World,
};
use gpui::{
	Anchor, App, Context, Deferred, Div, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, Window, anchored,
	deferred, div, point, prelude::*, px, svg,
};
use zenith_components::{Name, Transform};
use zenith_renderer::assets::builtin;

use crate::{
	assets,
	create::{self, Kind},
	layout, menu,
	selection::{self, Selection},
	theme,
	viewport::Viewport,
};

/// One line of the tree.
struct Row {
	entity: Entity,
	name: String,
	depth: usize,
	has_children: bool,
}

/// Root entities (with a Transform and no parent) and their children, depth
/// first, under the world row. Collapsed entities hide their children.
fn rows(world: &World, collapsed: &HashSet<Entity>) -> Vec<Row> {
	// `Without<ChildOf>` would fail while no entity has ever had a parent,
	// so the parent is checked per entity instead.
	let mut roots: Vec<Entity> = world
		.try_query_filtered::<Entity, With<Transform>>()
		.map(|mut query| {
			query
				.iter(world)
				.filter(|&entity| world.get::<ChildOf>(entity).is_none())
				.collect()
		})
		.unwrap_or_default();
	roots.sort_by_key(|entity| entity.index());

	let mut out = Vec::new();
	for root in roots {
		push(world, root, 1, collapsed, &mut out);
	}
	out
}

fn push(world: &World, entity: Entity, depth: usize, collapsed: &HashSet<Entity>, out: &mut Vec<Row>) {
	let name = world
		.get::<Name>(entity)
		.map_or_else(|| format!("Entity {}", entity.index()), |name| name.name.clone());
	let children = world.get::<Children>(entity);
	let has_children = children.is_some_and(|children| !children.is_empty());
	out.push(Row {
		entity,
		name,
		depth,
		has_children,
	});

	if collapsed.contains(&entity) {
		return;
	}
	if let Some(children) = children {
		for &child in children {
			push(world, child, depth + 1, collapsed, out);
		}
	}
}

/// The submenus of the Create menu.
fn groups() -> [(&'static str, Vec<Kind>); 2] {
	[
		("Shapes", (0..builtin::MESHES.len()).map(Kind::Mesh).collect()),
		(
			"Lights",
			vec![Kind::DirectionalLight, Kind::PointLight, Kind::SpotLight],
		),
	]
}

/// The expand arrow of a row. Without children it is an empty box of the
/// same width, so names stay aligned.
fn arrow(open: bool, visible: bool, cx: &App) -> Div {
	let icon = if open { assets::ARROW_DOWN } else { assets::ARROW_RIGHT };
	div()
		.flex_none()
		.size(px(14.0))
		.flex()
		.items_center()
		.justify_center()
		.when(visible, |arrow| {
			arrow.child(
				svg()
					.path(icon)
					.size(px(10.0))
					.text_color(theme::color(cx, "text.muted")),
			)
		})
}

/// An open right-click menu: where it is and what new entities go under.
struct ContextMenu {
	position: Point<Pixels>,
	parent: Option<Entity>,
	/// The open submenu: an index into `groups()`.
	open: Option<usize>,
}

pub struct Hierarchy {
	viewport: gpui::Entity<Viewport>,
	menu: Option<ContextMenu>,
	/// Entities whose children are hidden.
	collapsed: HashSet<Entity>,
	world_open: bool,
}
impl Hierarchy {
	pub fn new(viewport: gpui::Entity<Viewport>) -> Self {
		Self {
			viewport,
			menu: None,
			collapsed: HashSet::new(),
			world_open: true,
		}
	}

	fn open_menu(&mut self, position: Point<Pixels>, parent: Option<Entity>, cx: &mut Context<Self>) {
		self.menu = Some(ContextMenu {
			position,
			parent,
			open: None,
		});
		cx.notify();
	}

	fn context_menu(&self, menu: &ContextMenu, window_width: Pixels, cx: &mut Context<Self>) -> Deferred {
		let parent = menu.parent;
		let groups = groups();

		let mut main = menu::panel(cx).child(self.create_row(Kind::Empty, parent, cx));
		for (index, (title, _)) in groups.iter().enumerate() {
			let row = menu::row(*title, cx)
				.flex()
				.justify_between()
				.child("›")
				.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
					if let Some(menu) = this.menu.as_mut().filter(|_| *hovered) {
						menu.open = Some(index);
						cx.notify();
					}
				}));
			main = main.child(row);
		}

		let submenu = menu.open.map(|index| {
			let mut list = menu::panel(cx);
			for &kind in &groups[index].1 {
				list = list.child(self.create_row(kind, parent, cx));
			}
			list
		});

		// No room on the right for both lists: the submenu opens on the left,
		// and the main list is pinned by its right edge so it never moves.
		let flip = menu.position.x + layout::MENU_WIDTH * 2.0 > window_width;

		// One wrapper for both lists, so a click in the submenu is not
		// "outside".
		let mut wrapper = div()
			.flex()
			.items_start()
			.on_mouse_down_out(cx.listener(|this, _, _, cx| {
				this.menu = None;
				cx.notify();
			}))
			.child(main)
			.children(submenu);

		let popup = if flip {
			wrapper = wrapper.flex_row_reverse();
			let right = (menu.position.x + layout::MENU_WIDTH).min(window_width);
			anchored()
				.anchor(Anchor::TopRight)
				.position(point(right, menu.position.y))
		} else {
			anchored().position(menu.position)
		};
		deferred(popup.snap_to_window().child(wrapper))
	}

	fn create_row(&self, kind: Kind, parent: Option<Entity>, cx: &mut Context<Self>) -> impl IntoElement {
		let viewport = self.viewport.clone();
		menu::row(kind.label(), cx).on_click(cx.listener(move |this, _, _, cx| {
			this.menu = None;
			create::create(viewport.clone(), kind, parent, cx);
		}))
	}
}
impl Render for Hierarchy {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		// The world changes every frame, so the tree is rebuilt with it.
		window.request_animation_frame();
		let (title, rows) = match self.viewport.read(cx).world() {
			Some(world) => {
				let title = if world.display_name.is_empty() {
					&world.name
				} else {
					&world.display_name
				};
				let rows = if self.world_open {
					rows(world.world(), &self.collapsed)
				} else {
					Vec::new()
				};
				(Some(title.clone()), rows)
			}
			None => (None, Vec::new()),
		};
		let selected = cx.global::<Selection>().0;

		// The world is the root: a right click on it creates at the top level.
		let world_row = title.map(|title| {
			let toggle = arrow(self.world_open, true, cx).on_mouse_down(
				MouseButton::Left,
				cx.listener(|this, _, _, cx| {
					this.world_open = !this.world_open;
					cx.notify();
					cx.stop_propagation();
				}),
			);
			div()
				.flex()
				.items_center()
				.pl(px(4.0))
				.py_0p5()
				.font_weight(FontWeight::SEMIBOLD)
				.on_mouse_down(
					MouseButton::Right,
					cx.listener(|this, event: &MouseDownEvent, _, cx| {
						this.open_menu(event.position, None, cx);
						cx.stop_propagation();
					}),
				)
				.child(toggle)
				.child(title)
		});

		let lines = rows.into_iter().map(|row| {
			let entity = row.entity;
			let open = !self.collapsed.contains(&entity);
			let toggle = arrow(open, row.has_children, cx).on_mouse_down(
				MouseButton::Left,
				cx.listener(move |this, _, _, cx| {
					if !this.collapsed.remove(&entity) {
						this.collapsed.insert(entity);
					}
					cx.notify();
					// Otherwise the row would also get the click.
					cx.stop_propagation();
				}),
			);
			let line = div()
				.flex()
				.items_center()
				.pl(px(4.0 + 12.0 * row.depth as f32))
				.py_0p5()
				.on_mouse_down(MouseButton::Left, move |_, _, cx| selection::select(Some(entity), cx))
				.on_mouse_down(
					MouseButton::Right,
					cx.listener(move |this, event: &MouseDownEvent, _, cx| {
						// A right click on a row creates under that entity.
						this.open_menu(event.position, Some(entity), cx);
						cx.stop_propagation();
					}),
				)
				.child(toggle)
				.child(row.name);
			if selected == Some(entity) {
				line.bg(theme::color(cx, "selection"))
			} else {
				line
			}
		});

		// The empty space under the rows creates at the root too.
		let list = div()
			.id("hierarchy-list")
			.flex_1()
			.min_h_0()
			.overflow_y_scroll()
			.flex()
			.flex_col()
			.on_mouse_down(
				MouseButton::Right,
				cx.listener(|this, event: &MouseDownEvent, _, cx| this.open_menu(event.position, None, cx)),
			)
			.children(world_row)
			.children(lines);

		let width = window.viewport_size().width;
		let popup = self.menu.as_ref().map(|menu| self.context_menu(menu, width, cx));
		crate::pane("Hierarchy", cx).child(list).children(popup)
	}
}
