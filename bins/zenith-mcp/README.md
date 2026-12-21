# Zenith MCP

MCP server for ZenithEditor.

## Warning

Currently tested only with MCP Inspector and intended for Claude Code.
Other clients (for example Gemini) may reject optional fields in tool schemas.

## Build

cargo build --release -p zenith-mcp

## Editor connection

Default address:

ws://127.0.0.1:5555

## Message format

{
    "id": "uuid",
    "type": "command",
    "command": "play",
    "payload": {}
}

## Tools

All paths are relative to the project root. Paths outside the project are rejected.
Every scene edit goes through the editor undo stack.
Every tool returns the result of the operation, not just "sent".

### Entity

| Tool | Arguments | Description |
| --- | --- | --- |
| `create_entity` | `name?: string`, `parent_id?: EntityId` | Creates an empty entity and returns its id. |
| `delete_entity` | `entity_id: EntityId` | Deletes the entity and its children. Undoable. |
| `duplicate_entity` | `entity_id: EntityId` | Copies the entity with components and children. Returns the new id. |
| `rename_entity` | `entity_id: EntityId`, `name: string` | Renames the entity. |
| `set_entity_enabled` | `entity_id: EntityId`, `enabled: bool` | Enables or disables the entity. |
| `get_entity` | `entity_id: EntityId` | Returns the entity's name, enabled state, parent, children and components in one call. |
| `find_entities` | `name?: string`, `component?: string` | Finds entities by name or component. No filters returns all. |

### Components

| Tool | Arguments | Description |
| --- | --- | --- |
| `list_component_types` | `filter?: string` | Lists all component types registered in the project, engine and project ones. |
| `add_component` | `entity_id: EntityId`, `component: string`, `values?: object` | Adds a component, with default values unless given. |
| `modify_component` | `entity_id: EntityId`, `component: string`, `values: object` | Changes only the listed fields. |
| `remove_component` | `entity_id: EntityId`, `component: string` | Removes the component from the entity. |
| `list_components` | `entity_id: EntityId` | Returns all components of the entity with field values. |
| `get_component_schema` | `component: string` | Returns the component's fields and their types. |

### Hierarchy

| Tool | Arguments | Description |
| --- | --- | --- |
| `set_parent` | `entity_id: EntityId`, `parent_id: EntityId \| null` | Sets the parent. `null` makes the entity a root. |
| `get_parent` | `entity_id: EntityId` | Returns the parent id or `null`. |
| `get_children` | `entity_id: EntityId` | Returns the direct children. |

### Transform

| Tool | Arguments | Description |
| --- | --- | --- |
| `set_local_transform` | `entity_id: EntityId`, `position?`, `rotation?`, `scale?` | Writes the Transform component, relative to the parent. |
| `set_world_transform` | `entity_id: EntityId`, `position?`, `rotation?`, `scale?` | Sets the transform in world space. |
| `get_world_transform` | `entity_id: EntityId` | Returns the position, rotation and scale in world space. |

### World

| Tool | Arguments | Description |
| --- | --- | --- |
| `get_world_info` | - | Returns the path of the open world and whether it has unsaved changes. |
| `create_world` | `path: string` | Creates a new world. Fails if the current one has unsaved changes. |
| `save_world` | `path?: string` | Saves the current world. |
| `load_world` | `path: string` | Loads a world. Fails if the current one has unsaved changes. |

### Runtime

| Tool | Arguments | Description |
| --- | --- | --- |
| `play` | - | Starts Play mode. Edits made in Play mode are lost on `stop`. |
| `stop` | - | Stops Play mode and restores the edit state. |
| `pause` | - | Pauses the runtime. |
| `resume` | - | Resumes the runtime. |
| `recompile` | - | Rebuilds the project and returns build errors. |
| `get_runtime_status` | - | Returns editing, playing or paused. |
| `get_console` | `limit?: number`, `level?: "error" \| "warning" \| "info"` | Returns the latest console lines, optionally only of one level and above. |
| `clear_console` | - | Clears the console. |
| `get_errors` | - | Returns current build and runtime errors. |
| `get_frame_stats` | - | Returns FPS and frame time. |
| `get_memory_stats` | - | Returns memory usage. |

### Scripting

| Tool | Arguments | Description |
| --- | --- | --- |
| `eval_script` | `source: string`, `context: "editor" \| "play"` | Runs a script snippet in the editor or the running game. Returns its result and output. |
| `call_function` | `path: string`, `function: string`, `args?: any[]` | Calls an exported script function and returns its result. |
| `run_tests` | `filter?: string` | Runs project tests. Returns passed, failed and their messages. |

