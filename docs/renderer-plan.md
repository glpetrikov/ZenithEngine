# Renderer plan: `crates/zenith-renderer`

Status: a plan, no code yet. Date: 2026-11-10.

The old `crates/zenith_renderer` is only a reference for wgpu calls (device
setup, surface format, HDR, shaders). Its structure is not carried over.

Marks in the text: **[decided]** was chosen by Gleb, **[proposed]** is a
proposal that can still be argued with, **[verify]** has to be confirmed
against the documentation before it is built.

## 1. Goals

- Native and Web (WebGPU only, no WebGL2).
- Several cameras, each of which may have its own graph.
- Rendering into a texture for the editor viewport (ImGui shows the texture).
- 2D and 3D in one graph.
- One shared cache of GPU resources.
- The render graph is data: JSON, edited in the editor with imnodes.
- Assets are referenced by UUID.
- The shaders are files of the project, the engine's own and the game's
  (section 19); later, render passes written in scripts (section 20).

Not in the first version: asynchronous loading, shadow cascades, cooked assets in
a build. (MSAA, culling and clustered lighting came with stage 13.)

## 2. Who writes what

Claude writes the renderer, stage by stage (section 16); Gleb works on
scripting. (At first Gleb was to write the core and Claude the passes; that
changed so the engine moves faster.) The pass API of section 9 and the
contract of section 10 still mark the line inside the crate: passes only use
what the contract gives.

## 3. Decisions

| Question | Decision | |
| --- | --- | --- |
| Where extract copies data | Resources in the main `World`, plain data only | decided |
| Several cameras | `Camera.graph: Option<GraphId>`, `None` is the main graph | decided |
| Pass scope | No `Frame` scope: everything runs per camera, shadows too | decided |
| Cache | One `GpuCache` for all graphs and cameras | decided |
| Graph | Data-driven from the start, JSON, a registry of pass types | decided |
| Assets | `AssetId(Uuid)`, one file per asset, no `.meta` files | decided |
| Where the asset registry lives | The `assets` module of this crate, with no wgpu in it | decided |
| Crate names | `-` instead of `_`; this package is `zenith-renderer` | decided |
| What a pass uses | Everything comes through slots: input nodes give the camera, lights, environment, meshes and sprites | decided |
| Links in the graph | Explicit slot to slot links (like imnodes pins) | proposed |
| Transforms | No node of their own: they are the instance buffer of meshes and sprites | proposed |
| Where input nodes get data | `&World`, read only; the other passes read their slots | proposed |
| Render schedule | The host's, not the world's: the runtime (the editor) keeps it and runs it on the world | decided |
| Settings | `RenderSettings`, a resource apart from the graph, plain data that can be saved | decided |
| Precision | Positions stay f64 until prepare; the GPU gets camera-relative f32; section 26 has the details | done, stage 13a |
| Windows | No winit in the crate; the host gives sizes and the surface target | proposed |
| Cache eviction | By time unused, not by reference count | proposed |
| WebGL2 | Not supported; drop the `webgl` feature of wgpu | proposed |
| Shaders | Files of the project (`Shaders://`), loaded from there; the engine writes its own into it | decided |
| Shader language | WESL, compiled to WGSL by the `wesl` crate | decided |
| Custom shaders | A material names its shader; the shader follows the contract of section 19 | decided |
| Scriptable render passes | Later, after the graph editor, through the contract of section 10 | decided |

## 4. The whole frame

```
host (runtime or editor)
 ├─ world.update_systems(dt)          the game schedule (may stand still in the editor)
 └─ render.run(world.world_mut())     the render schedule, kept by the host:
      1. Assets    apply file watcher events (editor)
      2. Extract   extract_cameras, extract_models, extract_sprites, extract_lights
      3. Prepare   prepare_assets, prepare_views, prepare_draw_lists
      4. Render    render: run the graph of every camera, submit, present
      5. Cleanup   evict from the cache, return transient textures to the pool
```

The render has a schedule of its own because the editor draws the world while
the game systems stand still (edit mode). It belongs to the host, not to the
world: `zenith_renderer::schedule()` makes it (label `Render`, the systems in
`RenderSet`s), `add_systems` adds them to a schedule the host already has. The
host decides when and how often it runs, and can put systems of its own in it.

### What `zenith_world` has to gain

- `World::keep_resource::<T>()`: the resource outlives `clear_world()`.
  `Input` and `Time` are kept this way; the renderer keeps `Renderer`,
  `RenderSettings`, `ClearColor`, and later `GpuCache`, `AssetRegistry` and
  `RenderTargets`.
- `clear_world()` empties the world in place (every entity, every resource
  that is not kept or built into bevy) instead of making a new `BevyWorld`.
  The systems of a schedule belong to the world they first ran on, and
  running them on another one panics. (Done in stage 1; before it, a level
  restored with `restore_snapshot` after the game schedule had run would
  have panicked the same way.)
- The editor has several worlds open, but one cache and one set of graphs.
  Only the world being shown holds the render resources:
  `zenith_renderer::detach(world)` returns them as a bundle,
  `attach(world, state)` puts them into another world. Two worlds in two
  viewports at once are not in the first version.

## 5. ECS resources

| Resource | Holds |
| --- | --- |
| `Renderer` | `device`, `queue`, adapter info, `surface: Option<SurfaceState>`, the output format, the settings it works by, `graphs: GraphRegistry`, `passes: PassRegistry`, the frame number |
| `RenderSettings` | how the GPU is opened (power, API, fallback adapter, memory, validation: at the next start) and how frames are shown (present mode, alpha mode, frame latency: at once). Saved later in `Settings://Render.toml` with the player's changes on top, like the input. The main graph goes there too |
| `GpuCache` | pipelines, shaders, layouts, samplers, GPU meshes, textures, materials, fallback resources |
| `AssetRegistry` | UUID to path, path to UUID, the list of problems (duplicates) |
| `RenderTargets` | offscreen textures by `RenderTargetId` (the editor viewport) |
| `ExtractedViews`, `ExtractedMeshes`, `ExtractedSprites`, `ExtractedLights` | the data of the frame, copied from components |
| `ExtraViews` | views the host added without an entity (the editor camera) |
| `ViewDrawLists` | per view: sorted batches and ranges of the instance buffer |
| `PreparedViews` | per view: the camera buffer, the lights buffer, the environment |
| `ProjectRes` | `Arc<Project>`, to read asset files |

`GpuCache` is apart from `Renderer` so that a pass can hold `&Renderer` and
`&mut GpuCache` at once.

### `Renderer`

- `Renderer::new(target, size, options).await` makes the instance, adapter,
  device, queue and surface. `target` is
  `impl Into<wgpu::SurfaceTarget<'static>>`, so winit is not a dependency.
- `Renderer::from_device(device, queue, output_format)` has no surface: for
  the editor (`Gfx` makes the device, ImGui shares it) and for tests.
- Setup is asynchronous only. On the web the host inserts the resource when it
  is ready; the render systems run under `resource_exists::<Renderer>`.
- Surface: the host calls `resize_surface(w, h)` on the window event. A zero
  size marks the surface as not configured. The handling of
  `get_current_texture()` (`Timeout`, `Occluded`, `Outdated`, `Lost`) is taken
  from the old `viewport.rs`.
- `CameraTarget::Window` means "the main output". In the runtime that is the
  surface; in the editor it is redirected into the texture of the Game panel
  (`renderer.redirect_window(Some(target_id))`).

## 6. Components

They live in `zenith-renderer/src/components.rs`, are serialized like the
others (`PascalCase`) and are registered with
`zenith_renderer::register_components(&mut ComponentRegistry)`.

```rust
pub struct Model  { pub mesh: AssetId, pub material: AssetId }
pub struct Sprite { pub texture: AssetId, pub size: Vec2, pub color: [f32; 4],
                    pub uv_rect: Option<[f32; 4]>, pub order: i32 }
pub struct Camera {
    pub projection: Projection,       // Perspective { fov_y, near, far } | Orthographic { height, near, far }
    pub target: CameraTarget,         // Window | Texture { id: AssetId, size: [u32; 2] }
    pub viewport: Option<[f32; 4]>,   // a part of the target, in 0..1; None is all of it
    pub order: i32,                   // the order of cameras on one target
    pub clear: ClearMode,             // Color(..) | None (draw over the camera before)
    pub graph: Option<GraphId>,       // None is the main graph
}
pub struct DirectionalLight { pub color: [f32; 3], pub illuminance: f32, pub shadows: bool }
pub struct PointLight       { pub color: [f32; 3], pub intensity: f32, pub range: f32 }
pub struct Environment      { pub sky: AssetId, pub intensity: f32 }   // on the camera's entity
```

A limit of the first version: a `Model` has one material for the whole mesh.
Several materials for sub-meshes come later (`materials: Vec<AssetId>`).

A 2D camera is a camera with `Orthographic`. There is no type of its own.

## 7. Extract and prepare

### Extract

Every system clears its `Vec` (the capacity stays) and copies from its query,
skipping entities that are not active (`IsActive`).

```rust
pub struct ExtractedView {
    pub source: ViewSource,          // Entity(..) | Host(u32)
    pub position: DVec3, pub rotation: Quat,
    pub projection: Projection,
    pub target: ViewTarget,          // Window | Target(RenderTargetId)
    pub viewport: Option<[f32; 4]>, pub order: i32, pub clear: ClearMode,
    pub graph: Option<GraphId>,
    pub environment: Option<(AssetId, f32)>,   // the sky and its intensity
}
pub struct ExtractedMesh   { pub entity: Entity, pub mesh: AssetId, pub material: AssetId,
                             pub position: DVec3, pub rotation: Quat, pub scale: Vec3 }
pub struct ExtractedSprite { /* texture, position, rotation, size, color, uv_rect, order */ }
```

The rule: `Extracted*` hold no wgpu types and no references into the world.
Later these resources can then be taken with `mem::take` and handed to a
render thread with nothing rewritten. The editor camera is not an entity: the
editor puts a view into `ExtraViews`, and `extract_cameras` appends it to
`ExtractedViews`.

### Prepare

- `prepare_assets`: for every `AssetId` that extract found it looks into
  `GpuCache`, loads what is missing (section 11) and marks the entry as used
  this frame.
- `prepare_views`: fills `PreparedViews`: the view and projection matrices and
  the uniform buffer of every view, its lights, its environment.
- `prepare_draw_lists`: sorts and batches per view. Opaque by (pipeline,
  material, mesh) into instances, transparent from far to near, sprites by
  (order, texture).

`Transform.position` is a `DVec3`. The GPU gets `(position - view.position)`
as f32, and the view matrix has no translation. So the instance data is per
view.

A trap: `queue.write_buffer` takes effect before any command of the frame
runs. One uniform buffer for all views gives every view the data of the last
one. Each view gets its own buffer or its own range, never a shared one.

## 8. The render graph

### Description and execution are apart

- `GraphDesc`: plain data (nodes, links, parameters, positions in the editor).
  It is what JSON holds and what the editor edits: lists of nodes and links,
  with node ids that are never reused. (No `petgraph`: a topological sort
  with ties broken by id, and a depth-first search that names the nodes of a
  cycle, are some forty lines; `toposort` of petgraph does not promise the
  order of ties.) What the engine does not know
  (a field, a node of a pass that is not registered) is kept and written
  back.
- `CompiledGraph`: the pass instances, the order, the table of resources, the
  pool of transient textures. It comes from
  `compile(&GraphDesc, &PassRegistry)`.

An edit in the editor changes the `GraphDesc` and compiles it. If that fails,
the last `CompiledGraph` goes on working and the errors are shown on the
nodes.

### Slots: textures and data

A slot carries one of two things.

- A texture (`Color`, `Depth`): a GPU resource that the graph creates,
  versions and pools.
- Data (`Camera`, `Lights`, `Environment`, `Meshes`, `Sprites`): a reference
  to what prepare made for the view. The graph only hands it on: no versions,
  no lifetimes, no pool.

Everything a pass uses comes through its slots. Data comes into a graph
through input nodes. They are in the `PassRegistry` like any pass (category
`Input`), have outputs only and record no commands: in `prepare` they read
the resources of the world and publish a reference on their output. Input
nodes are the only nodes of the engine that read the world; `&World` stays in
the contexts for them, and for a pass of a game that needs what no node gives.

| `type_name` | Output | Carries | Parameters |
| --- | --- | --- | --- |
| `zenith.input_camera` | `camera` | the uniform buffer of the view (view and projection matrices and their inverses, position, the size of the viewport, near and far), and the same as a CPU struct | none |
| `zenith.input_lights` | `lights` | the buffer of the lights of the view (relative to the camera), their number, the ambient light; the list on the CPU, to fit shadows | none |
| `zenith.input_environment` | `environment` | the sky texture with its sampler, the intensity | none |
| `zenith.input_meshes` | `meshes` | batches (material, mesh, a range of instances) and the instance buffer | `phase` (`opaque`, `transparent`) |
| `zenith.input_sprites` | `sprites` | batches by texture and the instance buffer | none |

`input_camera` is the camera the graph is running for. The executor still
knows the view (its target, its viewport), but a pass takes the matrices from
the slot.

**The frame context.** The camera, the lights and the environment are needed
by almost every pass, so they are not wired: their input nodes are *frame
providers* (`PassDesc::frame_provider`). Every pass reads their outputs by the
name of the slot (`ctx.data("camera")`) with no link, and the graph shows only
what flows between passes. A graph that has none of these nodes gets one with
the default parameters when it is compiled; a node of the graph (to set the
`ambient` light) takes its place. Providers always run first. A link from a
provider into a pass that has no such input (a graph written before) is
dropped without a warning.

**Parameters.** A float is written in its shortest form (`0.097`, not
`0.09700000286102295`). An `Int` that is a size of a map is a power of two
(`ParamDesc::power_of_two`): `ParamDesc::clamp` moves any other value to the
nearest one, and the editor steps through 512, 1024, 2048, 4096.

**Transforms** have no node of their own: they are the instance buffer of
`Meshes` and `Sprites` (per instance: the model matrix relative to the camera
and the normal matrix). A transform means nothing without the thing it
places, and a node of its own would give every geometry pass two inputs that
only work together. What becomes per instance later (the transform of the
frame before, an entity id, the joints of a skinned mesh) is added to the same
buffer or goes with the batch.

**A note on a texture.** A texture can carry a note from the pass that wrote
it: `ctx.set_note("shadow_map", ShadowInfo { .. })`, read with
`ctx.note::<ShadowInfo>("shadow_map")`. The shadow map carries the matrices
of its light this way, so one link is enough and the map and its matrices
cannot be mismatched.

**Optional inputs.** An optional input that is not linked gets a neutral
default (no lights, a black environment, a shadow map that shadows nothing),
so one shader serves every case.

One list can feed several passes (the opaque pass and the shadow pass), and a
filter added later (a layer mask) is a parameter of the input node, not a
change in every pass. A pass that is given an empty list returns `Skip`.

Inputs that come later, each with the first pass that needs it:

| Node | Gives | For |
| --- | --- | --- |
| `zenith.input_time` | seconds since the start, the delta, the frame number | animated materials, dithering, effects over time |
| `zenith.input_texture` | a texture asset as `Color` (needs an `Asset` type of parameter) | LUTs, masks, noise |
| `zenith.input_history` | the color and depth of the frame before, per view | TAA, reflections in screen space, motion blur |
| `zenith.input_particles` | batches of particles | effects |
| `zenith.input_ui` | the draw data of the game's UI | UI over the frame |
| `editor.input_selection` | the selected entities | the outline pass, picking |

### Compilation

1. Make the passes by `type_name` through the `PassRegistry`. An unknown type:
   the node is skipped with a warning and its links are dropped.
2. Check the links: the slots exist, the kinds are the same on both ends, the
   required inputs are connected. A pass without a required input is dropped,
   and so on down the chain.
3. Resource versions, for texture slots. An output either creates a texture
   or passes an input on (pass-through: the same resource, a new version).
   When passes A read a version and pass B writes it, an implicit edge A to B
   is added.
4. Topological sort, ties broken by node id so the order is deterministic. A
   cycle is an error that names its nodes (`#1 → #2 → #1`, and
   `Diagnostic::related` lists them for the editor to mark), not what only
   comes after it. Two passes drawing into the same version of a texture
   are an error too: neither comes after the other.
5. Drop the passes the `Output` node does not depend on.
6. Lifetimes: resources with the same description and lifetimes that do not
   overlap share one physical texture.

If nothing reaches `Output` after steps 1, 2 and 5, the graph is broken.

### The fallback graph

- `builtin_graph.json` is built into the crate (`include_str!`) and compiled
  at start under the fixed `GraphId::BUILTIN`.
- The main graph of a project is named in `Settings://Render.toml`
  (`main_graph = "<uuid>"`). Without the setting, the main graph is the
  built-in one.
- A graph file that is missing, cannot be parsed or does not compile: a
  warning in the log, and the built-in graph takes its place.
- `Camera.graph = Some(id)` and no such graph: the main graph is used.
- The editor keeps unknown nodes as ghosts with their JSON as it was, and
  writes them back on save, so a graph with a pass of a plugin that is not
  loaded loses nothing.

### The file (`.zenithgraph`, JSON)

```json
{
  "uuid": "8f0c…",
  "type": "render_graph",
  "version": 1,
  "name": "Main",
  "nodes": [
    { "id": 1, "pass": "zenith.input_camera", "editor": { "pos": [-240, 0] } },
    { "id": 2, "pass": "zenith.input_meshes", "params": { "phase": "opaque" }, "editor": { "pos": [-240, 160] } },
    { "id": 3, "pass": "zenith.opaque",  "params": { "clear_color": [0.1, 0.2, 0.5, 1.0] }, "editor": { "pos": [120, 80] } },
    { "id": 4, "pass": "zenith.tonemap", "params": { "operator": "aces", "exposure": 1.0 }, "editor": { "pos": [520, 80] } },
    { "id": 5, "pass": "zenith.output",  "editor": { "pos": [860, 80] } }
  ],
  "links": [
    { "from": [1, "camera"], "to": [3, "camera"] },
    { "from": [2, "meshes"], "to": [3, "meshes"] },
    { "from": [3, "color"], "to": [4, "hdr"] },
    { "from": [4, "color"], "to": [5, "color"] }
  ]
}
```

A node `id` is stable and never reused. The `type_name` of a pass is the key
in the file, so it must never be renamed.

### Transient resources

- A pool of transient textures, `HashMap<TextureKey, Vec<PooledTexture>>`,
  the key being (format, size, samples, usage). One pool for all the graphs
  (the renderer owns it, stage 5): a view takes what it needs and gives it
  back when it is done, so the next view takes the same textures.
- The size is a rule: `View { scale }` (a share of the size of the view),
  `Absolute(w, h)` or `FromParam("name")`.
- The format: `Fixed(..)`, `Hdr` (`Rgba16Float`), `Depth` (`Depth32Float`) or
  `ViewTarget`.
- A resource of the `ViewTarget` format is the target of the camera itself;
  there is no copy. `Output` must be given such a resource, anything else is
  a compile error.
- Cameras of one graph with different sizes get different textures from the
  same pool. A texture not taken for N frames is freed.
- The graph decides the `LoadOp`, not the pass: the first to write a resource
  gets `Clear`, the rest `Load`. For the target of a camera: `Clear` if it is
  the first camera on that target this frame and `clear = Color`, else `Load`.
- The `viewport` of a camera is set automatically (viewport and scissor) when
  a pass draws into the target of the camera.
- A pass that returns `Skip` does not leave what it creates as garbage: the
  graph clears it (color to transparent black, depth to 1; the target of the
  view only if this camera clears it).

### Execution

```
render (an exclusive system, &mut World):
  frame += 1; take the surface texture, if there is a surface
  encoder = device.create_command_encoder()
  sort the views by (target, order)
  for every view:
      graph = graphs.resolve(view.graph)       // its own → main → built-in
      hand out transient textures for the size of the view
      prepare of every pass, in order          // may return Skip
      exec of every pass that was not skipped  // in a debug group named after the node
  queue.submit; present
```

One encoder per frame. An error of `exec` is logged once, the pass is skipped
and the frame goes on.

### The built-in graph

```
textures:
  shadow ──► opaque ──► sky ──► transparent ──► sprites ──► tonemap ──► output
  (opaque creates color and depth; they are passed through from then on)

data:
  input_camera                ──► shadow, opaque, sky, transparent, sprites
  input_lights                ──► shadow, opaque, transparent
  input_environment           ──► opaque, sky, transparent
  input_meshes (opaque)       ──► shadow, opaque
  input_meshes (transparent)  ──► transparent
  input_sprites               ──► sprites
```

2D and 3D in one graph: sprites are drawn into the same HDR color with the
same depth. With a 2D camera the 3D passes have nothing to draw and return
`Skip`. A camera that needs no shadows or post-processing is given a graph of
its own without those nodes.

## 9. `RenderPass`

```rust
pub trait RenderPass: Send + Sync + 'static {
    /// What the type is. Kept in the PassRegistry: the editor needs no instance.
    fn describe() -> PassDesc where Self: Sized;

    /// Parameters from JSON: on creation and on every edit in the editor.
    fn set_params(&mut self, params: &ParamMap) -> ZResult<()>;

    /// Once after creation and after the graph is compiled again: layouts, shaders.
    fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()>;

    /// Every frame for every view, before exec: ask for pipelines, update own buffers.
    fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction; // Run | Skip

    /// Records commands and nothing else. No resource is created here.
    fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()>;
}
```

