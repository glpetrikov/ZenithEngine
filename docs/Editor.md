# Editor: `bins/zenith_editor`

Everything about the editor in one place. It was part of
[renderer-plan.md](renderer-plan.md); the renderer plan now keeps only the
renderer. The colors and styles of the editor are in
[editor-themes.md](editor-themes.md); the sky, color and depth of field that
the editor camera copies are in section 25 of the renderer plan.

The editor draws with Dear ImGui (docking), `dear-imguizmo` for the gizmo and
`dear-imnodes` for the graph editor. It is being rewritten by Gleb; the
renderer side (the passes, `GraphId::EDITOR`, `ExtraViews`, `RenderTargets`)
stays in `zenith-renderer`.

## What is done

### Viewport (done)

The texture in ImGui, the editor camera, hot
reload (of shaders too), replacing a source, the editor passes
(`editor.grid`, `editor.gizmos`, `editor.outline`). Also ImGuizmo
(the transform gizmo: move, rotate, scale of the selected entity, drawn
by ImGui over the viewport texture, not a render pass; it needs the view
and projection matrices of the editor camera, which the editor already
has).

*Done:* the renderer has `GraphId::EDITOR` (`editor_graph.json`: the
built-in graph plus `editor.grid`, `editor.gizmos`, `editor.outline`, all
drawing lines with `Zenith/lines` over the scene with a depth test). The
grid is lines on `y = 0` that fade out; the gizmos are the lines of the
`GizmoLines` resource (the editor puts the marks of lights and cameras
there); the outline is the box of each model in `EditorSelection` (the
bounds are kept in `GpuMesh`), not a silhouette. `uninstall` /
`install_again` move the renderer with its cache from one world to
another. In `zenith_editor`: `scene_view` draws the shown world into a
texture through the shared device and registers it with `dear-imgui-wgpu`
(resized to the panel); `camera` is the editor camera (right mouse button
and WASD/QE to fly, wheel, `F` to focus); `viewport_panel` has the
Viewport, the Hierarchy and the list of worlds, and the ImGuizmo gizmo
(`dear-imguizmo` 0.18, `W`/`E`/`R`, local or world axes) whose result is
written back into `Transform` and marks the world as changed. The editor
writes the engine's shaders into a project once, and watches
`Assets/` with `Project::watch`: a changed shader sets `ReloadShaders`, a
changed asset is invalidated in the cache, a new or removed one makes the
registry read again. File → Replace Source uses `ops::replace_source`;
the watcher does the rest. Left out: picking by a click in the picture,
the Game panel, a silhouette outline; the window was not run by hand
(only the parts without a window are tested), and a project with no
world shows nothing in the Viewport.

### Graph editor (done)

*Done:* the panel Render Graph (Window menu): a list of the graphs of the renderer and of the project (`.zenithgraph` assets, loaded on a click), nodes and pins made from `PassDesc` (a pin is colored by what its slot carries, a title by the category of its pass), parameters as ImGui widgets made from `ParamDesc` right in the node, links by dragging (checked: output to input, the same kind of slot, not to itself; Ctrl-drag detaches), delete with the Delete key, adding a node from a menu on right click (by category), every edit goes into `Renderer::set_graph`, which compiles it, so the errors and warnings of the compiler are listed under the nodes and the nodes with errors are red; the last version that compiled keeps running. Save writes a project graph back, Save As puts a copy with a new id into `Assets/Graphs`; "Show in Viewport" draws the Viewport with the graph being edited; "Main graph" makes it the main one. Node positions come from the file, nodes without one are laid out in columns by depth, and the positions imnodes holds are written back. The pieces without a window (pins, links, layout, parameters, a UI run with no window) are tested; the panel was not run by hand. Left out: undo, copy and paste of nodes, a view of the textures of a graph (stage 20), renaming a graph.

## Design



### The viewport

1. `Gfx` makes the device and the renderer gets it through
   `Renderer::from_device`. The surface stays with the editor.
2. The editor makes a target in `RenderTargets` (`RENDER_ATTACHMENT |
   TEXTURE_BINDING`) and registers its view with `dear-imgui-wgpu`.
   **[verify]** the API for an external texture in 0.18.
3. Every frame: the size of the panel in pixels; if it changed,
   `targets.resize(..)` and a new registration. The size is at least 1 and at
   most `max_texture_dimension_2d`.
4. The editor puts the view of its camera into `ExtraViews` with
   `graph: Some(EDITOR_GRAPH)` (the main graph plus grid, gizmos and outline)
   and runs the render schedule.
5. The commands of the world are submitted before those of ImGui, so the
   panel shows the frame of now.

The Game panel: cameras with `CameraTarget::Window` are redirected into its
texture.

### The panels (UE-like layout)

The four panels that matter most, in this order of importance: **Details**,
**Hierarchy**, **File Explorer**, **Viewport**. The default layout is the one
of Unreal Engine, not of Unity: the Viewport in the middle and big, the
Hierarchy (what UE calls the Outliner) on the right at the top, the Details
(the same name as in UE) on the right below it, and the file panel along the whole
bottom edge. The docking layout is saved with the editor settings as it is
now (`EditorLayout.ini`).

- **Hierarchy.** The entities of the shown world as a tree with the name and
  an icon by what the entity has (model, light, camera, sprite). A search
  box, selecting with a click, Ctrl/Shift for several, rename, delete,
  duplicate, drag to make a child. Needs a parent/child component in
  `zenith_components` (**[verify]** it does not exist yet: today the world is
  flat). The selection is the same everywhere: the Viewport, the Hierarchy
  and the Details share it.
