use bevy_ecs::entity::Entity;
use gpui::{App, Global};

use crate::undo::{self, Command};

/// The entity selected in the editor, if any.
#[derive(Default)]
pub struct Selection(pub Option<Entity>);

impl Global for Selection {}

struct Select {
	from: Option<Entity>,
	to: Option<Entity>,
}

impl Command for Select {
	fn name(&self) -> String {
		"Select".to_string()
	}

	fn apply(&mut self, cx: &mut App) {
		cx.global_mut::<Selection>().0 = self.to;
	}

	fn revert(&mut self, cx: &mut App) {
		cx.global_mut::<Selection>().0 = self.from;
	}
}

/// Selects an entity, or nothing, as one undo step.
pub fn select(entity: Option<Entity>, cx: &mut App) {
	let from = cx.global::<Selection>().0;
	if from != entity {
		undo::execute(Box::new(Select { from, to: entity }), cx);
	}
}