```rust
pub struct PassDesc {
    pub type_name: &'static str,       // "zenith.opaque"
    pub display_name: &'static str,
    pub category: PassCategory,        // Input | Geometry | Lighting | Post | Output | Debug: the color of the node header
    pub inputs: Vec<InputDesc>,        // name, kind (SlotKind: a texture or a data kind), access (Read | Write), optional
    pub outputs: Vec<OutputDesc>,      // name + Create(TextureDesc) | PassThrough("input name") | Data(kind)
    pub params: Vec<ParamDesc>,        // name, type, default, min/max, tooltip
    pub tooltip: &'static str,
}
```

- Parameters are of simple types only: `Bool`, `Int`, `Float`, `Vec2/3/4`,
  `Color`, `Enum(variants)`, `String`. The editor builds widgets from
  `ParamDesc`.
- `PassRegistry`: `type_name` to (`PassDesc`, factory). The engine registers
  its passes, the editor adds its own (`editor.grid`, `editor.gizmos`,
  `editor.outline`).
- An input node is the same trait: `prepare` publishes its data with
  `ctx.set_data("slot", ..)`, and `exec` does nothing.
- There is no `resize` in the trait. The graph owns the textures and a pass
  sees the sizes of the frame in `prepare`. The graph caches the bind groups
  of input textures by the id of the physical texture and drops them when
  that texture is made again.
- One pass instance serves several views in a frame. State per view must not
  sit in the fields of the pass; `ctx.view_state::<T>()` is for that. A pass
  can keep several, one of each type (`Steps` keeps its own beside that of the
  pass); they go when the view was not drawn for 120 frames.

## 10. The contract between the core and the passes

What a pass is given. The names are a proposal; the shapes are what matters.

| From | A pass uses |
| --- | --- |
| `InitContext` | `device`, `queue`, `&mut GpuCache` |
| `PrepareContext` | the same, `&World`, the format and size of every texture slot, `data::<T>("slot")`, `set_data("slot", ..)`, `set_note("slot", ..)`, `bind_group(layout, entries)`, `view_state::<T>()` |
| `ExecContext` | `encoder`, `&World`, `&GpuCache`, `texture("slot")`, `data::<T>("slot")`, `note::<T>("slot")`, `color_attachment("slot")`, `depth_attachment("slot")`, `begin_render_pass(..)` |
| `GpuCache` | `pipeline(&PipelineKey) -> PipelineId`, `get_pipeline(id)`, `shader(source) -> ShaderId`, `layout(..)`, `sampler(..)`, `mesh(id)`, `texture(id)`, `material(id)` |
| `ViewDrawLists` | per view: `opaque`, `transparent`, `sprites`, each a list of `Batch { pipeline_key_part, material, mesh, instances: Range<u32> }`, and the instance buffer. Only the input nodes read it; the other passes get a list from a `Meshes` or `Sprites` slot |
| `PreparedViews` | per view: the camera and lights buffers, the environment. Only the input nodes read it |

Bind groups. WebGPU allows four, so an input cannot be a bind group of its
own: a data kind gives buffers and texture views, and the pass puts them
together.

- Group 0: what the pass was given (the camera buffer, the lights buffer, the
  shadow map, the environment). The pass owns the layout and builds the group
  with `ctx.bind_group(layout, entries)`; the graph caches it by what is in
  it.
- Group 1: the material. Its layout is defined once in the cache and the
  shaders follow it, so it is agreed before the first pass is written.
- Groups 2 and 3: free for the pass.
- Transforms are not a bind group: the instance buffer is a vertex buffer
  stepped per instance.

### The first passes

| `type_name` | Inputs | Outputs | Parameters |
| --- | --- | --- | --- |
| `zenith.input_camera` | none | `camera` (data) | none |
| `zenith.input_lights` | none | `lights` (data) | none |
| `zenith.input_environment` | none | `environment` (data) | none |
| `zenith.input_meshes` | none | `meshes` (data) | `phase` |
| `zenith.input_sprites` | none | `sprites` (data) | none |
| `zenith.shadow` | `camera`, `lights`, `meshes` | `shadow_map` (creates, `Depth`, `FromParam("size")`, with a `ShadowInfo` note) | `size`, `distance`, `cascades`, `split`, `blend`, `caster_distance`, `filter`, `samples`, `softness`, `sun_angle`, `bias`, `normal_bias` |
| `zenith.opaque` | `camera`, `meshes`, `lights` (optional), `environment` (optional), `shadow_map` (optional, read) | `color` (creates, `Hdr`), `depth` (creates) | `clear_color` |
| `zenith.sky` | `camera`, `environment`, `color` (write), `depth` (read) | `color` (pass-through) | `intensity` |
| `zenith.scene_color` | `meshes` (the transparent ones), `color` (read) | `scene_color` (data: a copy of the color with blurred levels; made only while a glass is in sight) | none |
| `zenith.transparent` | `camera`, `meshes`, `lights` (optional), `environment` (optional), `color` (write), `depth` (read), `shadow_map` (optional), `scene_color` (optional) | `color` (pass-through) | none |
| `zenith.sprites` | `camera`, `sprites`, `color` (write), `depth` (write) | `color`, `depth` (pass-through) | `depth_test` |
| `zenith.tonemap` | `hdr` (read), `exposure` (optional data) | `color` (creates, `ViewTarget`) | `operator`, `exposure`, `vignette` |
| `zenith.bloom` | `hdr` (read, write) | `hdr` (pass-through) | `threshold`, `knee`, `intensity`, `levels`, `radius`, `flare_intensity`, `ghosts`, `streak_intensity`, `star_intensity`, `star_rays`, `star_length`, `star_rotation`, ... |
| `zenith.fxaa` | `hdr` (read) | `color` (creates, HDR) | `threshold`, `min_threshold`, `subpixel` |
| `zenith.smaa` | `hdr` (read) | `color` (creates, HDR) | `threshold`, `max_steps` |
| `zenith.cmaa2` | `hdr` (read) | `color` (creates, HDR) | `threshold`, `max_length`, `sharp` |
| `zenith.taa` | `hdr`, `velocity`, `depth`, `motion` (optional) (read) | `color` (creates, HDR) | `feedback`, `sharpness`, `samples`, `jitter_scale` |
| `zenith.upscale` | the same as `zenith.taa` | `color`, `full_depth` (create, the size of the view) | `frames`, `sharpness` |
| `zenith.motion` | `meshes`, `depth` (read) | `motion` (creates, `Rgba16Float`) | |
| `zenith.ao` | `depth`, `normal`, `hdr` (optional: darken this picture) (read) | `color` (HDR), `ao` (`R8Unorm`, for `zenith.opaque`) | `radius`, `falloff`, `intensity`, `power`, `slices`, `steps` |
| `zenith.fog` | `hdr`, `depth` (read) | `color` (HDR) | `color`, `density`, `height_falloff`, `base_height`, `start_distance`, `max_opacity`, `sky_fog`, `sky_distance`, `sky_color`, `sky_intensity`, `sky_blur` |
| `zenith.color_grade` | `hdr` (read) | `color` (HDR) | `exposure`, `temperature`, `tint`, `contrast`, `saturation`, `gain`, `lift`, `gamma`, `lut`, `lut_size`, `lut_strength` |
| `zenith.light_shadows` | `camera`, `lights`, `meshes` | `light_shadows` (creates, `Depth`, `FromParam("size")`, with a `LightShadowInfo` note) | `size`, `spot_size`, `point_size`, `filter`, `samples`, `softness`, `light_size`, `near`, `bias`, `normal_bias` |
| `zenith.contact_shadows` | `camera`, `lights`, `depth` (read) | `contact_shadows` (`R8Unorm`, with a `ContactShadowInfo` note) | `length`, `thickness`, `bias`, `samples`, `intensity`, `distance` |
| `zenith.environment_light` | `environment` | `environment_light` (data) | `diffuse`, `specular`, `max_brightness`, `flat_ambient` |
| `zenith.motion_blur` | `hdr`, `velocity`, `depth` (read) | `color` (HDR) | `shutter`, `max_blur`, `samples` |
| `zenith.bokeh` | `hdr`, `depth` (read) | `color` (HDR) | `focus_distance`, `focal_length`, `f_stop`, `sensor_width`, `max_radius`, `samples`, `blades`, `rotation`, `highlights` |
| `zenith.depth_of_field` | `hdr` (read, write), `depth` (read) | `hdr` (pass-through) | the settings are the `DepthOfField` of the camera; for a view without one: `enabled`, `focus_distance`, `f_stop`, `focal_length`, `sensor_width`, `max_radius`, `quality`, `blades`; and `focus_speed` |
| `zenith.auto_exposure` | `hdr` (read) | `exposure` (data) | `compensation`, `min_ev`, `max_ev`, `speed_up`, `speed_down`, `low`, `high` |
| `zenith.output` | `color` (read) | none | none |

## 11. `GpuCache`

One resource for everything.

| What | Key | Evicted |
| --- | --- | --- |
| Shaders | `ShaderId` | no (dropped on hot reload) |
| Pipelines | `PipelineKey` | no |
| Bind group layouts, samplers | their description | no |
| Meshes | `AssetId` | yes |
| Textures | `AssetId` | yes |
| Materials (bind group) | `AssetId` | yes |

`PipelineKey`: shader, vertex layout, color formats, depth format, samples,
blend, cull, depth write and compare, topology. A pass asks for a pipeline in
`prepare`, so one material works in graphs with different formats.

### The state of an asset in the cache

`Loading` (not drawn), `Ready`, `Failed` (drawn with the fallback). A
material is `Ready` even when a texture of it failed: that texture's slot gets
the checker (a normal map, the flat normal).

Loading in the first version is synchronous, in `prepare_assets`, with a time
budget per frame. What did not fit stays `Loading` until the next frame. The
CPU parsing (the `assets` module) is apart from the upload to the GPU, so the
parsing can move to background threads later and the cache stays as it is.

### A lost asset

The `AssetId` is not in the registry, or the file cannot be read or parsed:

- a mesh becomes the built-in cube, a texture a magenta checker, a material
  the standard one;
- one warning in the log per `AssetId`, with the path hint from the scene;
- the `Failed` state is remembered; it is tried again only when the file
  changes or on a manual reload;
- nothing panics.

### Eviction

- An entry has `last_used_frame` and its size in bytes. `prepare_assets` marks
  what the frame needs. A material marks its textures too.
- A system in `Cleanup` removes the entries not used for longer than a
  threshold (30 seconds by default, longer in the editor) while the cache is
  over a soft memory budget.
- By hand: `cache.evict_unused()` (on a change of world) and `cache.pin(id)`
  (preloading).
- A reference count does not fit: an `AssetId` is a `Copy` value in
  components, and there is nothing to count its holders with.

### Invalidation

A file changed (the watcher in the editor, or "replace the source"):
`cache.invalidate(id)`. Through reverse dependencies the materials that use
that texture are dropped too. The next `prepare_assets` loads them again.

## 12. Assets (the `assets` module)

The boundary: the module imports neither wgpu nor anything of the rest of the
crate. It gives out `AssetId`, `AssetRegistry`, the reading of containers and
CPU structures (`MeshData`, `ImageData`, `MaterialData`, `GraphDesc`). Physics
and sound take it as it is later; moving it into a crate of its own is moving
the folder.

### `AssetId`

`AssetId(Uuid)`, `Copy`, a string in serde. Only the editor and the import
make new UUIDs; the runtime on the web does not.

The path in a scene as a hint: on saving a world the editor adds an optional
`AssetHints` section (`uuid` to path) for every UUID in the components that
the registry knows. Loading does not look assets up by it; it is only there
for the message about a lost asset.

### The binary container (models and textures)

One file per asset: `.zenithmodel` for models, and `.zenithtexture` is
proposed for textures. Numbers are little-endian.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 4 | magic: `ZMDL` or `ZTEX` |
| 4 | 4 | format version (u32) |
| 8 | 16 | UUID |
| 24 | 4 | length of the JSON (u32) |
| 28 | N | JSON with the import settings (UTF-8) |
| 28 + N | to the end | the raw bytes of the source |

- The header (28 bytes) is read through `Project::open_read`, without parsing
  the file.
- The UUID sits at a fixed offset: giving a copy a new UUID is writing 16
  bytes.
- The JSON of a model: the format of the source (`obj` or `glb`), scale,
  UV flip, the material of each mesh. The JSON of a texture: the format of
  the source, the use (`color` in sRGB, `normal`, `hdr`, `data`), mips,
  filter, wrap. Tangents are always worked out on import, the same way for
  every format (glTF tangents are not used).
- The source is always one file. On importing an `.obj`, its `.mtl` and
  textures become material and texture assets of their own; on importing a
  glTF, its materials and pictures do (pictures in the `.glb`, in `data:`
  URIs or in files beside the `.gltf`). A `.gltf` is kept as a `.glb`: every
  buffer goes into the binary chunk. The nodes of its scene place its meshes
  (their transforms are applied, mirroring ones turn the triangles back).
- A file that starts with `version https://git-lfs` is an LFS pointer: an
  error that says to run `git lfs pull`.

### Text assets (JSON)

Materials, prefabs, scenes, render graphs: plain JSON with the `uuid` inside.
Common fields: `uuid`, `type`, `version`. The extensions `.zenithmaterial` and
`.zenithgraph` are proposed.

```json
{
  "uuid": "3b1e…", "type": "material", "version": 1,
  "shader": "standard",
  "base_color": [1, 1, 1, 1],
  "base_color_texture": "c41a…",
  "normal_texture": null,
  "roughness": 0.5, "metallic": 0.0,
  "blend": "opaque", "double_sided": false
}
```

### The registry

- `AssetRegistry::scan(&Project)` walks the project, takes the files with
  known extensions and reads only the header of a container, or the `uuid`
  and `type` fields of a JSON file.
- Scanning an archive at start is slow in a build, on the web most of all.
  Later `zenith_build` writes a ready index into the build and the runtime
  reads it with `AssetRegistry::from_index`. Until then the runtime scans.
- In the editor the registry follows the events of `Project::watch`.

### Cases

**Duplicate UUIDs.**
- Copying in the editor goes through `assets::copy_asset`: the copy gets a new
  UUID at once.
- A copy made outside (the file manager, git): the scan finds two files with
  one UUID. The path the registry already knew wins; on a cold scan, the
  lexicographically smaller one. The other file is not registered, a warning
  with both paths goes to the log, and the editor lists it among the problems
  with an action "give it a new UUID". The editor does not rewrite files it
  did not copy.

**Moving a file in the editor.** `Project::move_to` and
`registry.rename(from, to)`. The UUID in the file does not change, so no
reference breaks. The path hints in scenes are stale until the next save,
which harms nothing. A move made outside: a "removed" event and a "created"
event with the same UUID are seen as a move.

**Replacing the source.** The "replace the source" button of a model or a
texture writes a new container with the same UUID and the same import
settings, then `cache.invalidate(id)`. References and materials are not
touched.

**A lost asset.** See section 11.

### Git LFS

A project does not get a `.gitattributes` of its own: the engine writes none.
The `.gitattributes` at the root of the repository puts `.zenithmodel` and
`.zenithtexture` (and the source formats) into LFS; a game in a repository
of its own sets up LFS the way it wants. JSON assets do not go to LFS: they
are text for the sake of diffs and merges.

## 13. The editor

The editor (the viewport, the panels, the graph editor) has its own file now: [Editor.md](Editor.md). The renderer only gives it `ExtraViews`, `RenderTargets`, `GraphId::EDITOR` and the editor passes.

## 14. Web (WebGPU)

- Asynchronous setup only; no `pollster` in the crate.
- Bevy resources need `Send + Sync`. **[verify]** that the types of wgpu 30
  have them on wasm without atomics (the
  `fragile-send-sync-non-atomic-wasm` feature). The way out otherwise:
  non-send resources.
- Only what core WebGPU has: `Features::all_webgpu_mask() &
  adapter.features()`, default limits. It follows that there are at most 4
  bind groups, no push constants and no multi-draw indirect, shadows go
  through a comparison sampler, HDR is `Rgba16Float`.
- The surface format: a browser stores non-sRGB and gives an sRGB view
  through `view_formats`. The logic is in the old `pick_surface_format`.
- Shaders are WESL compiled to WGSL (section 19); the GPU only gets WGSL.
- No threads: everything is on one thread, and the time budget of asset
  loading matters here most. Time comes from `web-time`.
- Drop the `webgl` feature of wgpu.

## 15. The layout of the crate

```
crates/zenith-renderer/src/
  lib.rs            the public API, RenderSet, add_systems, attach/detach
  renderer.rs       Renderer: setup, the start and the end of a frame
  surface.rs        surface configuration, format choice, acquire/present
  targets.rs        RenderTargets, RenderTargetId
  components.rs     Camera, Model, Sprite, lights, Environment
  extract.rs        Extracted* and the extract_* systems
  prepare/          assets.rs, views.rs, draw_lists.rs
  render.rs         the render system
  graph/            desc.rs, compile.rs, exec.rs, pool.rs, pass.rs,
                    registry.rs, builtin_graph.json
  passes/           inputs.rs, shadow.rs, opaque.rs, sky.rs, transparent.rs,
                    sprites.rs, tonemap.rs, output.rs
  cache/            mod.rs, pipelines.rs, meshes.rs, textures.rs,
                    materials.rs, fallback.rs, evict.rs
  assets/           id.rs, container.rs, json.rs, registry.rs, load.rs, ops.rs,
                    import/ (mesh.rs, obj.rs, gltf.rs, image.rs)   // no wgpu
  shaders/          *.wesl: the engine's copies, written into a project
                    (section 19)
```

Dependencies: add `glam`, `bytemuck`, `uuid`, `serde_json`, `zenith_error`,
`zenith_log`, `zenith_filesystem` (without `fs`), `image`, `tobj`, `gltf`,
`half` (HDR textures as 16-bit floats), `web-time` (the clock of the cache;
`std` on native). Remove `winit`.

The name: the package is `zenith-renderer` (`zenith_renderer` in code); the
old one is `zenith_renderer_old` until it is removed. The other crates move
from `_` to `-` in a refactor of their own.

## 16. Stages

Every stage ends with something that can be checked.

1. **The frame.** *Done.* Dependencies, `Renderer` (native and web),
   `RenderSettings`, the render schedule kept by the host, `keep_resource` in
   `zenith_world`, `ClearColor` for a window no camera draws on. Check: the
   example `clear` clears a window through a world and its render schedule;
   headless tests; the crate is checked for wasm32 in CI. The runtime runs on
   the new crate (it shows the clear color until stage 6); its old camera
   code is gone.
2. **Assets.** *Done.* `AssetId`, the container, JSON (materials), the
   registry (duplicates, moves, refresh from the watcher), the CPU import
   (`.obj`, `.gltf` and `.glb` with tangents, pictures, HDR as floats),
   `load` by id, the operations (import a model with its materials and
   textures, import a texture, copy, move, new id, replace the source, export
   the source, import a model file put into `Assets/` by hand in place with
   the file going to the trash), `zenith-cli` on `clap` (`import`, `export`,
   `assets`, `new-id`; the project is the one the current folder is in unless
   `-p` gives it), and in the editor File → Import, Export and Import Loose
   Models, with the question on open that `Settings://Editor.toml`
   (`[assets] loose_models = "ask" | "always" | "never"`) turns off or makes
   automatic. Check: tests with
   no GPU, and the cube and
   the sky of the sample are `.zenithmodel` / `.zenithtexture` assets that a
   test reads. Not yet: the `AssetHints` of world files (with the editor), the
   watcher wired to the registry (the editor), the asset index in a build.
3. **`GpuCache`.** *Done.* Meshes (one vertex and one index buffer a
   model, the meshes as ranges), textures (sRGB colors, linear normal maps
   and data, HDR as `Rgba16Float`, mipmaps made on the GPU), materials (the
   layout of group 1 fixed in `cache/materials.rs`), shaders, layouts,
   samplers and pipelines by their key (a shader made again drops its
   pipelines), the stand-ins, loading within a time budget, invalidation
   through the materials that use a texture, eviction by time over a memory
   budget, `pin`, `evict_unused`. The cache is a resource kept like the
   renderer; the render schedule starts its frame and evicts at the end.
   Check: headless tests (the cube and the sky of the sample, a lost and a
   broken asset, invalidation, eviction, the budget, pipelines against the
   documented layouts, mipmaps read back). Not yet: `prepare_assets`, which
   asks for what extract found (stage 5).
4. **The graph core.** *Done.* `PassDesc` with its slots and parameters
   (names are `Cow<'static, str>`, for the script passes of section 20), the
   `RenderPass` trait, `PassRegistry` (types known at compile time and ones
   registered at run time), `GraphDesc` and its JSON with editing (add and
   remove a node, link and unlink), compilation in six steps, the pool,
   execution with the three contexts (data, notes, bind groups cached by
   what is in them, state per view, attachments whose load the graph
   decides, the viewport of the camera), `GraphRegistry` (the last version
   that compiled keeps running; own graph → main → built-in). `init` runs
   before the first frame of a compiled graph. Check: compile tests with no
   GPU (order with implicit edges, left-out nodes, dropped links, cycles, two
   writers, the output, aliasing, parameters), and run tests on a GPU with
   passes made for the test (the clear of the target by the first camera
   only, data and textures from pass to pass, a skipped pass). The contract
   of section 10 exists in code from here on. Not yet: the built-in graph
   compiles only once its passes exist (stage 6).
