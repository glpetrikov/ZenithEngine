use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

// Optional fields use `serde(default)` + `schemars(with = ...)` so the schema
// has a single type instead of ["type", "null"]. Gemini rejects type arrays.

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct EntityIdParams {
	/// Target entity id.
	pub entity_id: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CreateEntityParams {
	/// Entity name.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub name: Option<String>,
	/// Parent entity id. Root if not set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub parent_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RenameEntityParams {
	/// Target entity id.
	pub entity_id: String,
	/// New name.
	pub name: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SetEnabledParams {
	/// Target entity id.
	pub entity_id: String,
	/// true to enable, false to disable.
	pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct FindEntitiesParams {
	/// Part of the entity name.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub name: Option<String>,
	/// Only entities that have this component.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub component: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct AddComponentParams {
	/// Target entity id.
	pub entity_id: String,
	/// Component type name.
	pub component: String,
	/// Field values. Defaults are used for missing fields.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "Map<String, Value>")]
	pub data: Option<Map<String, Value>>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ModifyComponentParams {
	/// Target entity id.
	pub entity_id: String,
	/// Component type name.
	pub component: String,
	/// Only the fields to change.
	pub data: Map<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ComponentNameParams {
	/// Target entity id.
	pub entity_id: String,
	/// Component type name.
	pub component: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SchemaParams {
	/// Component type name.
	pub component: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SetParentParams {
	/// Child entity id.
	pub entity_id: String,
	/// Parent entity id. Not set makes the entity a root.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub parent_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct TransformParams {
	/// Target entity id.
	pub entity_id: String,
	/// Position [x, y, z]. Not set keeps the current value.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "[f32; 3]")]
	pub position: Option<[f32; 3]>,
	/// Rotation in degrees [x, y, z]. Not set keeps the current value.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "[f32; 3]")]
	pub rotation: Option<[f32; 3]>,
	/// Scale [x, y, z]. Not set keeps the current value.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "[f32; 3]")]
	pub scale: Option<[f32; 3]>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectPathParams {
	/// Path relative to the project root.
	pub path: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SaveWorldParams {
	/// Path relative to the project root. Current world path if not set.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub path: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ConsoleParams {
	/// How many latest lines to return.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "u32")]
	pub limit: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct SelectionParams {
	/// Entities to select. Empty clears the selection.
	pub entity_ids: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotTarget {
	Editor,
	Viewport,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ScreenshotParams {
	/// What to capture.
	pub target: ScreenshotTarget,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct BatchOperation {
	/// Tool name, for example `create_entity`.
	pub command: String,
	/// Tool arguments.
	pub payload: Map<String, Value>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct BatchParams {
	/// Operations to run in order as one undo step.
	pub operations: Vec<BatchOperation>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct AssetSearchParams {
	/// Part of the asset name.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub name: Option<String>,
	/// Asset type, for example mesh or texture.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(with = "String")]
	pub asset_type: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DocsParams {
	/// Search query.
	pub query: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChapterParams {
	/// Chapter name or number.
	pub chapter: String,
}
