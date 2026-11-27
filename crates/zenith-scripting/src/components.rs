use bevy_ecs::{
	component::Component, entity::Entity, lifecycle::HookContext, resource::Resource, world::DeferredWorld,
};
use serde::{Deserialize, Serialize};

use crate::scripting::Scripting;

/// Scripts on an entity, by name (`Player`, `Door`). Saved with the world.
#[derive(Component, Debug, Clone, Default, Serialize, Deserialize)]
#[component(on_remove = scripts_removed)]
#[serde(rename_all = "PascalCase")]
pub struct Scripts {
	pub names: Vec<String>,
}

/// The runtime has made instances for this entity's [`Scripts`]. Not saved.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ScriptsCreated;

/// Entities whose scripts are destroyed once the runtime is back in the world
#[derive(Resource, Debug, Default)]
pub struct PendingDestroy(pub Vec<Entity>);

/// Runs before the components go, so `on_destroy` still sees them
fn scripts_removed(mut world: DeferredWorld, ctx: HookContext) {
	let entity = ctx.entity;

	if let Some(mut scripting) = world.get_resource_mut::<Scripting>() {
		scripting.get().despawn(entity);
	} else if let Some(mut pending) = world.get_resource_mut::<PendingDestroy>() {
		// A script removed it during a frame: the runtime is taken out
		pending.0.push(entity);
	} else {
		zenith_log::warn!(target: "zenith_script", ?entity, "scripts removed, but there is no runtime");
	}

	// The entity may live on: let it get scripts again later
	world.commands().entity(entity).try_remove::<ScriptsCreated>();
}
