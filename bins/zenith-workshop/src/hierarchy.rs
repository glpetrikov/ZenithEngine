use bevy_ecs::{
	entity::Entity,
	hierarchy::{ChildOf, Children},
	query::With,
	world::World,
};
use zenith_components::{Name, Transform};

/// One line of the tree.
struct Row {
	entity: Entity,
	name: String,
	depth: usize,
}

/// Root entities (with a Transform and no parent) and their children, depth
/// first.
fn rows(world: &World) -> Vec<Row> {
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
		push(world, root, 0, &mut out);
	}
	out
}

fn push(world: &World, entity: Entity, depth: usize, out: &mut Vec<Row>) {
	let name = world
		.get::<Name>(entity)
		.map_or_else(|| format!("Entity {}", entity.index()), |name| name.name.clone());
	out.push(Row { entity, name, depth });
	if let Some(children) = world.get::<Children>(entity) {
		for &child in children {
			push(world, child, depth + 1, out);
		}
	}
}

use gpui::{Context, MouseButton, Window, div, prelude::*, px};

use crate::{
	selection::{self, Selection},
	theme,
	viewport::Viewport,
};

pub struct Hierarchy {
	viewport: gpui::Entity<Viewport>,
}

impl Hierarchy {
	pub fn new(viewport: gpui::Entity<Viewport>) -> Self {
		Self { viewport }
	}
}

impl Render for Hierarchy {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		// The world changes every frame, so the tree is rebuilt with it.
		window.request_animation_frame();
		let rows = self
			.viewport
			.read(cx)
			.world()
			.map(|world| rows(world.world()))
			.unwrap_or_default();
		let selected = cx.global::<Selection>().0;

		let list = div().flex().flex_col().children(rows.into_iter().map(|row| {
			let entity = row.entity;
			let line = div()
				.pl(px(8.0 + 12.0 * row.depth as f32))
				.py_0p5()
				.on_mouse_down(MouseButton::Left, move |_, _, cx| selection::select(Some(entity), cx))
				.child(row.name);
			if selected == Some(entity) {
				line.bg(theme::color(cx, "selection"))
			} else {
				line
			}
		}));

		crate::pane("Hierarchy", cx).child(list)
	}
}