- **Details.** For the selected entity: the name and the active flag, then
  one collapsible block per component, with a widget per field, made from
  the registry of components (`zenith_registry`: the names and the types of
  the fields), so a component of a game shows up without code in the
  editor. `Add Component` with a search, remove a component, reset to
  default, a lock, multi-edit when several entities are selected. Every
  change marks the world as changed. Asset fields (a model, a material, a
  texture) take a drag from the File Explorer. Transform is the first block.
- **Viewport.** Besides what stage 11 did: **selection by a click in the
  picture** (a ray against the bounds of the models, then the nearest hit;
  an ID pass can replace it later), box selection by dragging, Ctrl/Shift to
  add, the outline (`editor.outline`) of everything selected, the gizmo on
  the selection, and a hover highlight.
- **File Explorer** (the name is a proposal, see below). Like the Content
  Browser of UE: a tree of folders on the left, the files of the chosen
  folder as tiles or a list on the right, a path bar with breadcrumbs, a
  search and a filter by the kind of asset, a size slider for the tiles.
  **Favorites** at the top of the tree: a folder or an asset is added with
  a right click and stays. **Opened folders are remembered**: which folders
  of the tree are expanded, which folder is open, the scroll, the view mode
  and the favorites are saved per project (in `Settings/`, not in the
  world) and come back when the editor or the project is opened again;
  closing a panel does not forget the open folder. Drag and drop to move
  (through `ops::move_asset`, so ids stay), rename, delete (to the trash of
  the project), import by dropping files in, a thumbnail for pictures and
  models, a context menu with Show on Disk, Replace Source, Export.

Names for the file panel: **Content Browser** (the UE name, the easiest to
recognise), **Asset Browser**, **Project Files**, **File Manager**, **Assets**.
The proposal is **Content Browser**, because the layout and the behaviour
copy UE; **Assets** is the short, neutral alternative.

### The graph editor (imnodes)

- A list to choose which graph is shown (from the `GraphRegistry`).
- Nodes and pins from `PassDesc`, the color of a pin by the kind of the slot,
  the color of a header by the category.
- Parameters: ImGui widgets from `ParamDesc`.
- Adding a node from the `PassRegistry`, making and removing links, compiling
  after every edit, errors on the nodes, saving to JSON.
- Nothing more.

**[verify]** that `dear-imnodes` works with `dear-imgui-rs` 0.18.


## Still to do

### The panels (was stage 18)

Details, Hierarchy, the file panel and the
selection in the Viewport, in the UE-like layout (see "The panels" in
the panels section above). Order: the shared selection and the parent/child component,
then the Hierarchy, the Details made from the component registry,
selection by a click, and last the file panel with favorites and the
remembered folders. Check: a model is dragged from the file panel into the
world, picked in the Viewport, its material changed in the Details, the
world saved, and after a restart the same folders are open.

### The editor camera copies the main camera (was stage 16a)

When the editor is full (after stage 18) the camera of the Viewport takes
these settings from the main camera of the open world: the sky (kind, color,
skymap), the temperature and tint, the exposure and the depth of field. So the
Viewport shows what the game shows, and a change on the camera is seen at
once. Rules:

- The position, the rotation, the speed and the field of view stay the
  editor's own (the editor camera flies; the game camera does not follow it).
- A switch in the Viewport menu, "Use the settings of the main camera" (on by
  default); off, the editor camera has its own, saved with the layout.
- There may be several cameras in a world: the main one is the one that is
  marked so, or the first by `order`. A world with no camera gives the editor
  the defaults.

### What working with the renderer still needs

The renderer can do more than an editor lets one reach. This holds for the new
editor, `bins/zenith-workshop`, first of all. In this order **[proposed]**, and
beside the renderer stages (section 16 of the renderer plan has the common
order):

- **E1. Details.** The pane of the workshop is empty, so a light, a camera or a
  model cannot be set up in the editor. The design is in "The panels" above.
- **E2. A material editor.** The fields of a material (`uv`, `detail`, `layer`,
  `parallax`, `triplanar`, the texture slots) with a preview on a ball under
  the sky of the world, so nothing needs editing JSON by hand. A part that is
  off (`None`) is a switch, and the panel says when two parts exclude each
  other (a layer and detail, triplanar and parallax), which the renderer only
  logs today. Check: a brick wall gets its height map and its depth without
  opening a file.
- **E3. Live reload in the workshop.** `Project::watch` is there and the old
  editor uses it; the workshop does not. Check: a saved shader and a replaced
  texture show in the viewport without a restart.
- **E4. Volumes in the viewport**, once the renderer has them (stage 32): the box
  with its handles, and the parameters it changes in the Details.

## Scope and order

A full editor (picking, a generic Details made from the component registry
with serde, create and delete, a file explorer, Play) is a medium-to-large
piece of work. Order of risk:

1. Undo and redo first: it is foundational, every edit goes through it.
2. The shared selection and the parent/child component, then the Hierarchy.
3. The Details from `zenith_registry`, then picking by a click.
4. The file panel with favorites and remembered folders, create/delete, Play.
5. A theme loader (see editor-themes.md): a normal theme first, sharp, almost
   black with light elements, and a better-looking graph editor.
6. The editor camera copying the main camera, once the above is there.

2D and 3D physics (Rapier) comes one stage after the editor with Details, so
the colliders can be edited there.

## Left out for now

Undo, copy and paste of nodes in the graph editor, a view of the textures of a
graph and a Debug view menu (the renderer has both since its stage 20:
`DebugViews`, `DebugShow::Slot` for a click on a pin), renaming a graph, snapping nodes to a
grid and an auto-layout button, the Game panel, a silhouette outline.
