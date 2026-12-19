use std::path::{Component, Path};

use rmcp::{handler::server::wrapper::Parameters, tool, tool_router};
use serde::Serialize;
use serde_json::{Value, json};

#[allow(clippy::wildcard_imports)]
use crate::{bridge::send_command, params::*};

#[derive(Clone)]
pub struct ZenithMcp;

impl ZenithMcp {
	pub const fn new() -> Self {
		Self
	}
}

/// Sends a command and turns the editor result into tool output.
async fn call(command: &str, payload: Value) -> String {
	match send_command(command, payload).await {
		Ok(Value::Null) => "OK".to_string(),
		Ok(result) => serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string()),
		Err(error) => format!("Error: {error}"),
	}
}

async fn call_with<T: Serialize + Sync>(command: &str, params: &T) -> String {
	match serde_json::to_value(params) {
		Ok(payload) => call(command, payload).await,
		Err(error) => format!("Error: {error}"),
	}
}

/// Rejects absolute paths and paths that leave the project folder.
fn check_project_path(path: &str) -> Result<(), String> {
	let escapes = Path::new(path)
		.components()
		.any(|part| matches!(part, Component::ParentDir | Component::RootDir | Component::Prefix(_)));

	if escapes || path.contains(':') {
		return Err(format!("Path '{path}' must be relative and stay inside the project"));
	}

	Ok(())
}

async fn call_with_path(command: &str, params: &ProjectPathParams) -> String {
	match check_project_path(&params.path) {
		Ok(()) => call_with(command, params).await,
		Err(error) => format!("Error: {error}"),
	}
}

#[tool_router(server_handler)]
impl ZenithMcp {
	// Connection

	#[tool(description = "Check that the MCP server works. Returns Hello, World!")]
	#[allow(clippy::unused_self)] // a tool takes `&self`
	fn hello_world(&self) -> String {
		"Hello, World!".to_string()
	}

	// Entity

	#[tool(description = "Create an empty entity. Returns its id.")]
	async fn create_entity(&self, Parameters(params): Parameters<CreateEntityParams>) -> String {
		call_with("create_entity", &params).await
	}

	#[tool(description = "Delete an entity and its children. Undoable.")]
	async fn delete_entity(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("delete_entity", &params).await
	}

	#[tool(description = "Copy an entity with its components and children. Returns the new id.")]
	async fn duplicate_entity(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("duplicate_entity", &params).await
	}

	#[tool(description = "Rename an entity.")]
	async fn rename_entity(&self, Parameters(params): Parameters<RenameEntityParams>) -> String {
		call_with("rename_entity", &params).await
	}

	#[tool(description = "Enable or disable an entity.")]
	async fn set_entity_enabled(&self, Parameters(params): Parameters<SetEnabledParams>) -> String {
		call_with("set_entity_enabled", &params).await
	}

	#[tool(description = "Find entities by name or component. No filters returns all entities.")]
	async fn find_entities(&self, Parameters(params): Parameters<FindEntitiesParams>) -> String {
		call_with("find_entities", &params).await
	}

	// Components

	#[tool(description = "Add a component to an entity. Missing fields use default values.")]
	async fn add_component(&self, Parameters(params): Parameters<AddComponentParams>) -> String {
		call_with("add_component", &params).await
	}

	#[tool(description = "Change only the given fields of a component.")]
	async fn modify_component(&self, Parameters(params): Parameters<ModifyComponentParams>) -> String {
		call_with("modify_component", &params).await
	}

	#[tool(description = "Remove a component from an entity.")]
	async fn remove_component(&self, Parameters(params): Parameters<ComponentNameParams>) -> String {
		call_with("remove_component", &params).await
	}

	#[tool(description = "List all components of an entity with their field values.")]
	async fn list_components(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("list_components", &params).await
	}

	#[tool(description = "Get the fields and types of a component. Call before add or modify.")]
	async fn get_component_schema(&self, Parameters(params): Parameters<SchemaParams>) -> String {
		call_with("get_component_schema", &params).await
	}

	// Hierarchy

	#[tool(description = "Set the parent of an entity. null parent makes it a root.")]
	async fn set_parent(&self, Parameters(params): Parameters<SetParentParams>) -> String {
		call_with("set_parent", &params).await
	}

	#[tool(description = "Get the parent id of an entity, or null.")]
	async fn get_parent(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("get_parent", &params).await
	}

	#[tool(description = "Get the direct children of an entity.")]
	async fn get_children(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("get_children", &params).await
	}

	// Transform

	#[tool(description = "Write the Transform component, relative to the parent.")]
	async fn set_local_transform(&self, Parameters(params): Parameters<TransformParams>) -> String {
		call_with("set_local_transform", &params).await
	}

	#[tool(description = "Set the transform in world space.")]
	async fn set_world_transform(&self, Parameters(params): Parameters<TransformParams>) -> String {
		call_with("set_world_transform", &params).await
	}

	// World

	#[tool(description = "Create a new world. Fails if the current world has unsaved changes.")]
	async fn create_world(&self, Parameters(params): Parameters<ProjectPathParams>) -> String {
		call_with_path("create_world", &params).await
	}