5. **ECS.** *Done.* The components (`Model`, `Sprite`, `Camera`,
   `DirectionalLight`, `PointLight`, `Environment`) with
   `register_components`; the `Extracted*` resources and `extract_*` systems
   (inactive entities and cameras into a texture are left out, the views of
   the host come from `ExtraViews`, the views are ordered); `RenderTargets`;
   `prepare_assets` (requests what the frame draws, loads within the budget),
   `prepare_views` (matrices relative to the camera, one uniform buffer per
   view), `prepare_draw_lists` (opaque by material and mesh, transparent far
   to near, all instances of the frame in one buffer); the `render` system,
   which runs the graph of every view and clears a target by its first camera.
   `Renderer` holds the graphs, the passes and the texture pool. Not yet:
   the lights buffer and the environment (stage 8), the sprite draw lists
   (stage 9), cameras into render textures (stage 7), and no graph runs until
   the first passes exist (stage 6): a view is only cleared.
6. **The first passes.** *Done.* `zenith.input_camera`, `zenith.input_meshes`
   (parameter `phase`), `zenith.opaque` (HDR color and depth, one fixed light
   in `standard.wgsl` until stage 8), `zenith.tonemap` (aces, reinhard, none;
   exposure) and `zenith.output`, with the built-in graph of the five
   compiled at the start of `Renderer`. The passes ask for their shaders by
   name (`Zenith/standard`, `Zenith/tonemap`) through `ShaderSources`
   (`GpuCache::named_shader`), which gives the engine's copies until stage
   10. A mesh or a material that is still loading is not drawn.
   `PrepareContext::texture` lets a pass make a bind group of a texture of
   the graph in `prepare`. The runtime registers the components and gives the
   world its project (`install_project`). Check: tests draw the sample cube
   into a texture on a real adapter (the background, the cube in the middle,
   a cube behind the camera not seen). A world needs a `Camera` entity to
   be drawn: the runtime draws nothing of a world without one.
7. **Cameras and targets.** *Done.* `order`, `viewport`, `clear`, `graph` and
   `RenderTargets` were made with stages 5 and 6; this stage added the camera
   that draws into a texture: `CameraTarget::Texture { id, size }`,
   `ViewTarget::Texture`, `RenderTargets::ensure_texture` / `texture_target`
   and the `prepare_targets` system (the texture is made on first use and
   remade when the size changes). Check: two cameras with viewports on one
   target, a third into a texture, on a real adapter.
8. **The rest of the 3D passes.** *Done.* `zenith.input_lights` (up to 4
   directional and 16 point lights, relative to the camera, an `ambient`
   parameter), `zenith.input_environment`, `zenith.sky`, `zenith.shadow` (one
   directional light, a box of `distance` around the camera, PCF, the matrices
   go as a `ShadowInfo` note on the map), `zenith.transparent` (blended, far to
   near, no depth write). `standard.wgsl` had Lambert plus Blinn-Phong from
   the roughness, normal maps (the frame from derivatives, so meshes need no
   tangents), the environment as an equirectangular picture (a high mip level
   for the ambient light, a level by roughness for the reflection; a texture
   imported without mipmaps gives a sharp ambient light). Group 0 is shared by
   `opaque` and `transparent` (`passes/scene.rs`), unlinked optional inputs
   get stand-ins. The built-in graph has all of it. Checks on a real adapter:
   a light lights a face, a light from behind does not, a point light, a
   cube's shadow on a wall, the sky where nothing else is. Not checked in a
   picture: the blended pass (the sample project has no blending material).
9. **2D.** *Done.* `zenith.input_sprites` and `zenith.sprites` are in the
   built-in graph, after `transparent`. A sprite is a quad (`sprite.wgsl`) that
   faces +Z of its entity, tinted by `color`, cut out of the texture by
   `uv_rect`. They are sorted by `order`, then far to near, then by texture
   (`prepare_sprite_lists`, a buffer of its own). They blend, do not write
   depth, and are hidden by what is nearer when `depth_test` is on. A 2D
   camera is a camera with `Orthographic`. Checks on a real adapter: where a
   sprite stands and where it does not, moving it, the order, `uv_rect`.
10. **Shaders in the project** *(done, see below)* (section 19): `Shaders://`, the engine's
    shaders written into new projects and into old ones on open, the version
    line and "the engine has a newer one", loading from the project, WESL
    compiled with `wesl` (imports through the project, conditions in the
    pipeline key), checking with `naga`, the stand-ins of a missing or broken
    shader, custom shaders named by materials. The engine's shaders written
    before this stage move to `.wesl` here. Check: a project whose
    `Zenith/standard.wesl` was changed draws with the change; a broken one
    draws with the engine's copy and a warning.
    *Done:* `Shaders://` (`Assets/Shaders`), the engine's shaders are `.wesl`
    with a `// zenith-shader: name version` line and a shared
    `Zenith/common`; `shaders::project` writes the missing ones
    (`install_engine_shaders`, an older copy is only reported,
    `restore_engine_shaders` writes all), and reads the project
    (`load_project_shaders`, `.wesl` wins over `.wgsl`); `shaders::compile`
    runs `wesl` over the project's files in memory and checks the WGSL with
    `naga`; `GpuCache::named_shader_with` takes WESL conditions (they are part
    of the key), keeps the last version that compiled, else stands in with the
    engine's copy, else `Zenith/magenta`. The `load_shaders` system reads the
    project once and when `ReloadShaders` is set. `wesl` builds for wasm32.
    Left out: (`mipmap` is WESL too now, `Zenith/mipmap`, compiled once inside the cache; it is not written into a project because a project would not change it); the runtime does not write shaders into a project
    (the editor does, stage 11); no compiled-WGSL builds yet.
11. **The editor: viewport.** *Done.* The editor camera, `GraphId::EDITOR` with `editor.grid`, `editor.gizmos` and `editor.outline`, hot reload. The editor itself is described in [Editor.md](Editor.md).
12. **The graph editor** with imnodes. *Done.* See [Editor.md](Editor.md).
12a. **Reversed-Z (inverted depth), before everything that follows.** *Done* (`crates/zenith-renderer/src/depth.rs`; `Projection::reversed_matrix`; the shaders `sky` and `standard` are version 2; `Projection::matrix` stays the usual one for gizmos; the flicker check is covered by the depth math in unit tests, not by a picture). Depth is stored the other way round: near is 1 and far is 0, with an infinite far plane. A float depth buffer has most of its precision near zero, and the usual projection spends it near the camera, where it is not needed; reversed-Z puts the precision where the far surfaces are, so z-fighting goes away in almost every scene, also with a far plane at thousands of meters and with the large worlds the camera-relative positions already allow. How: the projection is `perspective_infinite_reverse_rh` (the far plane is dropped; an orthographic camera uses a reversed range), the depth is cleared to 0 instead of 1 (`depth_attachment` and `clear_created`), every depth test compares `Greater` or `GreaterEqual` instead of `Less`, the shaders that read depth (the sky, the lines, the grid, soft effects later) treat 0 as the far plane, the shadow maps and the depth of the editor passes follow the same rule, and `Depth32Float` stays (it is what makes this work; a 24-bit integer depth gains nothing). A single `DEPTH_CLEAR` and a single `DEPTH_COMPARE` constant in the crate, so nothing else knows the convention. It goes first because every later stage (PBR, clustered lights, the depth pre-pass, DoF, SSAO, decals, culling) reads depth, and the cost of changing the convention only grows. Check: two big planes a few millimeters apart at 2 km from the camera do not flicker; the existing tests for the sky, the sprites and the editor passes pass unchanged; a far plane of 100 000 shows no loss near the camera.
13. **Clustered forward and the buffers.** *Done.* Compute passes and buffer slots in the graph, frame buffers with history, the depth pre-pass with the thin G-buffer (`depth`, `normal`, `velocity`, `entity_id`), `light_cull`, lights in storage buffers, `SpotLight`, MSAA and **culling** (see "Culling"): frustum culling first (on the CPU, in `prepare`, per view and per shadow cascade, with the bounds of `GpuMesh`), distance culling, then the depth pyramid and occlusion culling from the depth pre-pass. Check: 500 point lights in a scene give the same picture as the loop over all of them, and the frame is faster; a scene of 10 000 models with most of them behind the camera draws only the ones in view (the number drawn is shown in the stats), and the picture is the same as with no culling. What was built: `SlotKind::Buffer` slots (`BufferDesc`, sized by bytes or by a parameter) and `PassCategory::Compute` with `begin_compute_pass` and compute pipelines in the cache; textures with `history` (a pair per view, swapped every frame), `msaa` and `lazy` (not made if nobody reads it); lights in storage buffers (`GpuLight`, the `max_lights` parameter of `zenith.input_lights`) with `SpotLight`; `zenith.depth_prepass` (depth, and lazily `normal`, `velocity`, `entity_id`; `zenith.opaque` then draws with `GreaterEqual` and no depth write); `zenith.light_cull` (a 16 x 9 x 24 grid, 128 lights a cell, the `light_grid` buffer slot; a pass without the grid loops over all lights, which is the reference the test compares to); `zenith.resolve` (MSAA and the depth for the passes after it); the settings `msaa` (1 or 4) and `render_scale` (50 to 200 percent); culling: frustum, distance (`cull_distance`, `cull_min_size`) on the CPU, and occlusion on the GPU (`zenith.occlusion_cull`: the depth of the last frame as a pyramid, built by `zenith.resolve`, one thread per instance, the instances that stay are packed and drawn with `draw_indexed_indirect`; `occlusion_culling` turns it off); the `RenderStats` resource (models, models in view, and the count the GPU drew, which comes a few frames late). Measured on 1280 x 720 with 500 point lights: 4 ms a frame with the grid against 11 ms with the loop over all lights (the ignored test `the_grid_makes_the_frame_faster`). Three tails were closed after the first version: (1) `zenith.resolve` also resolves `normal`, `velocity` and `entity_id` when they are linked (the pre-pass output to the input of the same name, the `resolved_` output to the reader): each pixel takes its **first sample**, nothing is averaged, as a mean of two ids is the id of nothing; for that `entity_id` is `Rg16Uint` (the number in two 16-bit halves, which read as one little-endian `u32` is the number), because a 32-bit format does not multisample; without MSAA it is a copy; (2) shadow casters are culled against the **box of the light** (`zenith.shadow` tests the sphere of every caster against the frustum of its light matrix, not the camera, so a model behind the camera still casts its shadow, and one outside the box is not drawn; `ViewStats::shadow_casters` counts them); the same rule is for each cascade and each shadow light when those come; (3) transparent models go through a second `zenith.occlusion_cull` node with `ordered: true` and the pyramid of the first one (input `pyramid`): they are tested against the opaque depth, keep their far-to-near order (a hidden one stays in its place as nothing, instead of being packed), and are never written to the depth (`ViewStats::transparent_drawn` counts the ones that stay).
13a. **No shaking in large worlds** (section 26). *Done on the side of the renderer; the physics has to write `PreviousTransform` and `TickAlpha`.* Shadow box snapped to texels, the `f64` hierarchy, `prev_model` and the camera delta in `f64`, transform interpolation between physics ticks, things attached to the camera in view space. Check: see section 26.
14. **Post-processing**, in steps. Each step is its own nodes of the graph, off when left out, and leaves the engine working; they are not one big piece. The order is the order of the picture: first what the colors mean, then what is added to them, then what cleans the edges, and last the effects that need history.
    - **14.1 Exposure and tone mapping.** Automatic exposure (a histogram of the scene luminance, eye adaptation over time, the compensation in EV), more tone mappers (Khronos PBR Neutral, AgX), the vignette. Check: a dark room and a bright street in one scene both look right, and the eyes adapt in a second or two.
    - **14.2 Bloom and lens effects.** Bloom (a downsample and upsample chain from true HDR, a threshold and an intensity), glare and starburst, anamorphic streaks, ghost and halo lens flare (section 23). Check: the sun and a lamp glow, a flare follows a bright light across the screen.
    - **14.3 Anti-aliasing.** FXAA first (cheap, also for the web), then SMAA and CMAA2, then TAA (the jitter, the `velocity` and the history of stage 13, a clamp and a sharpen). Check: the edges of a rotating cube and thin wires do not crawl, and TAA shows no ghosts behind a moving object.
    - **14.4 Ambient occlusion and fog.** SSAO as GTAO (depth and normal; it gives an AO buffer that stage 16 later turns into specular occlusion), exponential height fog with a color or the sky. Check: a corner is darker than a flat wall, and the fog thickens with the distance.
    - **14.5 Color grading.** A 3D lookup table, contrast, saturation, gain, white balance (the temperature and tint of section 25). Check: a graded picture and the same with the node off.
    - **14.6 Motion blur and physical bokeh.** Motion blur from the `velocity` buffer; the bright points out of focus become discs in the shape of the aperture (stage 15 does the blur itself). Check: a fast pan smears along the motion, and lights out of focus are discs.
    - **14.7 Outline and picking buffer.** The outline of the selection by `entity_id` (a silhouette, not a box), and picking in the Viewport by the same buffer (the editor uses it). Check: the silhouette of the selection in the editor graph.
15. **Depth of field** (section 25). *Done* (`src/passes/depth_of_field.rs`,
    `tests/depth_of_field.rs`; the "focus plane" of the editor is not). A setting of the
    camera (focus distance, aperture, and the like), blurring what is in front
    of the focus and what is behind it, as a node of the graph. Check: a row of
    spheres with the focus on the middle one: the near ones and the far ones
    blur, the middle one is sharp, and the focus distance changes in the
    Details of the camera.
16. **PBR: the surface model.** Cook-Torrance (GGX, Smith visibility, Schlick Fresnel) with energy-conserving diffuse, so plastic is plastic (a dielectric: a dull base color and a small white highlight) and metal is metal (the highlight takes the color of the metal, no diffuse); roughness and metallic as numbers and as textures (the packed metallic-roughness texture of glTF), occlusion and emissive maps, a normal scale; image based lighting by the split-sum method (a GGX-prefiltered environment with roughness in the mips, irradiance as spherical harmonics, a BRDF lookup), specular occlusion (from the occlusion map and from the SSAO buffer of stage 14.4) and horizon fade. See section 24. Check: a row of spheres, roughness from 0 to 1 across and metallic 0 and 1 in two rows, under the sky and a sun, that looks like the reference pictures of the same test in other engines.
17. **PBR: detail from textures.** *Done* (`src/cache/materials.rs`, `src/shaders/surface.wesl`, `src/shaders/brdf.wesl`, `src/passes/scene_color.rs`, `tests/materials.rs`; the panel is stage E2). Texture slots and import settings per kind (sRGB for color, linear for data, channel packing into one texture), UV scale and offset per material, tiling detail maps, parallax occlusion mapping from a height map, triplanar mapping, vertex colors, and the extra layers: clear coat, anisotropy, sheen, transmission (with the frame buffers of stage 13). Check: a brick wall with a height map that has depth when looked at from the side, and a floor that does not look tiled from afar.
18. **Shadows and ambient light.** Cascaded maps, spot and point shadows in an atlas, soft edges, contact shadows, a better bias; prefiltered environment, spherical harmonics, BRDF lookup. Check: a shadow of a cube from each kind of light, no shimmering when the camera moves.
19. **Atmosphere, volumetric fog and decals.** *Done* (`src/passes/atmosphere.rs`, `aerial_perspective.rs`, `volumetric_fog.rs`, `decals.rs`, the shaders of the same names and `air.wesl`; the tests `atmosphere.rs`, `volumetric_fog.rs`, `decals.rs`). Atmospheric scattering (lookup tables), height fog, froxel volumetric fog with temporal reprojection, the decal pass. Check: a light shaft through a window, the cost shown in the frame time stays under a set budget.
    - **The fog** is `zenith.volumetric_fog`: cells of 12 pixels and 64 slices, each with one look a frame and the mean of the frames before, lit by the sun, the lamps (each with its shadow and its own `Volumetric` strength) and the bounced light. Past its `distance` it goes on by the formula of the height fog. 0.93 to 1.0 ms at 1280 x 720 on a hot RTX 3050 Ti laptop.
    - **The air** is `zenith.atmosphere`: the tables of section 22, made again only when the settings, the sun or the height of the camera change. The sun is the directional light with the shadow; the air takes its part of the light of it (`dim_sun`), so a low one is red everywhere. `zenith.sky` draws the tables and the disc, `zenith.environment_light` lights the world with them, `zenith.aerial_perspective` puts the air before what is far away. The reflection probes take their pictures again when the sun has moved. It is in no built-in graph: the pictures of the `Environment` go on as they were.
    - **The decals** are not drawn over the finished picture, as section 22 had it first, but into three layers that `zenith.opaque` mixes into its surfaces before they are lit (the way of the DBuffer of HDRP and Unreal): the test compares a floor with a decal to a floor of the material of the decal. The component is `Decal`; the node is in the built-in, the editor and the probe graph and costs nothing with no decal in sight.
    - **What is not there:** clouds, stars and a moon; shadows of mountains in the far air (the glow of the sun is seen before a mountain that hides it); a mask that says which things take a decal; decals on what is see-through; picking a decal in the Viewport and the frame of its box.
20. **Line rendering and debug views.** *Done* (`src/debug_draw.rs`, `src/debug_view.rs`, `src/passes/lines.rs`, `debug_view.rs`, `debug_mesh.rs`, the shaders `lines`, `debug_view` and `debug_mesh`; the tests `lines.rs`, `debug_view.rs`; the ten views of the room in `docs/pictures/house/20-room-debug.png`). Check: the depth of the sample scene as colors that change with distance, and the lights-per-cluster heat map.
    - **The lines** are the resource `DebugDraw`, for games and tools: `line`, `polyline`, `wire_box`, `hexahedron`, `sphere`, `circle`, `arrow`, `frustum`, `grid`, each with a `Stroke` (a color, a width in pixels, seen through things or not, for a frame or for some seconds). The places are `f64`, so they hold far from the origin. `zenith.lines` draws them in one draw call for those with the depth test and one for those on top; it is in the built-in, the editor and the House graph and is skipped while there are none. `editor.grid`, `editor.gizmos` and `editor.outline` draw with the same `LineRenderer`.
    - **The debug views** are the resource `DebugViews`: a view (a camera or a view of the host) and what it shows: `Depth`, `Normal`, `Roughness`, `Velocity`, `EntityId`, `Overdraw`, `Lights`, `Cascades`, `MipLevel`, `Wireframe`, or `Slot`, any texture output of any node. The graph stays as it is: the view runs a copy with `zenith.debug_view` in it (`debug_view::graph_with`), so it costs nothing while it is off. A new palette or range changes the node, not the graph.
    - **Why a tap.** The readers of a texture run before the pass that draws over it, so a node at the end of the graph cannot read the depth of the prepass or the color before the fog. `zenith.debug_tap` copies the texture where it is made.
    - **The wireframe** is made in the shader from the vertex and index buffers (they are storage buffers, too), as WebGPU has no line mode for polygons.
    - **What is not there:** the Debug view menu of the Viewport and the click on a pin of the graph editor are the side of the editor (the engine has what they call: `DebugShow::ALL`, `DebugShow::Slot`). The lines are drawn before the tone mapping, so the exposure and its curve change their colors; there is no text in the world. The overdraw counts every surface of the models in view, also those the depth test would throw away; sprites, lines and full-screen passes are not in it, nor in the mip levels and the wireframe. The finished picture itself (the target of a view) cannot be shown as a slot, as a window cannot be read.
21. **Software and Hardware graphs.** The `profile` and `platforms` of a graph, `requires` of a pass, the graph set of a project, `builtin_hardware`, ray traced shadows and reflections, the path tracer (Hardware, and the compute one as Software). Check: the same scene in both profiles, and a machine without ray tracing falls back with a log line.
22. **Scriptable render passes** (section 20), after the scripting, made by Gleb, can call
    into the engine. Check: a fullscreen effect written as a script and a
    WESL file in the project, put into the graph in the graph editor.
23. **Later.** (The sample scene is stage 33.) The asset index in a build, the parameters of custom shaders read by reflection
    (section 19), removing the old `zenith_renderer`.
24. **The big ones, in pieces** (each piece useful alone): virtual geometry
    (Nanite-like), global illumination (Lumen-like), ReSTIR for the path
    tracer, Gaussian splatting. (The bokeh discs of the depth of field and motion blur moved to stage 14.)
    See their sections at the end of section 23.

### Skeletal animation (stage 28)

**The library.** `ozz-animation-rs` is a Rust rewrite of the runtime of
ozz-animation: sampling, blending, local to model space, two-bone and aim IK,
root motion, user tracks, and the same result on every platform. MPL-2.0, which
`deny.toml` allows. Its rules for us:

