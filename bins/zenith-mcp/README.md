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
| `create_entity` | `name?: string`, `parent?: EntityId` | Creates an empty entity and returns its id. |
| `delete_entity` | `entity: EntityId` | Deletes the entity and its children. Undoable. |
| `duplicate_entity` | `entity: EntityId` | Copies the entity with components and children. Returns the new id. |
| `rename_entity` | `entity: EntityId`, `name: string` | Renames the entity. |
| `set_entity_enabled` | `entity: EntityId`, `enabled: bool` | Enables or disables the entity. |
| `find_entities` | `name?: string`, `component?: string` | Finds entities by name or component. No filters returns all. |

### Components

| Tool | Arguments | Description |
| --- | --- | --- |
| `add_component` | `entity: EntityId`, `component: string`, `values?: object` | Adds a component, with default values unless given. |
| `modify_component` | `entity: EntityId`, `component: string`, `values: object` | Changes only the listed fields. |
| `remove_component` | `entity: EntityId`, `component: string` | Removes the component from the entity. |
| `list_components` | `entity: EntityId` | Returns all components of the entity with field values. |
| `get_component_schema` | `component: string` | Returns the component's fields and their types. |

### Hierarchy

| Tool | Arguments | Description |
| --- | --- | --- |
| `set_parent` | `entity: EntityId`, `parent: EntityId \| null` | Sets the parent. `null` makes the entity a root. |
| `get_parent` | `entity: EntityId` | Returns the parent id or `null`. |
| `get_children` | `entity: EntityId` | Returns the direct children. |

### Transform

| Tool | Arguments | Description |
| --- | --- | --- |
| `set_local_transform` | `entity: EntityId`, `position?`, `rotation?`, `scale?` | Writes the Transform component, relative to the parent. |
| `set_world_transform` | `entity: EntityId`, `position?`, `rotation?`, `scale?` | Sets the transform in world space. |

### World

| Tool | Arguments | Description |
| --- | --- | --- |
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
| `get_console` | `limit?: number` | Returns the latest console lines. |
| `clear_console` | - | Clears the console. |
| `get_errors` | - | Returns current build and runtime errors. |
| `get_frame_stats` | - | Returns FPS and frame time. |
| `get_memory_stats` | - | Returns memory usage. |

### Editor

| Tool | Arguments | Description |
| --- | --- | --- |
| `undo` | - | Undoes the last action. |
| `redo` | - | Redoes the last undone action. |
| `get_selection` | - | Returns the selected entities. |
| `set_selection` | `entities: EntityId[]` | Selects the given entities. |
| `focus_entity` | `entity_id: EntityId` | Moves the viewport camera to the entity. |
| `take_screenshot` | `target: "editor" \| "viewport"` | Returns a screenshot of the editor or the viewport. |
| `execute_batch` | `operations: object[]` | Runs several tool calls in order as one undo step. |

### Assets and scripts

| Tool | Arguments | Description |
| --- | --- | --- |
| `list_assets` | `name?: string`, `type?: string` | Lists project assets, with optional search. |
| `delete_asset` | `path: string` | Deletes an asset inside the project. |
| `create_script` | `path: string` | Creates a script from the template. |
| `delete_script` | `path: string` | Deletes a script inside the project. |

### Docs

| Tool | Arguments | Description |
| --- | --- | --- |
| `get_docs` | `query: string` | Searches the engine docs. |
| `get_book_chapter` | `chapter: string` | Returns a chapter of the Zenith book. |
| `hello_world` | - | Checks that the editor is connected. |