	#[tool(description = "Save the current world.")]
	async fn save_world(&self, Parameters(params): Parameters<SaveWorldParams>) -> String {
		if let Some(path) = &params.path
			&& let Err(error) = check_project_path(path)
		{
			return format!("Error: {error}");
		}

		call_with("save_world", &params).await
	}

	#[tool(description = "Load a world. Fails if the current world has unsaved changes.")]
	async fn load_world(&self, Parameters(params): Parameters<ProjectPathParams>) -> String {
		call_with_path("load_world", &params).await
	}

	// Runtime

	#[tool(description = "Start Play mode. Edits made in Play mode are lost on stop.")]
	async fn play(&self) -> String {
		call("play", json!({})).await
	}

	#[tool(description = "Stop Play mode and restore the edit state.")]
	async fn stop(&self) -> String {
		call("stop", json!({})).await
	}

	#[tool(description = "Pause the runtime.")]
	async fn pause(&self) -> String {
		call("pause", json!({})).await
	}

	#[tool(description = "Resume the runtime.")]
	async fn resume(&self) -> String {
		call("resume", json!({})).await
	}

	#[tool(description = "Rebuild the project. Returns build errors.")]
	async fn recompile(&self) -> String {
		call("recompile", json!({})).await
	}

	#[tool(description = "Get the runtime state: editing, playing or paused.")]
	async fn get_runtime_status(&self) -> String {
		call("get_runtime_status", json!({})).await
	}

	#[tool(description = "Get the latest console lines.")]
	async fn get_console(&self, Parameters(params): Parameters<ConsoleParams>) -> String {
		call_with("get_console", &params).await
	}

	#[tool(description = "Clear the console.")]
	async fn clear_console(&self) -> String {
		call("clear_console", json!({})).await
	}

	#[tool(description = "Get current build and runtime errors.")]
	async fn get_errors(&self) -> String {
		call("get_errors", json!({})).await
	}

	#[tool(description = "Get FPS and frame time.")]
	async fn get_frame_stats(&self) -> String {
		call("get_frame_stats", json!({})).await
	}

	#[tool(description = "Get memory usage.")]
	async fn get_memory_stats(&self) -> String {
		call("get_memory_stats", json!({})).await
	}

	// Editor

	#[tool(description = "Undo the last editor action.")]
	async fn undo(&self) -> String {
		call("undo", json!({})).await
	}

	#[tool(description = "Redo the last undone editor action.")]
	async fn redo(&self) -> String {
		call("redo", json!({})).await
	}

	#[tool(description = "Get the selected entities.")]
	async fn get_selection(&self) -> String {
		call("get_selection", json!({})).await
	}

	#[tool(description = "Select the given entities. Empty list clears the selection.")]
	async fn set_selection(&self, Parameters(params): Parameters<SelectionParams>) -> String {
		call_with("set_selection", &params).await
	}

	#[tool(description = "Move the viewport camera to an entity.")]
	async fn focus_entity(&self, Parameters(params): Parameters<EntityIdParams>) -> String {
		call_with("focus_entity", &params).await
	}

	#[tool(description = "Take a screenshot of the editor window or the viewport.")]
	async fn take_screenshot(&self, Parameters(params): Parameters<ScreenshotParams>) -> String {
		call_with("take_screenshot", &params).await
	}

	#[tool(description = "Run several tool calls in order as one undo step.")]
	async fn execute_batch(&self, Parameters(params): Parameters<BatchParams>) -> String {
		for operation in &params.operations {
			if let Some(path) = operation.payload.get("path").and_then(Value::as_str)
				&& let Err(error) = check_project_path(path)
			{
				return format!("Error in '{}': {error}", operation.command);
			}
		}

		call_with("execute_batch", &params).await
	}

	// Assets and scripts

	#[tool(description = "List project assets. Optional search by name and type.")]
	async fn list_assets(&self, Parameters(params): Parameters<AssetSearchParams>) -> String {
		call_with("list_assets", &params).await
	}

	#[tool(description = "Delete an asset inside the project.")]
	async fn delete_asset(&self, Parameters(params): Parameters<ProjectPathParams>) -> String {
		call_with_path("delete_asset", &params).await
	}

	#[tool(description = "Create a script from the template.")]
	async fn create_script(&self, Parameters(params): Parameters<ProjectPathParams>) -> String {
		call_with_path("create_script", &params).await
	}

	#[tool(description = "Delete a script inside the project.")]
	async fn delete_script(&self, Parameters(params): Parameters<ProjectPathParams>) -> String {
		call_with_path("delete_script", &params).await
	}

	// Docs

	#[tool(description = "Search the engine docs.")]
	async fn get_docs(&self, Parameters(params): Parameters<DocsParams>) -> String {
		call_with("get_docs", &params).await
	}

	#[tool(description = "Get a chapter of the Zenith book.")]
	async fn get_book_chapter(&self, Parameters(params): Parameters<ChapterParams>) -> String {
		call_with("get_book_chapter", &params).await
	}
}