- **It needs unstable SIMD** (`portable_simd`), and the engine is built with a
  pinned stable Rust. A stable compiler takes it when `RUSTC_BOOTSTRAP` names
  the crates that use it (`ozz_animation_rs,glam,glam_ext`, in `[env]` of
  `.cargo/config.toml`), so the engine itself stays on stable features. The
  price: the feature may change with any Rust, so the toolchain and the version
  of ozz go up together.
- **Which version.** 0.11.0 does not compile with Rust 1.100: `Mask::to_int`
  was renamed to `to_simd`. The unreleased 0.12.0 has the new name, so it is
  taken from git at a pinned revision (`crates/zenith-animation/Cargo.toml`),
  not from a branch, until it is on crates.io. It needs none of its features.
- **Its `glam` is another version than ours.** Matrices and vectors cross the
  border in `src/ozz.rs` of `zenith-animation` only; no type of ozz is in the
  public API of the engine, so the library can be replaced.
- **It has no offline part** and plans none: it only reads `.ozz` files, which
  the C++ tools (`gltf2ozz`, MIT) write. A C++ tool in the way of every import is
  not wanted, so our importer writes the archive itself: the skeleton in depth
  first order, and the clips with their keys sorted, made smaller and quantized
  as the C++ builder does. The versions have to fit (0.12 reads the files of
  ozz 0.17). A clip has no extra entry points in the archive (iframes), so a
  jump far back in a long one reads it from the start.

**Who does what.** `zenith-animation` turns clips and time into the matrices of
the joints. The renderer gets, for each skinned instance, the matrices of this
frame (the component `Pose`), already times the inverse bind matrices, and
knows nothing about clips; where the vertices were the frame before it keeps
itself. The skinning job of ozz runs on the processor and is not used.

**How it is drawn** (`src/cache/skins.rs`, `skin.wesl`). Each entity with a pose
has a vertex buffer of its own, laid out like that of the model, which a compute
pass writes at the start of the frame. The passes bind it in place of the other
and stay as they were, so the shadow, the depth and the picture cannot disagree.
The same pass puts the places of the last frame into a second buffer, which only
the depth pre-pass reads, for the velocity. The price is 64 bytes of memory a
vertex for each entity, and one draw for each: a crowd of thousands would want
another way. A pose that stays costs nothing. Culling goes by the boxes of the
bones, each with what the morph targets can add. The probes of the bounced light
do not see what moves this way.

**Levels of detail** (`src/prepare/lods.rs`). Meshes named `Tree_LOD0`,
`Tree_LOD1` are the levels of one thing, as the tools for models write them. A
view takes the level by the share of its height the model covers
(`lod_sizes` in the import settings: 0.35, 0.15, 0.06, 0.02), the same for its
shadows. For 0.3 s (`RenderSettings::lod_fade`) both levels are drawn, each in the
pixels the other one leaves out, in the depth, the picture and the shadows alike, so
there are no holes; the anti-aliasing makes a soft change of the pattern. A cut of the
camera and a world whose time stands still change at once. The engine does not make
levels itself. The poses of what is far away are cheaper too: see "Far away" in
[Animation.md](Animation.md).

**Materials.** A model has as many as it has parts. `Model { mesh, material }`
stays as it was, since scenes and tools write it: `material` is
`builtin::OWN_MATERIALS` when the parts keep what the import gave them, and any
other id covers all of them, as it did when there was one. `Materials { parts }`
beside it changes single slots; a slot is the number of the mesh in the import
settings, so it stays when the material behind it is renamed. A batch is a run of
parts with one material: a model with one is one draw, as before.

**What is not in the stage:** an editor for the graph of the states, cloth and other
physics.

### What is still missing next to HDRP

With stages 17, 19 (both done), 20 and 21 done the list of effects is close to HDRP, and
the picture still is not: the light does not bounce (it does since 27), metals
reflect only the sky (not since 26), and floors blur at a shallow angle (not since
25.1). Stages 25 to 33 are for
that. They have new numbers so that the old ones stay valid; the number is not
the order.

**The order of what is left [decided up to 34.1; the rest proposed]:**
17 (done), 25.1 (anisotropic filtering, done), 33 (the sample scene, done), 27 and 26
(done, before 19, as the room needed them most), 19 (done), 20 (done), 28 (done), 25.2 (done, before 19), 29, 31 and 36
(done, what a film needs), then 32, 35 (the effects) and 34.1 (the shadows of glass) **[decided]**,
30, and only then 21 (it is expensive, and only machines with ray tracing show it), 34.2
(the traced caustics, which need 21) and 24. Stage 22 goes with the scripting. The stages of
the editor, E1 to E4 in [Editor.md](Editor.md), go beside them; E1 (Details)
and E2 (the material editor) come first: without them what stage 17 made can
only be turned on by editing JSON.

25. **Sharp and small textures.** Two parts, apart in the order.
    *25.1, anisotropic filtering: done* (`src/cache/`, `tests/materials.rs`): the
    setting `anisotropic_filtering`, 1 (off) to 16, 16 by default, at once: the
    textures get other samplers and the materials are bound to them anew,
    nothing is loaded again. Only textures that are linear in everything have it
    (WebGPU refuses it to the others): not the ones with sharp pixels or without
    mipmaps. The height map of a parallax is read without it, since the search
    reads it at every step. Checked: stripes 25 meters away on a floor 1 meter
    under the camera have a contrast of 0 of 255 without it, 224 with 4x and 255
    with 16x. The time of the GPU at 1920 x 1080 with a floor over most of the
    picture, 1x against 16x: 2.64 and 2.71 ms of the opaque pass for a
    checkered floor (one texture), 3.10 and 3.42 ms for bricks with bumps (two
    textures); 2x to 8x cost no more than the noise of the measurement.
    *25.2, block compression: done* (`src/cache/compress.rs`,
    `src/shaders/compress.wesl`, `tests/compression.rs`): BC7 for color and packed
    data, BC5 for normal maps (the shaders rebuild z, for every normal map, so a
    material looks the same with and without it), BC6H for HDR. The questions of
    the plan, answered: the encoder is a compute shader of our own, so there is no
    dependency and no license; the compressed copy is kept nowhere but on the
    GPU. It is made when a texture is loaded, after its mipmaps. The setting
    `texture_compression` (on by default, at once: the textures are loaded again)
    and the field `compress` of a texture turn it off. What stays as it is: a
    texture with sharp pixels (`Nearest`), a side that is not a multiple of 4,
    fewer than 64 x 64 pixels, a strip of colors for the grading, and
    everything on a GPU without `TEXTURE_COMPRESSION_BC`.
    Of BC7 the modes 6 (one line, with alpha) and 1 (two lines, 32 of the 64 cuts)
    are written, of BC6H the four with one line. Measured on the 65 pictures of the
    house at 2K, on an RTX 3050 Ti: 37 to 72 dB (typically 48) against the
    picture, about 15 ms of the GPU for BC7 and 2 for BC5. The assets of the house take
    361 MiB where they took 1415, and no difference is to be seen in its pictures.
    A game that is shipped still decodes the PNG or JPEG on the processor, which
    is most of the time of loading: blocks made when a game is built belong to the asset
    index of stage 23.
26. **Reflections.** *Done* (`src/reflection.rs`, `src/passes/reflections.rs`,
    `tests/reflections.rs`). Two parts, each useful alone and both in the node
    `zenith.reflections`, which runs before `zenith.opaque`, so the surface model
    mixes its result in place of the reflection of the sky.
    *Reflection probes*: the component `ReflectionProbe` (`Size`, `Offset`,
    `Blend`, `Intensity`, `Refresh`). Its picture is six views drawn by a graph of
    its own (`probe_graph.json`), one a frame, blurred for each roughness by the
    steps of `zenith.environment_light`, and corrected by the box. It is taken when
    the world is loaded, when the probe is moved and when `Refresh` gets another
    number: twice, as the second one has the bounced light at rest, and what
    shines in it mirrors the first one. The nearest 16 are used, a smaller box
    before a larger one.
    *Screen-space reflections*: a ray for every fourth pixel, spread by the
    roughness, a mean over the frames, a blur that is wider for rough surfaces. The
    color is that of the last frame. What the screen does not have comes from the
    probe, and what no probe covers from the sky.
    *Not as planned*: the march goes through the depth in even steps (48 at most)
    and not through a hierarchy; it finds things thinner than a step only by luck.
    *Left*: what blends (glass) still mirrors the sky and the mean light of the
    room, as the node knows only the opaque surface of a pixel.
    Checked: a metal ball in a closed room mirrors the red and the green wall at
    their full light and nothing of the sky; a mirror floor shows a stripe on the
    wall at its right place with the probe out of the middle of the room; two
    boxes on a floor stand on their pictures. It takes 0.8 to 1.1 ms at 1280 x 720
    on an RTX 3050 Ti Laptop.
27. **Bounced light without ray tracing.** *Done* (`src/passes/light_probes.rs`,
    `src/passes/bounced_light.rs`, `tests/bounced_light.rs`). Steps 1 and 2 of
    "Lumen-like global illumination" in section 23, taken out of stage 24:
    `zenith.light_probes` keeps grids of probes around the camera, filled a few per
    frame by rays through a coarse copy of the scene (voxels), and
    `zenith.bounced_light` asks them for each pixel and adds what near rays on the
    screen find. Nothing is baked. A change of the scene makes the probes hurry for
    a while.
    Checked: a red wall colors the white floor beside it; the corner of a room lit
    through its window is within 30 percent of a path tracer (0.0576), and the same
    room without the window is black; in a closed room that glows the light adds up
    to what the sum of all bounces says, within 12 percent. Both nodes take 1.7 to
    2.3 ms at 1280 x 720 on an RTX 3050 Ti Laptop.
28. **Skeletal animation with `ozz-animation-rs`.** *Done, but for the character
    of the sample scene.* The clips are played by
    the Rust port of ozz-animation, the skinning is ours, on the GPU. In four
    pieces, each useful alone (the details are in "Skeletal animation" above):
    - **28.1 Import.** Skins, joints and clips from glTF, written by our own
      importer as a skeleton and an animation in the archive format of ozz; the
      vertices get four joints and four weights.
    - **28.2 Playing.** `zenith-animation` on ozz: sampling, blending (also of a
      part of the body, and additive), two-bone and aim IK, root motion, events
      on a track. The components are the animator with its clips and the
      skeleton.
    - **28.3 Skinning.** A compute pass writes the vertices of each skinned
      instance once a frame, so the depth pre-pass, the shadows and the opaque
      pass read the same ones; the joints of the last frame give the velocity.
      Morph targets go through the same pass (ozz has none).
    - **28.4 Levels of detail** by the size on the screen. One goes over into the
      other pixel by pixel; the poses of far bodies are made less often and without
      their small joints.
    - **28.5 A body that lives in a world**: the legs apart from the arms, blend
      spaces in step, turns, starts and stops, feet on uneven ground, states in a data
      file, clips of other skeletons, lines that show all of it. How to use it is in
      [Animation.md](Animation.md).

    What it costs, on an RTX 3050 Ti Laptop at 1280 x 720, the median of 150 frames
    (`measure_one_and_a_hundred_bodies` in `zenith-animation/tests/drawn.rs`). The
    skeleton has 30 joints, the skin 20 000 vertices (1000 in the crowd of 1000). "All of
    it" is two layers, one of them masked, the feet on the ground and a hand at a goal:

    | Bodies | Animation, CPU | Skinning, GPU | All of the GPU |
    |---|---|---|---|
    | none | 0.07 ms | 0 | 0.9 ms |
    | 1, a clip | 0.1 ms | 0.04 ms | 0.9 ms |
    | 1, all of it | 0.1 to 0.2 ms | 0.04 ms | 0.9 ms |
    | 100, a clip | 0.3 ms | 2.1 to 2.3 ms | 6.4 to 7.1 ms |
    | 100, all of it | 0.45 to 0.5 ms | 2.1 to 2.4 ms | 6.7 to 7.5 ms |
    | 100, less far away | 0.45 to 0.5 ms | 1.7 to 1.9 ms | 6.4 to 7.1 ms |
    | 1000, all of it | 2.4 ms | 1.07 ms | 2.7 ms |
    | 1000, less far away | 1.1 to 1.3 ms | 0.23 ms | 1.8 ms |

    A hundred bodies up to 49 m away are mostly too near to save much. What is dear with
    many of them is not the pose: each one is drawn by itself in the depth, the shadows and
    the picture, so a frame of the 1000 takes the CPU 10 to 19 ms. That is the next thing
    to do for a crowd.

    Checked (`tests/skinning.rs`, `zenith-animation/tests/drawn.rs`), on an arm
    of two bones with a rigid part on its tip, written by hand: bones that all
    turn give the picture of the entity turned; the shadow bends with the arm;
    the velocity is that of the vertices, 0 as soon as they stop, and under TAA
    moving bones leave the picture a moving entity does; two entities with one
    model hold two poses; a clip with root motion takes the entity along. A
    skeleton and a clip made by the C++ tools (67 tracks, 8.6 s), written again
    by our writer, are at most 0.53 mm from the original. Not checked: a real
    character, and `gltf2ozz` on the same glTF as our importer.
29. **Area lights and physical units.** *Done* (`src/units.rs`,
    `src/shaders/area_light.wesl`, `src/passes/local_exposure.rs`, `tests/area_lights.rs`,
    `tests/exposure.rs`). Lux for the sun, lumens or candelas for the lamps, nits for what
    glows, EV100 for the exposure; `AreaLight` is a rectangle, a disc or a tube, by linearly
    transformed cosines. The light falls off with the square of the distance (it was
    `1 / (d² + 1)`). Saved worlds and materials are converted when they are read.
    *Added*: `zenith.local_exposure`, a bilateral grid, so that a sunny window and a corner
    by a lamp are both seen in one picture. The built-in graph and that of the editor
    measure the exposure now, only in a world that has light.
    *Found on the way*: the probes of the bounced light kept what they remembered through a
    change of the light by a thousand times, and the room stayed too bright for seconds.
    After a change they forget what is more than three times off, and the light of
    near things follows the frame faster.
    Checked: what a wall gets from a rectangle, a disc and a tube is within 2 percent of the
    sum over their surface, also with half of the light behind the wall; a long panel has a
    long highlight and a disc a round one; an area light casts shadows; a sun of 100 000 lux
    at EV100 15 is neither black nor white; a wall of 8000 nits beside one of 20 nits are
    both seen, and one exposure for both loses one. In the house the sun (300 lux, just
    before it sets), a lamp of 3000 lm and the yard behind the window are in one picture.
    The time of a frame of the house did not change by more than a millisecond.
    *Limits*: the shadow of an area light is that of a round lamp in its middle; the fog,
    the bounced light and cloth count it as a lamp in its middle too. Half floats are coarse
    under 0.1 nits, so a scene lit by the moon alone shows bands.
30. **Skin, hair and leaves.** Subsurface scattering as a screen-space blur of
    the diffuse light (section 22), light through thin leaves, a hair model
    with two highlights, alpha to coverage for masked materials. Paid for only
    by the materials that use them. Check: an ear and a leaf with a light
    behind them.
31. **Upscaler.** *Done* (`src/passes/upscale.rs`, `src/passes/motion.rs`,
    `src/shaders/temporal.wesl`, `tests/upscale.rs`). `zenith.upscale` takes the place of
    `zenith.taa`: the scene is drawn with the pixels `render_scale` says, from another
    place inside them each frame, and the frames are put together at the size of the
    view. What reads its `color` and `full_depth` has the full size (`SizeRule::Full`).
    The textures are read as sharp as the full size asks for.
    A wire thinner than a pixel is in some of the frames only: the history is not cut off
    where this frame agrees with it, so the wire stays.
    `zenith.motion` draws how the see-through things moved, how much they cover and how
    much they change by themselves, into the input `motion` of both `zenith.upscale` and
    `zenith.taa`; the particles of stage 35 will draw into the same picture.
    *Found on the way*: since stage 29 the picture is in units of the light, and TAA mixed
    it as if 1 were white, so the edges of lamps were stairs; both passes measure the
    middle of the picture now. `zenith.last_frame` kept nothing at a `render_scale` other
    than 100, so the bounced light lost its near part.
    Checked: at 67 percent less than half is left of what plain scaling is worse than the
    full size, and bars thinner than a pixel keep 87 percent of their contrast; a still
    picture does not tremble; fog that reads the depth after it is the same; smoke that
    flies past is off by 0.24 of 255 (TAA) and 0.29 (the upscaler) with its motion, by 1.2
    and 1.4 without.
    The house at 1920 x 1080 on the RTX 3050 Ti, 100 and 67 percent: the room 18.9 and
    11.4 ms, the table 21.5 and 13.4, the yard 16.3 and 10.5; the pass itself 1.2 ms. (A hot
    laptop takes up to half as long again, for both.)
    *Limits*: sprites write no motion yet; what is reflected moves with the mirror; the
    thinnest wires are a bit dotted at 67 percent; a scale over 100 percent through the
    upscaler was not checked. The graph of the editor keeps `zenith.taa`.
32. **Volumes and loading.** *Volumes*: a zone in the world (a box or
    everywhere, a priority, a blend distance) that changes parameters of graph
    nodes by name, blended by the place of the camera, so a cave has its own
    fog and exposure without touching the graph. *Loading*: reading and
    decoding of assets on other threads (moved from stage 23), as the loading
    in the frame, even within its budget, makes a big scene stutter. Check:
    walking into a cave changes the fog and the exposure smoothly, and the
    frame time stays even while a big model loads.

33. **The sample scene** (taken out of stage 23, early in the order). *Done,
    but for the character, which comes with stage 28.* A room
    and a yard: a floor, walls, a sun, a few lamps, metal, wood, cloth and
    glass, a character that can walk around (like the Hazel one), as the project
    the editor opens first. Every later stage is looked at in it, so what is
    missing is seen at once. The assets are CC0. See "The sample scene" in
    section 24. Check: a picture of it from the same three places is kept
    after every stage.
34. **Caustics.** *Not started.* The light that glass gathers. The design, the
    costs and the limits are in "Caustics" in section 22. In two pieces, each
    useful alone:
    - **34.1 Shadows of glass, with a bright spot** (the imitation). *A first piece is
      done with 42: a dark shadow with a hole in the middle.* Glass casts
      a tinted shadow, brighter in the middle where the material asks for it.
      Software profile, no ray tracing. **[proposed]** After stage 29, as the size
      and the units of the lamps say how soft and how bright the spot is; besides
      that it only needs more than 16 textures (below).
    - **34.2 Traced caustics.** Photons from the lamps through the glass. Needs the
      Hardware profile of stage 21, so it comes after it.

    Check, for both: the glass ball on the table of the house has a shadow with a
    bright spot in it; the spot moves when the lamp or the ball moves, and is gone
    when the lamp is off. For 34.2 also: the brightness across the shadow against
    the numbers in section 22.

35. **Effects.** *Not started.* Particles that live on the GPU: snow, hail, dust, smoke,
    sparks, explosions, debris. An effect is a data file (`.zenitheffect`, JSON with a
    `uuid`, like the other assets) with hot reload; one that nobody uses costs nothing.
    In six pieces, each useful alone:
    - **35.1 The particles.** Buffers on the GPU, compute passes that make, move and end
      them, one indirect draw for each effect; bounds, so that what is out of sight is
      not drawn. The node `zenith.input_particles` of the graph. What an effect says:
      how many and where they begin, how long they live, speed, turning, size and color
      over their life, pictures of a sheet, sprites, stretched sprites or meshes. The
      numbers are random from a seed, so the same effect can be played again. Check: a
      hundred thousand of them within a budget written down for the RTX 3050 Ti; the same
      seed gives the same picture.
    - **35.2 Wind.** One for the world: a direction, a strength, gusts and zones that
      differ. All particles feel it, each effect as much as its file says; leaves and
      cloth can ask for it later. Check: a change of the wind turns the snow, the smoke
      and the dust the same way in the same frame.
    - **35.3 Soft edges.** Where a particle goes into the geometry it fades by the
      distance to the `depth` texture. Check: no line where smoke meets a floor.
    - **35.4 Light and shadow on smoke.** The sun and the lamps of the light grid, the
      shadow maps, the light that comes through from behind, the ambient light; smoke
      casts a soft shadow too. The fog (`zenith.volumetric_fog`) lies over it right.
      Check: smoke behind a wall is dark, smoke in front of a lamp glows at its edge, and
      its shadow is on the floor.
    - **35.5 Collisions** with the depth buffer: bounce, slide, stay or end, and what an
      effect begins there (a splash, a spark). Only what the camera sees is there to hit:
      the limits are written down, and hail that is out of sight falls through. Check:
      hail bounces off a table and does not fall through the floor in view.
    - **35.6 The set**: snow, hail, dust, smoke, sparks, an explosion with debris, as
      files to begin with. The debris are meshes with shadows; those that a game has to
      touch belong to the physics. Check: a picture of each, and a change of its file
      seen without a restart.

    The time of an effect is asked for, not counted by itself: it can be put at any
    second (from the seed, by going there in fixed steps). Stage 36 needs it, and so does
    the timeline that comes later in the editor, on which an effect is a track.