### Play input

| Tool | Arguments | Description |
| --- | --- | --- |
| `send_key` | `key: string`, `action: "press" \| "release" \| "tap"` | Sends a key event to the running game. |
| `send_mouse` | `position?: [x, y]`, `button?: string`, `action?: "move" \| "press" \| "release" \| "click"` | Sends a mouse event in viewport coordinates. |
| `trigger_action` | `action: string`, `value?: number \| [x, y]` | Fires an Input Action directly, without a device. |
| `wait_frames` | `frames: number` | Advances the game by N frames and returns. |

`list_components` also works in Play mode and returns live values.

### Physics and space

| Tool | Arguments | Description |
| --- | --- | --- |
| `raycast` | `origin`, `direction`, `max_distance?` | Returns the hit entity, point, normal and distance, or `null`. |
| `get_bounds` | `entity_id: EntityId`, `space?: "local" \| "world"` | Returns the entity's bounding box, children included. |
| `overlap_point` | `point`, `radius?` | Returns the entities at or near a point. |

### Build

| Tool | Arguments | Description |
| --- | --- | --- |
| `build_project` | `target?: string`, `profile?: "debug" \| "release"` | Builds the game and returns the output path or the errors. |
| `start_instance` | `role: "host" \| "client"`, `address?: string` | Starts another game instance for network tests. Returns its id. |
| `stop_instance` | `instance: string` | Stops that instance. |

### Editor

| Tool | Arguments | Description |
| --- | --- | --- |
| `undo` | - | Undoes the last action. |
| `redo` | - | Redoes the last undone action. |
| `get_undo_history` | `limit?: number` | Returns the latest undo and redo steps, so you can see what `undo` will revert. |
| `get_selection` | - | Returns the selected entities. |
| `set_selection` | `entity_ids: EntityId[]` | Selects the given entities. |
| `focus_entity` | `entity_id: EntityId` | Moves the viewport camera to the entity. |
| `execute_batch` | `operations: object[]` | Runs several tool calls in order as one undo step. |

### Assets and scripts

| Tool | Arguments | Description |
| --- | --- | --- |
| `list_assets` | `name?: string`, `type?: string` | Lists project assets, with optional search. |
| `get_asset` | `path: string` | Returns an asset's type, import settings and data. |
| `import_asset` | `source: string`, `path: string`, `settings?: object` | Imports glTF, FBX or a texture with settings (scale, colliders, sRGB). |
| `create_asset` | `path: string`, `type: string`, `values?: object` | Creates a data asset, such as a recipe, item or wave. |
| `modify_asset` | `path: string`, `values: object` | Changes only the listed fields of an asset. |
| `move_asset` | `path: string`, `new_path: string` | Moves or renames an asset. References by UUID stay valid. |
| `create_material` | `path: string`, `values?: object` | Creates a PBR material. |
| `create_prefab` | `entity_id: EntityId`, `path: string` | Saves an entity with its children as a prefab. |
| `instantiate_prefab` | `path: string`, `parent_id?: EntityId` | Places a prefab in the world and returns its id. |
| `delete_asset` | `path: string` | Deletes an asset inside the project. |
| `create_script` | `path: string` | Creates a script from the template. |
| `read_script` | `path: string` | Returns the script's source. |
| `write_script` | `path: string`, `source: string` | Replaces the script's source. Run `recompile` to apply it. |
| `delete_script` | `path: string` | Deletes a script inside the project. |

### Asset references

Any field that points to another asset takes `{ "$asset": "<uuid or path>" }`.
Tools return references in the same form.
Render graphs are assets: edit post-processing with `get_asset` and `modify_asset`.

### Additions

| Tool | Arguments | Description |
| --- | --- | --- |
| `create_shader` | `path: string`, `source: string` | Creates a WESL shader and returns compile errors. |
| `take_screenshot` | `target: "editor" \| "viewport" \| "camera"`, `camera_id?: EntityId`, `region?: [x, y, w, h]` | Returns a screenshot, optionally from a given camera or region. |
| `get_project_settings` | `section?: string` | Returns project settings: layers, physics, input, build worlds. |
| `modify_project_settings` | `section: string`, `values: object` | Changes only the listed settings. |

### Docs

| Tool | Arguments | Description |
| --- | --- | --- |
| `get_docs` | `query: string` | Searches the engine docs. |
| `list_book_chapters` | - | Returns the table of contents of the Zenith book. |
| `get_book_chapter` | `chapter: string` | Returns a chapter of the Zenith book. |
| `hello_world` | - | Checks that the editor is connected. |
