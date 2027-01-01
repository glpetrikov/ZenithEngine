use bevy_ecs::{
	component::Component, entity::Entity, lifecycle::HookContext, resource::Resource, world::DeferredWorld,
};
use serde::{Deserialize, Serialize};
use zenith_registry::ComponentRegistry;
use zenith_types::Version;

use crate::scripting::Scripting;

/// One script: the module (`name` in Build.toml) and the script inside it
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScriptRef {
	pub module: String,
	pub name: String,
}

impl ScriptRef {
	pub fn new(module: &str, name: &str) -> Self {
		Self {
			module: module.to_string(),
			name: name.to_string(),
		}
	}
}

/// Scripts on an entity. Saved with the world.
#[derive(Component, Debug, Clone, Default, Serialize, Deserialize)]
#[component(on_remove = scripts_removed)]
#[serde(rename_all = "PascalCase")]
pub struct Scripts {
	pub list: Vec<ScriptRef>,
}

/// Lets worlds save and load [`Scripts`]
pub fn register_components(registry: &mut ComponentRegistry) {
	registry.register::<Scripts>("zenith_engine.scripts", Version::new(1, 0, 0));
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