36. **Frames into files.** *Done* (`crates/zenith-film`, `src/passes/film.rs`,
    `src/clock.rs`, `zenith-cli film`; how to use it is in [Film.md](Film.md)). A film out
    of the engine, the same each time. In five pieces:
    - **36.1 A clock of its own.** A fixed step (24 frames a second, or any other) that
      does not know how long a frame took to draw. Everything that moves goes by it:
      `Time`, the animation, the effects, the wind, the exposure, the jitter of TAA.
      Check: a frame that is made slow on purpose changes nothing in the pictures.
    - **36.2 The files.** PNG for what is seen, EXR (half floats, linear, before the tone
      mapping if asked for) for what is graded later; any size, in tiles where it is more
      than a texture of the GPU can be, with the effects of the screen the same across the
      seams. Numbers in the names, and a run can go on from a frame. Check: the EXR has
      values over 1 where a lamp is; a picture made of tiles is that of one piece.
    - **36.3 Many samples a frame.** The picture is the mean of several with the camera a
      bit aside in each (the edges) and the time at several moments while the shutter is
      open (the motion blur), in linear light. TAA and `zenith.motion_blur` can be off
      then. Check: a wheel that turns has a smooth blur; 64 samples are close to 1024.
    - **36.4 Warming up.** Before the first frame and after each cut a number of frames is
      drawn that is not written, until TAA, the exposure, the probes of the bounced light
      and the loading have settled; the time stands, or runs up to the cut, so that smoke
      is there already. Check: the first frame after a cut is that of a camera that was
      always there.
    - **36.5 From the command line**, without a window: the world, the camera, from which
      frame to which, size, step, samples, format, folder. It ends with an error code when
      something is missing. Check: two runs give the same files byte by byte on one
      machine; on another GPU they may differ in the last bits.

    What is recorded is a list of shots (a camera, from when to when, a cut between them),
    in a data file. The timeline of the editor will write the same list and turn the same
    clock, so neither the recorder nor the effects have to change for it.

    *How it is built.*
    - The exposure and the focus went by the clock on the wall; now by `FrameClock`, which a
      film moves in fixed steps. The assets a frame needs are loaded before it.
    - The node `zenith.film` is put in front of the tone mapping of the graph of a camera,
      and TAA, the upscaler and the motion blur are taken out where a frame has more than
      one sample. It moves the camera inside the pixel and adds the pictures up as 32-bit
      floats.
    - A tile is not cut out of the picture: it has the whole view with fewer pixels, and
      looks at another pixel in each square of them. So the bloom, the vignette and the
      exposure are the same in all tiles and there is no seam to hide.
    - Before a cut the next camera is drawn already, unseen, so its exposure and its
      history are there. At the start the time stands while it settles.
    - The bounced light on a still wall wandered: the probes send few rays a picture, as a
      game has no time for more. In a film they get six times as many and a longer memory,
      and a camera is warmed up for 480 pictures.

    Checked (`tests/film.rs`, and the house): with frames made slow on purpose every bit is
    the same; two runs of the program give the same PNG and EXR byte by byte; tiles 2 and 4
    a side are 0.5 and 0.7 of 255 off one piece, with no stripes; 64 samples are 0.03 off
    1024, 8 are 0.16 and one is 0.86; the first frame after a cut is under 0.1 off a camera
    that was there longer (0.4 without the warm-up). The house at 1280 x 720 with 16 samples
    takes about 0.3 s a frame on the RTX 3050 Ti (PNG only), and 19 s to begin. In its still
    room (640 x 360, 16 samples) frames 20 apart are 0.6 of 255 off each other, 2 to 2.7
    before the probes got more rays.
    *Limits*: the command line does not run the scripts of a game; the picture in tiles has
    to fit the memory of the GPU as a whole (16 bytes a pixel); no sound, no video file.
    Small highlights still flicker a little with 16 samples. In the live view the bounced
    light wanders as before.

42. **Lens flares, and what was seen beside them.** *Done.* The ghosts of `zenith.bloom`
    were there, but switched off (`flare_intensity` 0), and they are blurred copies of what
    is bright, not polygons. The new node `zenith.lens_flare` draws the flare of the sun out
    of a list in the graph, the parameter `elements`: polygons, circles, soft spots, rings,
    streaks and pictures of your own, each with its place on the line from the sun through
    the middle, size, color, brightness and softness. For it the parameters of a node can be
    lists (`ParamDesc::list`). The first flare was a fixed one with hard edges, red rings and
    rainbows, and looked like stickers; the one a node has by default is soft and faint, in
    layers, with a dense sun, a haze and a thin streak.
    - *The dirt on the lens.* A gray picture that `lens_dirt.rs` draws, or one of your own;
      the color is that of the sun, and it shows only around it. It is made as the dirt masks
      of other engines are: out of focus, as the lens is far nearer than the scene. Four
      layers: a film, dense dust, soft specks, large faint discs, each spread evenly.
    - *What dims it.* The vertex shader looks at 64 places of the depth around the sun, so it
      goes out softly behind a wall and at the edge of the picture. Clouds, fog and glass are
      not in the depth: `zenith.sun_probe` measures the disc of the sun in a picture, once in
      the bare sky (the disc is 25 000 times as bright as white paper in the house, a cloud 1
      to 10 times) and once after the glass and the fog. The flare gets as much darker as the
      disc did between the two, for each color: behind red glass it is red.
    - Checked: `tests/lens_flare.rs` (the line, the wall, the edge, every type, a picture, the
      dirt, clouds, fog, colored glass, real panes under a real sky) and by eye in the house
      (the yard, a thick fog, through the window; `pictures/house/42-flare.png`,
      `42-flare-wall.png`).
    - Limits: only the sun has a flare and lights the dirt, not the lamps; the editor shows the
      list by its name only, so it is written in the file of the graph; the sun just outside
      of the picture makes none; what it costs was not measured.
    - *Perhaps later:* scratches on the lens, thin slanting ones in bunches, as a layer of the
      dirt. They were tried and taken out: the dirt looked uneven with them.
    - **42.1 The vulnerabilities.** *Done.* GitHub listed 21, all in the lock file of the
      script tools of `Sandbox/Test`: 19 of `tar`, 2 of `minimatch`. Newer versions of
      `jco` and `weval` do without `tar` and take a repaired `minimatch`, so only
      `package-lock.json` changed. Forcing a new `tar` on the old `weval` was no way: it
      could not unpack its archive on Linux and macOS any more. Checked: `npm audit` finds
      nothing, the scripts build, and the component imports and exports the same.
    - **42.2 The square behind the street lamp.** *Done, before 42.* With the bloom, the
      depth of field and the upscaler taken out one by one it stayed; without
      `zenith.volumetric_fog` it was gone. The light of a lamp in the fog grows without an
      end toward the lamp, a cell of the fog is 12 pixels wide, and between the cells the
      picture was drawn with straight lines: a few cells shone as a square. Now the peak is
      no narrower than a cell, and the volume is read with a cubic curve (four looks for
      one). Checked: on a ring around a lamp the glow differs by less than 4 percent (25
      before, `the_glow_around_a_lamp_is_round`).
    - **The glass ball on the table.** *Done, before 42.* It is the sample of thick glass:
      what is behind it is bent, and it is the check of 34. It was no test of reflections,
      and showed two gaps. It mirrored the sky, as `zenith.reflections` works on the depth,
      where glass is not: now `zenith.transparent` reads the pictures of the reflection
      probes (`mirror_probes.wesl`, shared by both). And it had no shadow: now a material
      can ask for one (`shadow` in its `transmission`), drawn into the shadow maps with a
      hole in the middle. Checked: `a_glass_ball_in_a_room_mirrors_the_room_and_not_the_sky`,
      `a_glass_ball_has_a_shadow_with_a_light_spot_in_the_middle`, and by eye
      (`pictures/house/42-glass-ball.png`). Not there: rays through the screen for glass,
      and a spot brighter than the light beside it or tinted (34.1).
    - **42.3 Light that jumped, and glass.** *Done.* Found on a video of the house.
      - *Spots on the walls jumped after the camera stopped, and a wall flashed orange.* The
        probes took a step of the camera for a change of the scene (places in `f32` from the
        camera, the level of detail), forgot what they knew and showed one filling of 128
        rays, in which the small bright bulb is hit by one ray or by three. Now the things
        are compared by their places in the world, one change is one hurry, and the bulb of
        a lamp is not counted, as the lamp lights the room already. The red trace was the
        same light going from probe to probe: after a change of the lights the first round
        is lit by the lamps alone. The lists of the clusters and the places in the shadow
        atlas keep nothing between frames, and were not the cause. Checked:
        `a_still_camera_at_the_door_sees_a_still_room` and
        `a_still_camera_in_the_yard_sees_still_walls` (neighboring frames differ by less than
        5 of 255 in any square of 16 pixels; up to 92 and 96 before).
      - *The shade of the lamp was gone behind the door.* The picture behind a glass was copied
        before anything that blends was drawn, and the order was that of the origins of the
        models, not of their middles. Checked: `what_blends_is_seen_through_a_glass`,
        `a_glass_is_seen_through_a_glass`.
      - *Blinding dots in the panes of the lantern.* The highlight of a lamp was that of a
        point. Now a smooth surface shows a lamp as a disc with an edge, as bright as a bulb of
        3 cm mirrored at 4 percent. In the dusk that is still far over white, so the glass
        of the street lamp of the house has an `ior` of 1.1. Checked:
        `a_glass_mirrors_a_lamp_no_brighter_than_glass_does`, and by eye from inside the lantern.
      - *The blotches over the lamp.* The dark spot is right: it is the shadow of the metal cap.
        The swirls in it were not: the short rays of `bounced_light` leaned to some sides in
        each pixel for good. Seen by eye only, there is no test.
      - *The mirror under the horizon* is no floor: the lawn ends 60 m from the house, and the
        lower half of the picture of the sky is the sky mirrored. Left as it is.
      - Limits: the metal of the lantern mirrors the bulb with some noise, which is close to
        what the test of the yard allows (4.7 of 5); for up to two seconds after a stop the light still settles slowly (13 of 255 at
        the most); what the second copy costs was not measured.

**The limit of 16 textures.** A stage of a shader may read 16 textures, and the
material (8) and the scene (8) take all of them since stage 26: the bounced light and
the reflections are each one texture for `zenith.opaque`, made by a pass before it, so
no more had to be asked for. The decals (stage 19) share the place of the picture behind
a glass, which only `zenith.transparent` reads. The next texture of a material or of the scene needs it.
The 16 are only what we ask for:
the device is opened with the limits every WebGPU device has. What the adapters
of one laptop give (measured, with a pipeline that reads 32 textures made on
each):

| Adapter | Textures a stage | Samplers a stage |
| --- | --- | --- |
| DX12, any | 786424 | 2048 |
| Vulkan, NVIDIA RTX 3050 Ti | 524288 | 524288 |
| Vulkan, Intel UHD | 58 | 64 |
| OpenGL | 16 | 16 |

So there is no need to save textures on DX12 and Vulkan. **[proposed]** With the
first stage that needs more than 16: one function in the renderer
gives the limits for an adapter (up to 48 textures and as many samplers), and
every host opens its device with it; the workshop, the editor and the tests ask
for the default by themselves today. Where the adapter has only 16 (OpenGL,
some browsers) the graph goes without the new inputs, with a line in the log.

**DirectX.** No slowdown of DX12 was measured. What `wgpu` does not give:
DLSS and XeSS, and fine control of the memory. To do when it matters: the same
scene on DX12 and Vulkan with `GpuTimings`, and the stutter of the first use
of a pipeline.

## 17. Open questions

- Worlds are YAML today (`.zenith`, `serde-saphyr`), and by the new rule a
  scene is JSON with a `uuid`. When and how they move is outside this plan.
- The extensions `.zenithtexture`, `.zenithmaterial` and `.zenithgraph` are
  proposals waiting for a yes.
- Several materials for the sub-meshes of one model.
- A shader found by its name (a path in `Shaders://`) or by a UUID like the
  other assets (in a `// zenith-shader:` line, or a `.zenithshader` JSON
  beside the `.wesl`). The name is proposed: simpler, what shader tools leave
  alone, and the path WESL imports by anyway; the cost is that moving a
  shader breaks the materials and imports that name it, unless the editor
  rewrites them.
- The scripting language of the script passes, and how it calls into the
  engine (Gleb).
- Three things to **[verify]**: `Send + Sync` of wgpu on wasm, registering an
  external texture with `dear-imgui-wgpu`, `dear-imnodes` with
  `dear-imgui-rs` 0.18.

## 18. Later: finding an asset by the hash of its content

Not now; after the editor works with assets.

A reference to a model (or a texture) can also be a path with the hash of
what is expected there: `Assets://Models/Cube.zenithmodel` + hash. If the file
at the path is not that one (another file took its place, or there is
nothing), the asset is looked for by its hash wherever it is now.

- **The hash is stored, never worked out on load.** The container keeps it in
  its header (format version 2: 32 more bytes after the length of the
  settings), so the registry reads it with the id, from the header only. It is
  written when the asset is made (import, copy) and when its source is
  replaced. SHA-256 of the source bytes, from `sha2`, which the engine already
  has.
- **The registry keeps a second index**: hash to the assets that have it
  (copies of one source share a hash).
- **Lookup of a path + hash**, in this order:
  1. the file at the path has that hash: it is the one;
  2. another file has that hash: the asset was moved, use that file (the
     editor can offer to fix the reference);
  3. the file at the path is of the same kind with another hash: its source
     was replaced, use it and warn;
  4. nothing: the stand-in of a lost asset, as for an unknown `AssetId`.
- **With the UUID, not instead of it.** The id stays what components refer
  to; path + hash is for what has no id to hold: a path written in a script, a
  reference from another project, an asset imported again from its source
  (a new id, the same content).
- JSON assets (materials, graphs) are edited by hand and change all the time:
  they get no hash.

## 19. Shaders in the project

**[decided]** The shaders the renderer draws with are files of the project,
and it loads them from there, not from copies built into the engine. A game
can change how the engine draws, and can add shaders of its own.

### Where they are

- `Assets/Shaders/`, with a scheme of its own, `Shaders://` (like
  `Worlds://`, which is `Assets/Worlds`). **[proposed]**
- **[decided]** The shaders are written in **WESL** (WebGPU Extended Shading
  Language): WGSL with modules (`import`) and conditional compilation
  (`@if`). `.wesl` files, text, for diffs and merges. Nothing goes to LFS.
  The engine compiles them to WGSL with the `wesl` crate (0.6, MIT or
  Apache-2.0) when it loads them; wgpu only ever sees WGSL. Plain WGSL is
  valid WESL, so a `.wgsl` file in `Shaders://` is read too.
- The engine's shaders are under `Shaders://Zenith/` (`Zenith/standard.wesl`,
  `Zenith/sky.wesl`, `Zenith/tonemap.wesl`, `Zenith/mipmap.wesl`, ...); the
  game's own are anywhere else in `Shaders://`.
- A shader is found by its name: its path in `Shaders://` without the
  extension (`Zenith/standard`), the same path WESL imports it by
  (`import package::Zenith::common::Camera;`, `Shaders://` being the
  package root). Not by a UUID: a shader file has no place for one that the
  shader tools would leave alone, and a name is what a material, a pass and
  an `import` write. Moving a shader is renaming it. **[proposed]** (the open
  question is in section 17)

### How the engine's shaders get there

- The engine keeps its copies (`include_str!`, `src/shaders/`) only to write
  them. `Project::create` (through the renderer: `zenith_filesystem` knows
  nothing of shaders) writes them into `Shaders://Zenith/`.
- An older project without them: the editor writes the missing ones when it
  opens the project, and says so.
- Each copy starts with a line the engine reads:
  `// zenith-shader: Zenith/standard 3` (its name and version). A newer
  engine with a newer version does not overwrite the file: the project's copy
  may have been changed on purpose. The editor shows "the engine has a newer
  `Zenith/standard`" with a diff, and "Replace" / "Keep". "Restore the
  engine's shaders" writes them all again.
- A built game reads them from its archive, like any other asset (the web
  too).

### Loading

- `GpuCache::shader` already takes a name and a source; a source of shaders
  (`ShaderSources`) gives the text of a name. Until this stage it gives the
  engine's copies; from here on it reads the project. The passes ask by name
  from stage 6 on, so this stage changes where the text comes from, not the
  passes.
- Shared code is WESL modules: `Zenith/common` holds the structs of the
  camera, the lights and the material, and the shaders import what they use.
  The resolver of the `wesl` compiler reads the modules through the project
  (`Shaders://`), so it works in an archive and on the web.
- Variants are WESL conditions, not files: `@if(shadows)`, `@if(normal_map)`.
  The conditions a pipeline is compiled with are part of its key (the
  `ShaderId` stands for a name and a set of conditions), so one file gives
  the variants a pass needs.
- Compiling: WESL to WGSL with `wesl`, then the WGSL is checked with `naga`
  (`wgpu::naga`) before `create_shader_module`, so an error in a project file
  does not reach the device's error handler (which panics). The error, with
  its file and line in the `.wesl`, goes to the log and the editor.
- A built game may get the shaders already compiled to WGSL by
  `zenith_build`, so it carries no compiler (smaller, on the web most of
  all). Until then the runtime compiles them. **[verify]** that `wesl`
  builds for wasm32 and what it adds to its size.
- A shader that is missing or does not compile: the engine's built-in copy
  stands in, like a lost asset, with one warning; if it is not an engine
  shader, the magenta shader. A broken edit while the game runs keeps the
  last version that compiled.
- Hot reload: the watcher of the editor sees the file change, the cache makes
  the shader again under the same id and drops its pipelines (that part is
  done in stage 3); the passes ask for them again in `prepare`.

### Custom shaders

- A material names its shader: `"shader": "Zenith/standard"` (the default),
  or `"shader": "Effects/toon"`. The old `"standard"` is read as
  `Zenith/standard`.
- What a material shader must follow, the contract with the passes that draw
  meshes:
  - the entry points `vs_main` and `fs_main` (the shadow pass also looks for
    `vs_shadow`, the depth-only version);
  - the vertex inputs of `GpuMesh::LAYOUT` (`@location(0..4)`) and of the
    instance buffer (stage 5 fixes its locations);
  - group 0 is the pass's (the camera, the lights, the shadow map, the
    environment: their structs are in `Zenith/common`), group 1 the
    material's, groups 2 and 3 are not for a material shader.
- Group 1 of a custom shader: the layout of `cache/materials.rs` (a uniform
  and two textures) in the first version. Later the shader says what it
  takes: a `struct MaterialParams` and textures named in group 1, read from
  the compiled WGSL by `naga`'s reflection. The material file then has
  `"params": { "rim_color": [1, 0.5, 0, 1] }` and
  `"textures": { "ramp": "<uuid>" }`, and the material inspector of the editor
  builds its widgets from the same reflection. **[proposed]**
- The pipeline key has the shader in it, so the opaque and transparent passes
  sort by shader before material, and a shader that fails to compile falls
  back as above.

## 20. Later: scriptable render passes (SRP)

**[decided]** Later, after the scripting is done (stage 22 of section 16; Gleb writes the scripting and this part, not the renderer work): render passes written
in the scripting language of the engine (Gleb's part), not in Rust, that the
graph uses like any other pass.

- A script pass registers itself in the `PassRegistry`: its `PassDesc` (slots,
  parameters, category) comes from the script, so it is a node in the graph
  editor with pins and widgets like a built-in pass. For this `PassDesc` and
  the other descriptions must not hold `&'static str` only: they get owned
  names (`Cow<'static, str>`) when the graph core is written (stage 4), so
  nothing has to be rewritten later. The same goes for the entry points in
  `PipelineKey`.
- What a script pass can do is the contract of section 10 and nothing more:
  ask for a pipeline from a shader of the project and a key, read and write
  its slots, set its parameters, and record commands through a small API
  (`set_pipeline`, `bind`, `draw_list("meshes")`, `draw_fullscreen`,
  `dispatch` for compute later). No raw wgpu, no resource made in `exec`.
- The cost of a script is paid per pass, not per draw: `draw_list` runs the
  draws of a whole slot natively.
- Its shaders are custom shaders of section 19, so a script pass plus a WESL
  file in `Shaders://` is a new effect with no Rust and no rebuild of the
  engine.
- What is decided before it: the scripting language and how it calls into
  the engine (Gleb), and that the renderer runs its passes on the main thread
  (it does now).

## 21. Lighting, buffers and effects

### What is drawn today

| Effect | State today |
| --- | --- |
| Shading | PBR (base color, roughness, metallic, normal map, alpha cutoff), forward, one pass per phase (opaque, transparent) |
| Lights | up to 4 directional and 16 point, in one uniform buffer, every pixel loops over all of them |
| Shadows | one directional light with up to four cascades in one map, soft edges (PCF or PCSS), the settings on the node |
| Environment | an equirectangular picture: the sky, ambient light (spherical harmonics) and reflections (prefiltered) |
| Transparency | sorted blending, no depth write |
| 2D | sprites with an order, a UV rectangle and a tint |
| Tone mapping | ACES, Reinhard, none; exposure |
| Editor | grid, gizmo lines, selection box |

Nothing else: no bloom, no ambient occlusion, no fog, no anti-aliasing, no
screen-space effects, no post-processing besides tone mapping.

### Forward+ (decided: it is built clustered)

*Done in stage 13, as the clustered grid below; the depth test of `zenith.opaque` after the pre-pass is `GreaterEqual` (the pre-pass and the pass compute the same depth), not `Equal`.*

**Decision:** the light grid is **clustered** from the start (a tile on the
screen times depth slices, 16 x 9 x 24 cells to begin with, the slices on an
exponential curve), because it fixes the transparency case below and the
volumetric fog and the decals reuse the same grid. "Tile" in the text that
follows reads as "cluster"; the depth range of a tile is then not needed, the
culling is a light against the cells.

The lighting becomes **Forward+** (tiled forward). Meshes are still shaded in
one pass, with the material they have, so MSAA, blending and custom material
shaders keep working. What changes is how a pixel finds its lights.

1. `zenith.depth_prepass`: draws the opaque and masked meshes into the depth
   buffer (and the thin G-buffer, below) first.
2. `zenith.light_cull`: a **compute** pass. It splits the screen into tiles
   (16 x 16 pixels), reads the smallest and the largest depth of each tile,
   and writes for each tile the list of lights that touch it (a storage
   buffer: a count and indices per tile).
3. `zenith.opaque` reads the list of its tile and loops over those lights
   only; the depth test is `Equal` with no depth write, so each pixel is
   shaded once.
4. `zenith.transparent` uses the same lists. The tile depth range comes from
   the opaque depth only, which is wrong for a surface in front of it, so the
   culling is done with the near plane for the far end: a little more lights
   per tile, no light missing. Clustered (depth slices as well) is the next
   step if that costs too much.

The lights move from the uniform into storage buffers, so the 4 and 16 limits
go: the number is the size of the buffer (a setting, 1024 point and spot
lights to start with). Directional lights are few and affect every pixel, so
they stay out of the culling and are looped over directly. New light type:
`SpotLight` (position, direction, range, inner and outer angle). Area lights
are stage 29.

What it needs from the graph:

- **Compute passes.** `RenderPass` gets a `begin_compute_pass` in
  `ExecContext` next to `begin_render_pass`, and a `PassCategory::Compute` for
  the colors of the nodes. `PipelineKey` gets a compute variant. WebGPU has
  compute, storage buffers and `atomics`; the limits to respect are
  `maxStorageBuffersPerShaderStage` (8 by default) and
  `maxComputeWorkgroupSize` (256).
- **Buffer slots.** A slot kind for a storage buffer beside the textures and
  the data (`SlotKind::Buffer`), created by a pass with a size rule, so the
  light list is a resource of the graph and not a hidden one.
- The `lights` data slot stays as the CPU side of the lights; the new
  `light_grid` slot carries the tile lists to the passes that shade.

### G-buffers

*Done in stage 13: `zenith.depth_prepass` writes `depth` and the lazy `normal`, `velocity` and `entity_id`; with MSAA they stay multisampled. `zenith.resolve` resolves them to one sample when they are linked, taking the first sample (never a mean); `entity_id` is `Rg16Uint`, as a 32-bit format does not multisample.*

*Picking (done): `zenith_renderer::pick` has `PickRequest(Option<PickQuery { host, pixel }>)` and `PickResult(Option<Option<Entity>>)`, and the node `zenith.pick` of the editor graph reads `resolved_entity_id`: it copies the one texel under the pixel into a small buffer and maps it without waiting for the GPU (the answer comes a few frames later; `None` until then, `Some(None)` for nothing). With no request it copies nothing. The pixel is in the pixels of the target of the view; a view that is a part of the target, or drawn at another scale, is accounted for.*

*Selection frame (done, stage 14.7): the resource `pick::Outlined(Vec<Entity>)` (the editor writes it every frame) and the node `zenith.outline` of the editor graph, after the tone mapping. It draws the selected models once more into a mask with no depth test and reads `resolved_depth`, so the frame goes around all of a thing and is weaker where something stands in front of it. A pixel is the frame where it is not a selected entity itself and one is within `width` pixels (outside the object, so it never covers it). Parameters: `color` (default `#ff8a00`, sRGB), `width` (3 px; the radius follows the `render_scale` of the picture) and `hidden` (how strong the frame is behind other things, 0.35; 0 leaves it out). With nothing selected the node does nothing. The renderer does not know the DPI scale of a window: the host writes it into the resource `targets::DisplayScale`, and the width is multiplied by it.*

*Gizmos: `editor.gizmos` draws its lines over everything (`on_top`, on by default); the grid keeps its depth test.*

Forward+ has no fat G-buffer for lighting. What the effects need (ambient
occlusion, reflections, decals, motion blur, picking, outlines) comes from a
**thin G-buffer** that the depth pre-pass writes as extra color targets, so
it costs one pass and no more geometry:

| Target | Format | What | Used by |
| --- | --- | --- | --- |
| `depth` | `Depth32Float` | scene depth | culling, AO, fog, DoF, soft particles, decals |
| `normal` | `Rgb10a2Unorm` (octahedral, roughness in the last bits) | normal and roughness | SSAO, SSR, decals |
| `velocity` | `Rg16Float` | motion of a pixel since the last frame | TAA, motion blur |
| `entity_id` | `Rg16Uint` (the number in two 16-bit halves; a 32-bit format does not multisample) | the entity of the pixel | picking in the Viewport, outline by silhouette |

Each is an output of the pre-pass in the graph and can be left out of a graph
that does not use it (an unlinked output is not allocated). The editor
graph keeps `entity_id`, which gives exact picking and a real silhouette
outline instead of a box. A fully deferred shading path is not planned.

### Frame buffers

The graph already makes transient textures from a pool. A **frame buffer**
is the named set of attachments a group of passes draws into, and it also
covers what must live longer than one frame:

- `FrameBuffer` in the description of a graph: a name, a list of color
  attachments, an optional depth, a size rule (`FromParam`, a fraction of the
  view, a fixed size) and a format rule. Passes name a frame buffer instead of
  each slot, so `depth_prepass` and `opaque` share one set.
- **History.** A texture can be marked `history`: the pass reads the one of
  the last frame and writes the new one; the two swap each frame, per view.
  This is what temporal AO needs. What later passes draw over the texture gets
  into its history: TAA therefore keeps a copy of its own, or the bloom after
  it would be added again every frame.
- **Resolution scale.** The scene frame buffers can be a fraction of the
  target (a setting), and the last passes scale up; the UI stays sharp.
- A camera that draws into a render texture (`CameraTarget::Texture`) is a
  frame buffer an asset can read.

### Effects, one by one

State: **done**, **planned** (with the stage) or **later**.

**Shadows** (they are different kinds, one per light kind):

| Kind | What | State |
| --- | --- | --- |
| Directional, one map | orthographic, PCF | done (one cascade) |
| Cascaded shadow maps | 1 to 4 cascades, each around the sphere of its slice of the view, a blend between cascades, a texel-snapped matrix against shimmering (in `f64`); SDSM fitting as an option | done, stage 18 (`prepare/cascades.rs`); SDSM later |
| Spot light | one perspective map | done, stage 18 (`zenith.light_shadows`) |
| Point light | six faces, in an atlas (no cube arrays on the web) | done, stage 18 (`zenith.light_shadows`) |
| Soft edge | PCF with a rotated Poisson disk, and PCSS (the radius follows the distance to the blocker); the filter is a setting of the shadow node: `hard` (hardware PCF), `soft` (a disc of PCF looks turned by a noise), `contact_hardening` (PCSS; `sun_angle` is the size of the sun, `light_size` the radius of the lamps) | done for the sun, the point and the spot lights, stage 18 |
| Holes of masked materials | a caster whose material is `mask` is drawn into the map with its alpha test, so a grate casts the shadow of a grate; a solid one has no fragment stage | done, stage 18 (`shadow_tiles.rs`) |
| Contact shadows | a short ray march in the depth of the pre-pass toward the sun, over small details; the opaque pass takes the darker of this and the shadow map. For the sun only, and only from what the picture shows | done, stage 18 (`zenith.contact_shadows`) |
| Shadow bias | constant, slope-scaled and normal offset together, and receiver plane bias for the wide kernels; settings of the shadow node | done, stage 18 |
| Static shadow cache | maps of lights that did not move are kept | later |

The shadow maps are packed into one atlas with a list per light, so the
number of shadowed lights is a budget, not a limit of the shader.

**Ambient light and reflections**

| Effect | State |
| --- | --- |
| Image based lighting from the environment picture | done (diffuse and specular from the same picture) |
| Prefiltered specular (roughness in the mips), irradiance as spherical harmonics, the split sum with an analytic fit in place of a lookup table | done, stage 18 (`zenith.environment_light`) |
| Reflection probes (box-projected) | done, stage 26 (`ReflectionProbe`, `zenith.reflections`) |
| SSAO, as GTAO (depth and normal) | done, stage 14.4 |
| Screen-space reflections | done, stage 26 (`zenith.reflections`; a march in even steps, not hierarchical) |
| Specular occlusion from AO | done, stage 16: `zenith.ao` before `zenith.opaque`, see section 24 |

**Anti-aliasing**

| Effect | State |
| --- | --- |
| MSAA (2x, 4x, 8x on the forward passes) | **done** (4x; the setting `msaa`, the color and the depth resolve in `zenith.resolve`; 2x and 8x are later) |
| SSAA (a render scale above 1) | **done** (the setting `render_scale`, 50 to 200 percent) |
| FXAA | done, stage 14.3 (the cheap one for the web) |
| SMAA (1x and T2x) | done (1x, areas calculated in the shader), stage 14.3 |
| CMAA2 | done (`zenith.cmaa2`), stage 14.3. The shapes are found in a compute shader and drawn as strips with adding blending, where the original writes them into linked lists |
| TAA (jitter, velocity, history, clamp and sharpen) | done, stage 14.3 |

**Post-processing** (all as nodes of the graph, in this order in the default
graph):

| Effect | Notes | State |
| --- | --- | --- |
| Fog | exponential height fog with a color of its own or the color of the sky behind it (`sky_color`, with a blur), so far things melt into the sky | done, stage 14.4 |
| Bloom | downsample and upsample chain (no big blur), a threshold and an intensity | done, stage 14.2 |
| Automatic exposure | a histogram of the scene luminance, eye adaptation over time | done, stage 14.1 |
| Depth of field | circle of confusion from depth, near and far blur, a bokeh gather | done (`zenith.depth_of_field`), stage 15, section 25 |
| Motion blur | from the velocity buffer | done, stage 14.6 |
| Tone mapping | ACES, Reinhard, AgX, Khronos PBR Neutral, none | done, stage 14.1 |
| Color grading | a 3D lookup table and the usual sliders (contrast, saturation, white balance) | done, stage 14.5 |
| Decals | boxes projected onto the depth, mixed into the surface before it is lit | done, stage 19 (`Decal`, `zenith.decals`) |
| Outline | silhouette from `entity_id`, editor selection first | done, stage 14.7 |

**Other**

| Effect | State |
| --- | --- |
| Atmospheric scattering (the sky, the haze with distance, the color of the sun), section 22 | done, stage 19 (`zenith.atmosphere`, `zenith.aerial_perspective`) |
| Volumetric fog and light shafts | froxels, section 22 | done, stage 19 (`zenith.volumetric_fog`) |
| Order independent transparency (weighted blended) | later, if sorting is not enough |
| Particles (compute, billboards) | later |
| Path tracing, ray traced shadows, reflections, GI | the Hardware profile and a slow Software path tracer, section 22 | planned, stage 21 |
| Global illumination | screen-space GI and irradiance probes done, stage 27; the rest of it in stage 24; no baked lightmaps |

Every effect is a node with parameters in the graph, so it is off by being
left out, and the cost is paid only when it is in. Each needs the compute and
the frame-buffer parts above, which is why they come first.

## 22. Techniques, and graphs for Software and Hardware

### The kinds of forward and deferred

| Name | How a pixel finds its lights | Good | Bad |
| --- | --- | --- | --- |
| Forward | loops over all lights | simple, MSAA, blending | cost grows with lights |
| **Forward+** (tiled forward) | a list per 16 x 16 tile | many lights, MSAA, blending, any material | the depth range of a tile is wide at edges; transparent surfaces need care |
| **Clustered forward** | a list per 3D cell (tile and depth slice) | the lists are tight, transparency works, volumetric fog reuses it | more memory and more work in culling |
| Deferred | lights shade a G-buffer | cost does not depend on geometry | no MSAA, no blending, a fat G-buffer, bandwidth |
| Tiled / clustered deferred | the same lists over a G-buffer | many lights, cheap | the same limits as deferred |
| Light indexed deferred | lights drawn as volumes | few lights are cheap | overdraw of volumes |
| Visibility buffer | triangle ids stored, shaded later | the least bandwidth, material batching | needs bindless and a lot of work |

The plan is Forward+ first, with the light list built so that it can become
clustered (one more dimension) without touching the passes that read it.

### Shadow algorithms

**Making the map**
- Shadow mapping: depth from the light, compared in the shader. What we do.
- Cascaded shadow maps (CSM / PSSM): several maps along the view, the near
  ones sharp. Cascade splits are a mix of linear and logarithmic.
- SDSM: the splits fitted to the depth that is really on the screen (a
  depth reduction in compute finds the nearest and the farthest pixel, the
  cascades are made to fit that). Planned for stage 18 as an option over the
  plain CSM.
- Point lights: six faces (cube) or an atlas of six squares; the web has no
  cube arrays, so an atlas. Dual paraboloid is cheaper but has artefacts.
- Virtual shadow maps (UE5): a huge sparse map. Out of reach, not planned.

**Filtering the edge**
- Hardware PCF: the comparison sampler does 2 x 2 for free. Done.
- PCF with a kernel (Poisson disk, rotated by a noise): the edge gets soft
  and noisy-but-smooth. Stage 18.
- PCSS: first finds the blockers, then sets the radius by the distance, so a
  shadow is sharp at the foot and soft far away. Costs a lot of taps.
- VSM, ESM, EVSM, MSM: store moments, so the map can be blurred and sampled
  with a filter. Light bleeding or a lot of memory; not planned.

**Bias**
- Constant plus slope-scaled depth bias, and a **normal offset** (move the
  point along the normal by a texel); receiver plane depth bias for large
  PCF kernels. A bias is a setting of the light.

**Without a map**
- Contact shadows: a few steps of a ray in the depth buffer toward the light.
  Catches what the map is too coarse for. Stage 18.
- Screen-space shadows are the same thing for the whole light.
- Distance field shadows and capsule shadows (UE): need a distance field of
  the meshes. Later, maybe.
- Ray traced shadows: exact and soft, in the Hardware graph (below).
- Baked shadows: lightmaps. A later question.

### Anti-aliasing

| Kind | What it does | Cost | Notes |
| --- | --- | --- | --- |
| MSAA 2x/4x/8x | samples the edges of triangles | memory and bandwidth | forward only; the depth resolves; no help for shader aliasing |
| SSAA | draws bigger, shrinks | very high | a "render scale" above 1 does it |
| FXAA | one post pass on the picture | tiny | blurs; the web fallback |
| SMAA (1x, T2x) | finds edge shapes, blends | small | sharper than FXAA |
| CMAA2 | compute edge pass | small | touches only the steps of slanted lines: text and textures stay sharper than with SMAA |
| **TAA** | jitter per frame and a history | small, needs velocity | blurs a bit, ghosting; fixed with a sharpen and a clamp |
| Upscalers (TSR style, FSR 2/3) | TAA at a lower resolution, scaled up | gains time | done, stage 31 (`zenith.upscale`); DLSS/XeSS are vendor SDKs and not reachable from `wgpu` |
| Geometric / specular AA | widens roughness by the variance of the normal | free | always on in the shader |
| Alpha to coverage | soft edges of masked materials (leaves) | free with MSAA | a material flag |

All of them are nodes, so a graph picks what it wants. The setting
`anti_aliasing` is a list that may hold several, with the rules that make
sense: geometric AA always; MSAA with FXAA or SMAA; TAA instead of FXAA and
SMAA (it can run with MSAA on, which is expensive); an upscaler needs TAA's
inputs. The editor shows the combination as the nodes it makes.

### Decals

A decal is a picture put on top of the surfaces that are already there: a
bullet hole, blood, dirt, a road mark, a painted sign.
- **Mesh decals**: a plane drawn on the surface with a depth bias. The
  simplest; it needs a mesh that fits.
- **Projected (box) decals**: a box volume in the world; every pixel of the
  scene that is inside the box takes the picture projected along the box.
  This needs the depth (and the normal, to fade at steep angles), which the
  thin G-buffer has.
- In deferred these are written into the G-buffer. Here (forward) there are
  two ways: **clustered decals**, which go into the same cells as the lights
  and are blended by the material shader (works with every material, costs
  every pixel a loop), or a **decal pass** after the opaque pass that draws
  the boxes over the color (cheap, the lighting is the one of the pixel under
  it). The first version is the pass; clustered decals when the lights are
  clustered.
- Fields: a material or a texture set (color, normal, roughness), a size, a
  fade angle, a sort order, a lifetime (so they can disappear).

*Done in stage 19, in a third way: the pass draws the boxes over the depth of
the pre-pass, before the opaque pass, and the material mixes them into its surface. It
is as cheap as the pass over the color and has the right light; clustered decals are
not needed for that.*

### Volumetric light and fog, and keeping them cheap

It is not hard if it is made in the cheap way. What is cheap:

1. **Height fog**, analytic: no marching, the fog on a ray has a closed form.
   One line in the final pass. Always on in every graph.
2. **Light shafts as a screen-space blur** from the sun: nearly free, fake,
   needs the sun on the screen. Optional.
3. **Froxel volumetric fog** (what shipped games use): a 3D texture lined up
   with the camera, for example 160 x 90 x 64 cells with the depth slices on
   a curve. Compute passes: (a) write the density and the scattering of each
   cell, (b) add each light (the light cells of Forward+ or the clustered
   grid) with its shadow map, (c) integrate along the depth. The shading
   pass reads the result with one texture sample per pixel. The cost does not
   grow with the screen size, only with the cells. Two more things make it
   cheap: **temporal reprojection** (jitter the cells per frame and blend with
   the last frame, so it can use few samples per cell) and a **lower
   resolution** than the screen.
4. Ray marching the sun through the cascades with few steps and blue noise,
   upscaled: only if the froxels are not enough.

The web can do it: 3D storage textures with `rgba16float` are allowed for
writing in WebGPU. It needs the compute pass, the frame buffers with history
and the shadow atlas, so it comes after stages 13 and 18 (stage 19).
Parameters: density, height falloff, scattering color, anisotropy, the
distance, the cell counts, and per light a "volumetric" intensity.

### Graphs for Software and Hardware

A **profile** says what the graph needs from the machine:

- **Software**: rasterization and compute shaders only. It runs on every
  device that WebGPU runs on, the web too. Forward+, shadow maps, SSAO, SSR,
  froxel fog, TAA: all of section 21. This is the default.
- **Hardware**: needs ray tracing hardware (ray queries, an acceleration
  structure). Ray traced shadows, reflections, ambient occlusion and global
  illumination, and the **path tracer**. In `wgpu` ray tracing is behind an
  experimental feature on Vulkan, DX12 and Metal and does not exist on the
  web, so this profile is native only. Looked up in the
  source of `wgpu` 30: `EXPERIMENTAL_RAY_QUERY` is offered on all three (DX12 from
  ray tracing tier 1.1), the vertices of the triangle that was hit
  (`EXPERIMENTAL_RAY_HIT_VERTEX_RETURN`) are documented for Vulkan only.

How it fits the graphs:

- A graph asset gets a field `profile` (`software` or `hardware`) and a
  `platforms` list (for example `desktop`, `web`, `mobile`); empty means all.
  A pass has a `requires` in its description (a feature of the device, a
  limit), and a graph that uses a pass the machine cannot run does not
  compile for it, with the reason in the diagnostics.
- **The graph set** of a project (a file in `Settings/`): for each platform,
  the graph per profile. The renderer decides at start: the Hardware graph if
  the device has the features and the setting allows it, else the Software
  one. The camera may name a graph (it wins); then the main graph of the
  profile; then the built-in graph of the profile.
- The built-in graphs are `builtin_software` (what we have, growing with the
  stages) and `builtin_hardware` (stage 21). The editor graph is the same
  idea: `editor_software`, `editor_hardware`.
- The graph editor shows the profile and marks nodes that the other profile
  cannot run.
- A game can switch the profile at run time (the quality menu); passes are
  made again for the new graph, the cache stays.

**Path tracing**
- *Hardware*: one ray query path tracer pass: a primary ray per pixel, a few
  bounces, next event estimation toward the lights, the same materials as the
  raster path (so the PBR parameters are shared), accumulation over frames
  while the camera is still, and a denoiser (a classic one, no neural network:
  an edge-aware a-trous wavelet filter guided by the normal, the depth and
  the albedo, with a temporal part like SVGF) for real-time use. It is a node: `zenith.path_trace`.
- *Software*: the same algorithm with the BVH built on the CPU and traversed in
  a compute shader. It runs everywhere and is slow, so it is for the
  reference picture in the editor ("bake a still") and for the web where
  nothing else exists. Only the traversal differs; the shading code is
  shared.
- Both are for the editor and for games that want it; the raster graphs do
  not depend on them.

### Atmospheric scattering

The blue of the sky, the red of the sunset, and the haze that makes far
mountains pale and blue (**aerial perspective**) come from light scattering in
the air. The way to do it in real time (Hillaire, 2020) is lookup tables that
are small and cheap to update:

1. **Transmittance table** (2D): how much light of the sun reaches a point at
   a height, along an angle. Made once, remade when the atmosphere settings
   change.
2. **Multiple scattering table** (2D): the light that scattered more than
   once; it keeps the sky from going dark.
3. **Sky-view table** (2D, per frame, small): the color of the sky in every
   direction from the camera. The sky pass reads it instead of marching a ray
   per pixel.
4. **Aerial perspective** (a 3D table in the camera froxels, shared with the
   volumetric fog): the haze and the loss of color along the way to every
   pixel. The scene pass applies it with one sample, so far geometry gets
   the blue.

Parameters: the planet and atmosphere radius, Rayleigh (blue, air),
Mie (white, dust and haze), ozone, the sun direction and color; the
directional light of the world can drive it, so the sky follows the sun. The
tables also give the ambient light and the color of the sun on the ground, so
a sunset turns the whole scene. It replaces the environment picture as the
sky when it is on (the picture stays for the reflections, or is rendered
from the atmosphere into a cube map). It is compute and small textures, so it
runs on the web. It is a node: `zenith.atmosphere`.

*Done in stage 19. The aerial perspective has a 3D table of its own (32 cells on a
side, to 32 km), as the cells of the fog end after some meters.*

### Light through transparent things

What a transparent material can do, from cheap to costly:

1. **Blending** (what we have): the color of the surface mixes with what is
   behind it by alpha. No bending of light at all.
2. **Absorption** (Beer-Lambert): glass and water take light out by the
   thickness, so thick stained glass is darker and more colored than thin.
   Needs the thickness (the depth behind minus the depth of the surface, or a
   value in the material). Cheap.
3. **Transmission with refraction (screen space)**: the opaque pass is copied
   (with its mips), and the transparent surface samples that copy at a point
   moved along the refracted direction by the normal and the index of
   refraction. Roughness picks a blurrier mip (frosted glass). Cheap, looks
   right for bottles and windows; it cannot show what is not on the screen or
   what is in front of the glass. *Done* in stage 17 (`zenith.scene_color`),
   with the absorption of 2.
4. **Dispersion**: the index of refraction depends on the color, so the
   colors bend by different amounts. In screen space it is done by sampling
   the copy three times (red, green, blue) with three slightly different
   indices: colored fringes on the edges of glass. Cheap, a parameter of the
   material (`abbe` number).
5. **Subsurface scattering** (skin, wax, marble, leaves): light goes in, wanders
   and comes out nearby. In raster it is a blur of the diffuse light in
   screen space or a thickness-based glow; real in the path tracer.
6. **Real refraction**: light follows the glass, bends at each surface and may
   bounce inside. Needs ray tracing: the Hardware profile and the software
   path tracer, stage 21.

**A prism that turns white light into a rainbow.** Dispersion is the same
effect: the index of refraction of glass is a bit larger for blue than for
red, so a beam that goes through a prism fans out. How hard it is depends on
what is wanted:

- *Seeing the colors in the prism* (fringes, a rainbow inside the glass, edges
  of a lens): easy, point 4 gives it.
- *A decoration* (a beam of light with a rainbow fan on a wall): easy and
  honest, a mesh or a decal with a gradient made by hand and driven by the
  angle. It is a fake but it looks the same, and it is what most games do.
- *The real thing: a white beam goes through a modelled prism and paints a
  rainbow on a wall.* That is a **caustic**, and it is the hard case for any
  renderer. It needs the Hardware profile: a spectral path tracer (each path
  picks a wavelength, the index of refraction comes from a formula like
  Cauchy or Sellmeier, the result is turned into a color with the standard
  color matching curves). The dispersion in the glass itself is easy in that
  tracer; what is hard is that the light reaches the wall only through the
  glass, and a path that starts at the camera and tries to connect to a
  light cannot do so through a refracting surface. So the wall stays black
  and noisy unless the tracer also follows light from the lamp
  (bidirectional tracing, photon mapping or light tracing). That is a
  separate piece of work after the path tracer works, and the result is a
  slow picture that converges over seconds, not a real-time effect. It is
  noted as **later**, after stage 21; the photons of stage 34.2 ("Caustics" below)
  are its first half.

So: rainbows in the glass, soon and cheap; a rainbow on the wall, as a fake
at once or physically much later.

### Caustics

Glass, water and polished metal do not only stop light, they gather it: a ball of
glass has a dark shadow with a bright spot in it. **The example to check with** is
the glass ball on the table of the house (`Glass Ball`, material `SolidGlass`)
under the pendant lamp.

*What we have.* Nothing of it: glass casts no shadow at all, as the shadow passes
get the list of the opaque models. The table under the ball is lit as if the ball
were not there. Ray tracing is in the plan (stage 21), but none of it is built.

*What it should look like.* Calculated by following 600 000 rays from the lamp
through the ball (12 cm, index of refraction 1.5, the lamp a point 1.04 m away,
19 degrees from the vertical): the shadow is 13 cm wide, the spot in it 2.6 cm.
73 percent of the light gets through, so the spot is on average about 18 times
as bright as the table beside the shadow, and more in places. A lamp with a size
blurs it. So the spot is small and very bright, and it needs the HDR picture, the
exposure and the bloom that are there.

**1. The imitation** (Software profile)

*1a. A decal, today, without code.* A `Decal` under the ball with a dark ring and
a light middle, `Normal` and `Gloss` at 0.

- Needs: a texture, a material and an entity. The ball takes no decals, so it
  stays clean, and shows the decal through itself.
- Costs: next to nothing. The decals pass with the puddle of the yard took 0.07 to
  0.13 ms (measured on a hot GPU, 1280 x 720).
- Limits: a decal changes the color of the surface and adds no light, so the spot
  is at most as bright as white paper in that place, not 18 times the table. It does not
  know the lamp: it stays when the lamp is off, or when the ball rolls away, and it
  darkens the light of every other lamp too. For a still picture only.

*1b. A texture projected by the lamp* (a light cookie). It multiplies the light, so it
can be brighter than 1 and goes out with the lamp. But the engine has no cookies
yet, a point lamp needs six sides of it, and the picture still has to be made by hand for one
place of the ball. Good for windows and water; not the way for the ball.

*1c. Shadows of glass* **[proposed]**: this is stage 34.1. A node
`zenith.glass_shadows` draws the glass from each lamp, in the same tiles as
`zenith.light_shadows` (and the cascades of the sun), into a second atlas: how much
light gets through, by color, and the depth of the glass. The lit passes multiply the light
of the lamp with it behind the glass. The middle, where the surface faces the lamp,
lets through more than 1, the rim almost nothing.

- Needs: the glass models as input (`zenith.input_meshes` with the phase
  `transparent`, only materials with a `transmission`); one texture, `Rgba16Float`
  (the color, and the depth in alpha); two values in the `transmission` of the
  material, the strength and the size of the spot, 0 by default, so a window casts
  a plain tinted shadow. The absorption and the index of refraction are
  already there. The texture is the 17th of the lit passes, so the function that asks an adapter for
  more ("The limit of 16 textures", section 16) comes first.
- Costs **[estimate, to be measured]**: 0.2 to 0.4 ms at 1280 x 720 on the RTX 3050 Ti
  laptop: few triangles into the tiles, and one more read for every lamp with a
  shadow. Nothing with no glass near a lamp.
- Limits: the shape of the spot is a guess, right for balls and drops, wrong for a
  bottle or a prism. It stays inside the shadow and does not change with the distance to
  the table, where a real one gathers and spreads again. No light thrown aside by
  metal or by the inside of the glass, no rainbow. It is as sharp as the tile of the
  lamp: with the 512 texels a side of today the spot of the ball in the house is about 6
  texels wide, so such a lamp wants a bigger tile (`point_size`). Without the 17th texture
  (OpenGL, some browsers) the node is left out.

**2. Traced caustics** (Hardware profile, stage 34.2)

A path from the camera does not find a small lamp through glass (see the prism
above), so the light is followed from the lamp. A node `zenith.caustics`: photons go
from each lamp only toward the models marked as casters, a ray query follows them
through the glass (bent at each surface, dimmed by the absorption, with the Fresnel
term), and where they land they are added to a picture of the light on the screen, each
as a small spot as wide as its bundle of rays has become. Then the mean over the frames
and the denoiser. `zenith.opaque` adds it as diffuse light.

- Needs: stage 21 (the acceleration structures with the glass in them, ray queries, the
  denoiser); the normals and the material at a hit, read from the mesh buffers by
  the number of the triangle; a flag on the model or the material that makes it a caster;
  and glass that casts a **full** shadow, since the photons bring back what gets
  through (with 34.1 on as well the light would be counted twice, so a graph has one of
  them).
- Costs **[estimate, to be measured]**: 1.5 to 3 ms at 1280 x 720 on the same laptop,
  for one ball and one lamp with 65 000 to 260 000 photons a frame, each of about three
  rays: tracing 0.3 to 1 ms, drawing the photons 0.3 to 0.7 ms, the mean and the
  denoiser 0.7 to 1.3 ms. The tracing and the drawing grow with every pair of a lamp and
  a caster, so there is a limit of pairs, the nearest first.
- Limits: only with ray tracing hardware, native, behind an experimental feature of
  `wgpu`; elsewhere the graph falls back to 34.1. Noise and a trail behind a fast ball or
  lamp. Light only on what is on the screen: not in reflections, not behind other glass.
  One index of refraction for all colors at first; a rainbow takes one ray for each
  of three colors, about three times the tracing.
- What it gives beyond the ball: bottles, lenses, the light a brass vase throws on the
  table, moving water.

For a still picture the path tracer of stage 21 needs the same photons (light tracing);
it can take them from this node and let them add up for some seconds.

| | Decal (1a) | Shadows of glass (34.1) | Traced (34.2) |
| --- | --- | --- | --- |
| Needs ray tracing | no | no | yes, stage 21 |
| Follows the lamp and the ball | no | yes | yes |
| The shape is right | drawn by hand | for balls, about | yes |
| Brighter than the lit table | only up to white paint | yes | yes |
| Cost a frame | about 0.1 ms | 0.2 to 0.4 ms (estimate) | 1.5 to 3 ms (estimate) |
| Web | yes | with more than 16 textures | no |

## 23. Bright spots, lens effects and the rest of the catalog

### What a bright thing leaves on the picture

These are different effects with different causes; a graph can have any of
them, each as its own node (or one node with switches).

| Effect | What it looks like | Cause | How it is made | State |
| --- | --- | --- | --- | --- |
| **Bloom** | a soft glow around bright areas | light scattering in the eye or the lens | a chain of downsamples and upsamples of the bright part, added back | done, stage 14.2 |
| **Glare / starburst** | rays or a star from a bright point | diffraction at the aperture blades and the lashes | a streak filter: the bright part is smeared along a few directions (2 to 8 rays, a rotation; the `star_` parameters of `zenith.bloom`) | done, stage 14.2 |
| **Anamorphic streak** | one long horizontal (often blue) line | the cylindrical lens of a cinema camera | a streak filter along X only, tinted | done (no tint), stage 14.2 |
| **Lens flare: ghosts** | a row of colored discs on the line through the screen center | reflections between the lens elements | the bright part is mirrored through the center and repeated with a tint (screen space), or sprites placed along the line | done, stage 14.2 |
| **Lens flare: halo** | a ring around the center | the same, the ring is the shape of the aperture | a ring sampled from the mirrored bright part | done, stage 14.2 |
| **Bokeh** | bright discs (or polygons) in the blur of what is out of focus | the aperture shape in the depth of field | a gather or scatter blur by the circle of confusion; the shape is a texture or a polygon of N blades | with the depth of field, later |
| **Light shafts / god rays** | beams in dust or mist | scattering along the ray | section 22 (screen space or froxel fog) | done, stage 19 |
| **Sun disc and corona** | a bright disc with a halo | the sun itself | in the atmosphere node (section 22) | done, stage 19 |
| **Flare sprites** | the same as lens flare but from a game object, hidden by what stands in front | an artist's choice | a sprite at the light's screen position, scaled by an occlusion test (a few depth samples) | later |

Anything that adds light needs the scene in **HDR** (we have that), and the
bright part is picked by a threshold or, better, by the exposure, so a lamp
in a dark room blooms and a lamp in daylight does not.

### The rest of the catalog

What the lists of modern techniques name, with what we do about each.

| Technique | What it is | Plan |
| --- | --- | --- |
| Motion blur | smear along the velocity | done, stage 14.6 (the same velocity as TAA) |
| Depth of field and bokeh | blur by the distance from the focus plane (in front of it and behind it), with bright discs | done: stage 15, section 25 (both fields); stage 14.6 (`zenith.bokeh`, one layer at full size) |
| Subsurface scattering | light that enters a material and leaves nearby (skin, wax, leaves) | screen-space blur of the diffuse light for raster, stage 30; true in the path tracer |
| Iridescence / thin film | rainbow on soap, oil, beetles, heated metal | a material parameter (thickness and index of the film), the shader computes the interference per color; cheap, planned with the material work |
| Dispersion | the rainbow in glass | section 22 |
| Caustics | patterns of light from glass and water | "Caustics" in section 22: stage 34.1 (glass, an imitation) and 34.2 (traced, after stage 21); water is an animated texture projected by the light, later |
| Displacement | the surface really moved by a height map | needs tessellation or a dense mesh; later |
| Parallax occlusion mapping | the look of relief on a flat surface by a ray in the height map | a material option, later; cheaper than displacement |
| Decals | section 22 | done, stage 19 |
| Global illumination (Lumen-like radiance cache) | many bounces of light with no ray tracing | the cheap steps (screen-space GI, probes with irradiance in the DDGI style) in stage 27; the rest is a big job, stage 24, not before the Hardware profile |
| ReSTIR | picks the important lights among millions by resampling over space and time | later, only for the Hardware path tracer; the clustered grid covers the raster side |
| Spectral rendering | light as wavelengths, not as RGB | an option of the path tracer in stage 21 (it is what makes a real prism and the colors of gems right) |
| Nanite (virtual geometry) | clusters of triangles with their own LOD, drawn by compute | not planned; the first step is meshlets, LODs by hand, then frustum culling (stage 13) |
| Mesh shaders | the GPU decides which triangles to draw before the rasterizer | not in WebGPU; not planned |
| 3D Gaussian splatting | a scene made of millions of translucent colored ellipsoids from photos | feasible (we would only draw ready files; making them needs training, which is not ours): a compute sort plus a splat pass, an asset type `.zenithsplat`; later, as an addition |

### Decided not to do

- **Effects that only spoil the picture**: film grain, halation, chromatic
  aberration, lens dirt, veiling glare. Not planned. (The vignette stays: it
  gives the picture a mood.)
- **Anything that needs a neural network** (DLSS and its relatives, ray
  reconstruction, NeRF, neural texture compression): training and data are
  out of reach, and the vendors' versions are not reachable from `wgpu`.

### Added back, and the big ones for later

- **Vignette**: a node of stage 14.1 (a darkening toward the corners, with a
  radius, a softness and a color).
- **Denoiser**: classic and not neural, in stage 21 with the path tracer (an
  a-trous filter guided by the normal, the depth and the albedo, plus a
  temporal part like SVGF). The ray traced shadows and reflections use the
  same node.

### ReSTIR (later, with the Hardware profile)

Resampled importance sampling of lights: every pixel keeps a small
"reservoir" with one chosen light and its weight, offers a few random lights
to it, then mixes it with the reservoirs of the neighbors (space) and of the
pixel in the last frame (time), and casts a shadow ray only to the survivor.
Many lights cost about as much as a few.

Where it is useful here:
- the Hardware path tracer and the ray traced shadows (stage 21) in a scene
  with many small lights: lamps along a street, neon signs, a city at night,
  emissive meshes as lights (a screen, lava, a fire made of many sparks);
- direct light from **emissive triangles**, which the raster path cannot
  treat as lights at all;
- later the same idea for indirect light (ReSTIR GI), as the way to make
  the path tracer usable in real time.
It needs per-pixel history (the frame buffers with history of stage 13), the
G-buffer (normal, depth, velocity) and a denoiser behind it. The raster path
does not need it: the clustered light grid is the answer there.

### Nanite-like virtual geometry (possible, later)

Clusters of about 128 triangles in a hierarchy of levels of detail, a compute
pass that chooses for every frame the clusters whose size on the screen is
about a pixel, a culling pass (frustum and occlusion with the depth of the
last frame), and a visibility buffer (`entity_id` plus the triangle id) so
the material is shaded once per pixel. Small triangles are drawn by a
compute rasterizer, the big ones by the hardware. It is done in **several
passes of work**, each one useful alone:
1. meshlets (clusters) in the model asset, frustum culling per cluster;
2. the hierarchy of levels of detail built at import (a cluster group is
   merged and simplified, with the error kept);
3. choosing clusters by error on the GPU, and the visibility buffer;
4. occlusion culling with the hierarchical depth;
5. the compute rasterizer for tiny triangles, and streaming of clusters.
It needs compute, indirect drawing and storage buffers (WebGPU has them);
no mesh shaders. After stage 23.

### Lumen-like global illumination (possible, later)

Light that bounces between surfaces in real time, with no baked lightmaps. Also
in steps, each one useful alone and each a node of the graph:
1. **Screen-space GI**: bounces from what is on the screen (cheap, needs the
   thin G-buffer and the history).
2. **Probes with irradiance** (DDGI): a grid of light probes in the world that
   are updated a few per frame (ray traced in the Hardware profile, from a
   simple scene copy in the Software one), sampled by the shading.
3. **A surface cache**: cards, a small lit picture of each mesh from a few
   sides, which is what the rays read instead of the full material.
4. **A world radiance cache** that the screen probes read, plus a distance
   field of the scene (or the hardware rays) for the tracing, and a temporal
   filter.
5. **Reflections** from the same cache, so metals and wet floors are lit by
   the room, not only by the sky.
It is the biggest piece of the list and sits after the Hardware profile
(stage 21) and the denoiser; steps 1 and 2 came earlier, as stage 27 (done).

### Culling (stage 13)

Not drawing what cannot be seen. Today every model is drawn and only the GPU
clips it. The kinds, in the order they pay off:

| Kind | What it removes | How |
| --- | --- | --- |
| Back-face culling | triangles that face away | the pipeline state (`cull_mode`); done for single-sided materials |
| **Frustum culling** | models outside the view | a bounding box (`GpuMesh::bounds`, the transform) against the six planes; on the CPU first, in compute later. **Done on the CPU** (`prepare::culling`): `ViewDrawLists` has `seen_opaque` and `seen_transparent` next to the full lists; `zenith.input_meshes` has a `culling` parameter (`none` or `frustum`), the built-in graphs use `frustum` for the camera passes and a separate `none` node for the shadow pass |
| Distance culling | models too far or too small on the screen | **Done on the CPU**: the settings `cull_distance` (meters) and `cull_min_size` (the share of the height of the view), applied to the lists the camera passes get; a fade and a size per model are later |
| **Occlusion culling** | models hidden behind others | **Done on the GPU** (`zenith.occlusion_cull`): the depth of the last frame as a pyramid (hierarchical Z, built by `zenith.resolve`), the sphere of each opaque model is tested against it in compute, the result decides the indirect draws. A frame late: a model that comes out from behind another is drawn one frame after. **Models that blend** go through a second node (`ordered: true`) with the same pyramid: they keep their far-to-near order (a hidden one is zeroed in place, not packed out), and they are never written to the depth, so they hide nothing |
| **Shadow culling** | casters outside the box of the light | **Done on the CPU** (`zenith.shadow`): the sphere of each caster against the frustum of the light matrix, never the camera (a caster behind the camera still shades what is seen). Per cascade and per shadow light when those exist |
| Light culling | lights that touch nothing | already in the clustered grid |
| Portals / PVS | rooms that cannot be seen | for indoor levels only; not planned |
| Cluster culling | parts of a model | with the virtual geometry above |

It is stage 13 work: frustum culling first (simple and the biggest win),
then the depth pyramid and occlusion culling, which share their work with the
virtual geometry.

## 24. PBR

### The material, as it is

*Done in pieces; a line is added with each.*

- **The model** (`Zenith/brdf`): GGX, height-correlated Smith, Schlick; the matte
  part is Lambert less what the highlight took, and the light that bounces
  between the facets again is added, so a white surface that swallows nothing
  gives back all it gets at every roughness (tested under a sky of one color).
  The highlight of a light is widened where the normal changes within a pixel,
  so bumps far away do not sparkle; the reflection of the sky is not.
- **The maps** (`Zenith/surface`): base color, normal (with a scale), ORM
  (occlusion in red, roughness in green, metallic in blue: the layout of glTF),
  emissive (with an intensity). `ior` and `specular` say how much a surface that
  is no metal mirrors. The slot says if a picture is sRGB, not the texture: one
  imported as the wrong kind is read right too.
- **Maps of numbers in one texture**: `ops::import_orm` packs separate pictures
  (occlusion, roughness, metallic; each may be missing, then it is white) into
  one. The importers do it on their own: a glTF whose occlusion is in another
  picture than its roughness, an `.mtl` with `map_Pr` and `map_Pm`.
- **How a picture is read** is a setting of the texture (`TextureImport`:
  `usage`, `mipmaps`, `filter`, `wrap`, `flip_green` for a normal map made for
  Direct3D, `compress`). A compressed normal map has no blue: a shader of a project
  that reads one makes z of x and y (`slope_of` in `Zenith/surface`). It is guessed from the last word of the file name (`wall_roughness`
  is data, `rough_wall_color` is a color), taken from the sampler of a glTF, and
  changed with `ops::set_texture_settings`, which keeps the id. How sharp it
  stays at a shallow angle is not of the texture but of the renderer: the
  setting `anisotropic_filtering`.
- **What a material does not use costs nothing**: the shader is compiled with
  the parts it uses (WESL conditions, `cache::materials::features`), and the bind
  group is the same for all, with textures of one pixel in the empty slots.
- **How the textures lie** (`uv`): scale, rotation in degrees, offset, in the
  order of `KHR_texture_transform`, which the glTF import reads (a material has
  one for all its textures; if a glTF has several, the first counts and there is
  a warning). It is applied in the vertex shader by one function
  (`placed_uv`), so the holes of a masked material are the same in the pre-pass,
  the shadow and the picture.
- **`triplanar`**: the textures laid on from three sides by the place in space
  (`space`: `world` goes on from one thing to the next, `object` moves with the
  thing), `tiles` a meter, `sharpness` of the borders. A side seen at a steep
  angle is not read. The world is counted in steps of 1024 m from the camera, so
  it is as sharp 1000 km away, and `tiles` goes in steps of 1/1024 for that. The
  alpha of the texture cuts no holes here, only `base_color` does.
- **`parallax`**: depth from a map of heights (white is the surface). The shader
  goes down the ray of the eye in steps (`steps` at a flat angle, a quarter of
  them from the front), finds the crossing between the last two, and reads every
  texture there. `depth` is in sides of the picture, and the wall gets flat at
  `distance` meters, where nothing is marched. The mesh stays flat: its outline,
  its shadows and the depth that other passes see do not change, and holes of a
  masked material stay where they are. Not together with `triplanar` (a warning).
- **`detail`**: a color (middle gray changes nothing) and a normal map that repeat
  `scale` times as often and are gone at `distance` meters. Bumps are read as
  slopes and added, so none hides the other.
- **`layer`**: a second surface (color, normal, ORM) where the red of the colors
  of the vertices says so, with a `sharpness`. It has the texture slots of the
  detail: a material with both has the layer, with a warning. This keeps a
  material at 8 textures of the 16 a shader may read (the scene has 5, and one more for a glass).
- **`vertex_colors`**: `multiply` tints the base color with them (the imports of
  glTF and `.obj` set it if the mesh has some), `unused` leaves them to the layer.
- **`clear_coat`** (`strength`, `roughness`): a varnish that mirrors like glass,
  on the normal of the mesh, so the bumps under it do not reach it. What it
  mirrors does not get to the paint. For the paint of a car, varnished wood.
- **`anisotropy`** (`strength`, `rotation`): the highlight is long one way, in
  degrees from the right of the textures; the scratches of a brushed metal go
  across it. The light of the lamps and the sun has the exact form (GGX with two
  roughnesses), the sky is looked at once with a bent normal. It works on the uv
  and on a `triplanar`.
- **`cloth`** (`color`, `roughness`): fibers that stand up and shine at the edges
  (the lobe of Estevez and Kulla). How much light they take from the surface under
  them is a fit to the sum of the lobe, less than 0.05 off; that holds from a
  roughness of 0.3, which is the least.
- The glTF import reads the three from `KHR_materials_clearcoat`,
  `KHR_materials_anisotropy` and `KHR_materials_sheen`: the numbers, not the
  textures (a warning says so). Where the `layer` covers the surface it has none
  of them. All of them keep the light: a white thing under a white sky is not to
  be seen, whatever its parts.
- **`transmission`** (`strength`, `thickness`, `attenuation_color`,
  `attenuation_distance`): light goes through. Such a material is drawn after the
  opaque things, from far to near with those that blend, and reads a copy of their
  picture (`zenith.scene_color`) where the ray bent by the `ior` comes out at the
  back; a rough one reads a blurry level, and a thick one takes its color over
  the way (Beer-Lambert). With a `thickness` of 0 it is a thin pane that bends
  nothing. The base color tints what comes through. The copy is made only while
  a glass is in sight, and a graph without the node blends it by alpha instead.
  The glass writes into its own copy of the depth, so of a bottle the near side
  is seen, and the passes after it see the depth without it. The glTF import reads
  the numbers of `KHR_materials_transmission` and `KHR_materials_volume`.
- **What a glass cannot do**: another glass, a blending thing or a sprite is not
  seen through it; what is out of the picture is not there (the edge of the
  picture is stretched); a thing just in front of it may be seen in it; it casts
  no shadow; it is not in the depth, so the depth of field, the fog, the motion
  blur and the ambient occlusion treat it as what is behind it.
- The roughness in the G-buffer of the pre-pass is the number of the material,
  not its map: the pre-pass reads no textures but for holes.
- **The tangents are those of the mesh** (from the glTF, or worked out from the
  uv), a `vec4` with the side of the third direction in `w`.
- **Flat stays flat**: a glTF without normals gets those of its faces, as the
  format says; an `.obj` without them is smoothed, as before; normals that are
  there are never touched.
- The back of a double-sided material is lit from its own side.
- **What hides the sky**: the occlusion map, and the ambient occlusion of the
  picture if the graph has it: link the `normal` and the `depth` of the pre-pass
  to `zenith.ao` and its `ao` to `zenith.opaque`. The smaller of the two takes
  the light of the sky away, from the matte part as it is and from the
  reflections by the roughness and the angle (Lagarde); the lamps are left alone.
  A bump that leans so far that it would mirror what is under the surface gets
  darker (the horizon). The built-in graph has no `zenith.ao`, as before.

### What there was before

`standard.wesl` shaded with Lambert for the diffuse part and **Blinn-Phong**
for the highlight; the shininess is made from the roughness, and the Fresnel
term is a guess. `roughness` and `metallic` exist, but only as two numbers
per material, and they do the right thing only roughly: `metallic` takes the
diffuse away and colors the highlight, and that is all. The material has a
base color (and its texture) and a normal map; it has no texture for
roughness and metallic, no occlusion, no emissive. The sky gives the ambient
light as a blurry look at the picture (a high mip level), which is not
prefiltered, and the picture of a sky is imported without mips, so the
ambient light is sharp. The vertices already carry the tangent and the
bitangent, and the shader still takes the frame of the normal map from
derivatives.

So the engine has the *parameters* of PBR and none of its *model*: plastic and
metal look different, but not right, and a rough surface does not look like
a rough one.

### Stage 16: the model (small to medium)

1. **The BRDF**: GGX distribution, height-correlated Smith visibility,
   Schlick Fresnel with `F0 = mix(0.04, base_color, metallic)`; the diffuse
   part is Lambert, scaled by `(1 - F)` and `(1 - metallic)` so that the
   energy is kept. One function used by the directional lights and the point
   lights (and later by the clustered lights and the spot lights).
2. **Material fields and textures** (the format is changed, the version of
   `MaterialData` goes up, and old files still read): `metallic_roughness`
   texture (glTF layout: roughness in G, metallic in B), `occlusion` texture
   (R, often in the same picture), `emissive` color and texture and an
   intensity, `normal_scale`, `occlusion_strength`. The importer of glTF fills
   them. `roughness` and `metallic` stay as multipliers.
3. **Image based lighting (split sum)**:
   - **Prefiltered specular**: the environment picture is filtered by GGX
     into the mips of a texture, a level per roughness. It is made by a render
     pass (the compute passes come with stage 13, earlier, so a compute pass may do it), once
     when the sky is loaded.
   - **Diffuse irradiance** as 9 spherical harmonics coefficients, computed on
     the CPU when the sky is loaded (the picture is small enough) and put into
     the scene uniform.
   - **BRDF lookup** (a 2D table of the scale and the bias of the Fresnel by
     roughness and view angle): made once by a render pass at the start (or the
     analytic approximation of Karis first).
   - **Specular occlusion** from the occlusion map and the SSAO buffer (stage 14.4) and a horizon fade, so a
     reflection does not show through a crevice.
4. **Tangents from the vertices** (the frame of the mesh) in place of the
   derivatives, so a normal map does not change with the size of the triangle.
5. The sky node and the environment data carry the prefiltered picture and the
   coefficients; the sky is drawn from the original picture.

The cost is mostly one shader rewrite, a bigger material, and two small
render passes at load. It is a few hundred lines and needs no new part of the
graph. The risk is in the details (a table that is a little off makes metal
too dark or too bright), so the check is a **row of spheres**, the usual test:
roughness from 0 to 1 along a row, a dielectric row and a metal row, under a
sky and a sun, compared with the same test in other renderers.

### Stage 17: detail from textures (medium)

- **Slots and import**: every texture slot of a material says how its picture
  is read (sRGB for a color, linear for data), and the importer can **pack**
  channels: separate roughness, metallic and occlusion pictures become one
  texture (ORM), as the engines do, to save samples and memory.
- **UV transform** per material (scale, offset, rotation), so one texture can
  tile a floor, and **detail maps**: a second albedo/normal at a higher
  frequency that fades in near the camera, so a floor has detail up close and
  does not look like a repeated tile far away. A **triplanar** option for
  terrain and rocks with no UV.
- **Height**: a height map for **parallax occlusion mapping** (a short ray
  march in the height map, a few steps, with a distance fade): a wall of
  bricks has depth when looked at from the side. Real displacement needs
  tessellation and is later.
- **Vertex colors** as a multiplier and as a mask between two materials.
- **Extra layers**, each with a few parameters and a few lines of shader:
  **clear coat** (a second thin specular lobe: car paint, varnished wood),
  **anisotropy** (brushed metal, hair), **sheen** (cloth), **transmission and
  thickness** (glass; the refraction itself comes with the post-processing
  stage), and the glTF extensions that carry them (`KHR_materials_*`).
- A material editor panel: sliders and texture slots, a preview sphere.

### The sample scene (a floor, a wall and a sun)

The scene that gave the Hazel demo its look is made of a few things, and we
will have them in this order:
1. PBR with image based lighting (stage 16): the floor and the wall stop
   looking like painted plastic, the sky lights them and reflects in them.
2. A tiling floor and a brick wall with a normal map, a roughness map and a
   height map (stage 17).
3. A sun with **shadows** (stage 18, cascades and soft edges): without them
   the scene is flat.
4. HDR sky and the tone mapping (the first we have) and **bloom** (stage 14.2).
5. The atmosphere for the sunset (stage 19, done), optional.

What it will look like with 1 and 2 only: a convincing lit floor and wall with
a sky reflecting in the glossy parts and a sun with a hard single-map shadow
(the one we have now); with 3 it starts to look like the demos of other
engines; with 4 it has the glow and the contrast. "Walking in it" is not the
renderer: it needs a character, input and collision, which belong to the
game side (scripting and physics) and are not in this plan; a camera that
walks (no collision) is enough for the demo.

It is the project `Sandbox/House` (stage 33): a room with a wooden floor,
plastered walls, furniture, metal, cloth and glass, and a yard with bricks,
cobblestones and a street lamp, under an HDR sky. The assets are CC0, from Poly
Haven, with 2K textures; the authors are in `CREDITS.md` of the project. The
Workshop opens it first. There is no character yet: the
engine can move one since stage 28, the asset is still to be chosen.

`tests/house.rs` checks that nothing it names is missing, and takes the pictures
from its three cameras (`Camera Room`, `Camera Table`, `Camera Yard`). They are
kept in [pictures/house](pictures/house), with the number of the stage in the
name: `33-room.png` is how it looked when it was made.

What the scene showed at once:

- *Repaired with it.* The state of a pass was thrown out every frame by the
  state of its own `Steps`, so the textures of the post-processing were made
  anew each frame, and a smooth refocusing never went on. A host without a
  window let the frames pile up in the memory of the GPU. The history of TAA
  took in the bloom after it, and its jitter began anew every frame, so it did
  not smooth the edges at all. Loading a world took away what the editor needs
  (picking, the outline, the gizmos).
- *The light of the room was wrong.* The whole sky lit it, through the
  ceiling, as nothing covered the light of the environment. Repaired by stages 26
  and 27: `docs/pictures/house` has the pictures of both.
- *Textures took 1.4 GiB* of the memory of the GPU: 2K without compression is
  21 MiB each. Stage 25.2 made that 361 MiB.
- *A model has one material*, so the furniture is split into a model for each.
- *The Viewport of the editor* drew with the graph of the editor, without the
  AO, the bloom and the TAA of the scene's own graph. That graph has them now, with
  the bounced light and the reflections; the grid, the gizmos and the frame are
  drawn after them. The fog, the exposure and the grading of the scene's graph are
  still not in it.

## 25. The camera: the sky, the color and the depth of field

Today a camera has a projection, a clear mode and an optional `Environment`
(a picture for the sky). With no `Environment` a 3D camera draws the default
sky (a gradient, made by `zenith.sky` from a small built-in texture); a 2D
(orthographic) camera keeps the color it is cleared to. This section is what
the camera should have besides.

### The sky of a camera **[decided]**

One setting, `sky`, with three kinds:

| Kind | What it is |
| --- | --- |
| Solid color | one color (a flat background, also for a 2D camera); the ambient light comes from the `AmbientLight` as now |
| Skymap | an equirectangular picture (as `Environment` today), with an intensity and a rotation |
| Default sky | the gradient of today, with the colors of the zenith, the horizon and the ground as parameters |

The sky and the lighting from it are separate choices: a solid color
background can still light the scene with a skymap (a switch, "lighting from
the skymap, background a color"), which is what the editors of other engines
do.

### The color of the picture **[decided]**

Camera settings that change the picture, all optional with a neutral default:

- **Temperature and tint** (white balance): the color temperature in kelvin
  (6500 K is neutral) and a green-magenta tint. Done in the tone mapping
  step, before the curve, so one setting works with every tone mapper.
- **Exposure:** manual in EV (today `exposure`) or automatic (stage 14.1), with
  the compensation.
- **Contrast, saturation, gain** (a small grading; the full grading with a
  lookup table is stage 14.5).

### Depth of field (stage 15) **[done]**

Depth of field blurs **both**: what is in front of the focus plane (the near
field, the foreground) and what is behind it (the far field, the background).
Only the plane of focus and a band around it are sharp. People often think of
the blurred background only, but a foreground branch in front of a face blurs
too, and the engine does both.

The settings are on the **camera** (a `DepthOfField` part of the camera, off
by default):

- **Focus distance** in meters, or **focus on an entity** (a target the
  camera keeps in focus), or the center of the screen (the focus moves there
  over a moment, `focus_speed` of the node). The entity is found by its `Name`:
  a saved world cannot refer to an entity from inside a component yet.
- **Aperture** (f-stop; a smaller number is a stronger blur) and **focal
  length**, or one number in the camera's "physical" mode. A plain mode with
  the two distances (where the blur starts and where it is full) for those who
  do not know the optics.
- **Max blur radius** in pixels and a **quality** (samples) to bound the cost.
- **Bokeh shape**: a circle, or a polygon with a corner for each of the
  `blades`.

How: a circle of confusion per pixel from the depth and these settings
(the formula of a thin lens), then a gather blur in half resolution, the near
field and the far field apart so that a sharp object in focus does not bleed
into the blurred background and a blurred foreground still covers the sharp
thing behind it; then a composite. It is a node (`zenith.depth_of_field`) with
the camera settings as its input, after the opaque and transparent passes and
before bloom and the tone mapping. It needs the depth and the color. It is in
the built-in graph and does nothing for a camera without the settings. The
graph of the editor does not have it: its own camera has no lens, and the grid
and the gizmos would blur too.

What it does not do: a thing without depth (glass, a sprite that blends) is
blurred like the thing behind it, and what is hidden behind a blurred thing in
front is guessed from what is around it. The corners of the `blades` are a
little soft in a small blur, as it is worked out at half the size; a polygon takes
twice the samples of a circle to keep them. At 1920 x 1080 the whole blur takes
0.87 ms (medium) and 1.81 ms (high) with a circle, 1.46 and 3.00 ms with six
blades on an RTX 3050 Ti Laptop; on the Intel UHD beside it 8.0, 12.1, 12.1 and
21.0 ms. The "focus plane" in the Viewport when
the camera is selected is the editor's part and is not there yet. Check: see
stage 15.

## 26. Large worlds: objects that do not shake

The renderer works in `f32` (the GPU has no useful `f64`), while `Transform`
and the physics keep `f64`. An `f32` has 24 bits of precision: at 10 km from
the origin the step is about 1 mm, at 1000 km about 6 cm, so anything that goes
to the GPU as a world position shakes. The rule of the plan (section 3,
"Precision") already says how it is solved: positions stay `f64` on the CPU,
and the GPU only ever sees numbers relative to the camera. What is done today:
the model matrix is made in `f64` and the camera position is taken off before
the cast to `f32` (`InstanceData::model_matrix`), and the view matrix has only
the rotation. This section lists what is still open, so nothing shakes.

### Where the shaking comes from, and what to do

| Source | What happens | The fix |
| --- | --- | --- |
| Parents and children | a world matrix multiplied in `f32` loses the position | compose the hierarchy in `f64` (the world matrix of an entity is `DMat4`), subtract the camera, then cast; this is the job of the extract step, not the shaders |
| Big meshes | the vertices of a terrain or a ship 10 km long are `f32` in model space, far from the model's own origin | a big mesh is cut into parts with the origin in the middle of each, and each part is drawn with a matrix made in `f64` (done, `assets/import/split.rs`) |
| The previous matrix (motion blur, TAA, occlusion) | `prev_model` is made with the camera of that frame; if it is mixed with the current camera in `f32`, a still object seems to move | keep the previous camera position in `f64`, express `prev_model` relative to the previous camera, and give the shader the `f64` difference of the two cameras (the occlusion pass already does this: `delta`) |
| Shadow maps | the box of the light is centered on the camera, so the texels slide over the world when the camera moves, and the edges of shadows swim | snap the center of the box (or of each cascade) to a whole texel of the map, in `f64` world space, then make the relative matrix |
| Fixed-step physics | the transform changes 50 times a second and the picture 144: the object steps | keep the transform of the last two ticks and interpolate between them (in `f64`) at render time; the render schedule reads the interpolated one |
| Things attached to the camera (a weapon, a HUD in 3D) | their world position carries the shaking of the camera | draw them in view space (the camera is the origin), not in world space |
| Sprites, lines, gizmos, the grid of the editor | any pass with its own position math can break the rule | every pass takes positions relative to the camera, `f64` to `f32` at one place (`prepare`); a check in the review of new passes |
| The sky and atmosphere | the height above a planet is meaningless as `f32` | the camera height and the planet center are `f64` on the CPU, the uniform has the already reduced numbers |
| Depth | far surfaces z-fight | reversed-Z with an infinite far plane (stage 12a, done) |
| Camera jitter of TAA | a deliberate sub-pixel shift, not a bug, but it must not be mixed with the camera position | it goes into the projection matrix only |

### What is done

- The boxes of the cascades snap to whole texels in `f64`
  (`prepare/cascades.rs`).
- The place of a child is put together from its parents in `f64`
  (`places.rs`, `Places`). A thing that hangs on the camera needs no drawing in
  view space for this: its place minus that of the camera is exact to about
  10^-8 m at 10^7 m.
- `DrawLists` keeps where every model stood the frame before in `f64`, and
  `prev_model` is relative to the camera of that frame.
- `PreviousTransform` and `TickAlpha` draw a thing between two ticks. The
  physics does not write them yet (Gleb's side).
- A model with a vertex more than 4096 m from its origin is cut into parts of
  2048 m when it is loaded (`assets/import/split.rs`). It stays one asset and
  one entity; each part is culled, sorted and drawn by itself, so a large
  terrain also loses what the camera does not see. The parts overlap by 6 cm:
  two matrices round differently, and edges that only touch let the background
  through. On a material that blends the overlap is a thin line.

Tests: `tests/large_worlds.rs`, `tests/ecs.rs`, `tests/gbuffer.rs`.

### Floating origin (a later option)

Camera-relative rendering is enough for the drawing. The physics, audio and
scripts still compute in `f64` around the world origin, which is good to about
10^12 m, far more than a game needs. If a project needs more (a solar system),
the engine can shift the origin: when the camera is farther than a set
distance, every `f64` position is moved by a whole number of cells, with the
physics told about it. This is not planned for the first version.

### Stage

13a. **No shaking in large worlds.** The list above, in this order: the shadow
box snapped to texels, the `f64` hierarchy in extract, `prev_model` and the
camera delta in `f64` for the passes that read the previous frame, transform
interpolation between physics ticks (with the scripting and physics side, made
by Gleb), view-space drawing for things attached to the camera, and a warning
for meshes that are too big. Check (tests with a headless picture): an object
at 10^7 m from the origin, with the camera moving 1 mm a frame, changes the
picture smoothly and the same way as at the origin (the difference between
the two pictures is below one level of the 8-bit color); the edge of a shadow
does not move by more than a texel when the camera moves by less than a texel;
a still object far from the origin has zero velocity in the G-buffer; a child
of a child at 10^6 m does not drift from its parent.
