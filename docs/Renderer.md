# Renderer: where it stands

A short overview of `crates/zenith-renderer`. The full design and the stages
are in [renderer-plan.md](renderer-plan.md); this file is what is true now and
where the work goes next.

## The goal

Look like Unity HDRP and Unreal: beauty first, aimed at PC and consoles (no
mobile, WebGPU later). That means physical light units and exposure, a physical
sky, volumetric fog and clouds, area lights and contact shadows, subsurface and
layered materials, decals, a physical camera with depth of field (near and far
fields), custom passes, and in the end ray tracing and Nanite/Lumen-like
techniques. The renderer is also used for animation, so a cinematic look
(depth of field, a film tone mapper, bloom from true HDR, manual exposure, a
final grade) is part of the plan.

## What exists

- **Render graph.** `GraphDesc` (JSON) is compiled to a `CompiledGraph`: checks,
  texture versions, a stable order, shared physical textures. Passes are
  registered in a `PassRegistry` with their slots and parameters.
- **Shadows of the sun (stage 18).** `shadow` draws one to four cascades of the
  first directional light with `shadows` into one map. The cascades are fitted
  to spheres around the slices of the view and moved by whole texels in `f64`
  world space, so the edges do not crawl. Params: `size` (4096 in the built-in
  graph), `distance`, `cascades`, `split`, `blend`, `filter` (hard, soft,
  contact_hardening), `samples`, `softness`, `sun_angle`, `bias`,
  `normal_bias`, `caster_distance`. `Zenith/shadows` has the functions that
  read a map.
- **Shadows of the point and spot lights (stage 18).** `PointLight` and
  `SpotLight` have a `Shadows` field (off by default). `light_shadows` draws
  their maps into one atlas: one square for a spot light, six for a point
  light, the nearest lights first while there is room; a light that does not
  fit shines without a shadow. Params: `size`, `spot_size`, `point_size`,
  `filter` (hard, soft), `samples`, `softness`, `near`, `bias`, `normal_bias`.
- **Light of the sky (stage 18).** `environment_light` turns the picture of the
  sky (or the default sky) into spherical harmonics for matte surfaces and a
  picture blurred for each roughness (GGX) for reflections, once and again when
  the sky changes. The Fresnel term is the fit of Karis, not a table. With the
  node the flat ambient light of `input_lights` is left out unless
  `flat_ambient` is on. Params: `diffuse`, `specular`, `max_brightness`,
  `flat_ambient`.
- **Light in units (stage 29).** The sun is in lux (`Illuminance`: 100 000 at noon, 400
  at sunrise), a lamp in lumens or candelas (`Intensity` and `Unit`: a bulb of 60 W has
  800 lm), what glows in nits (`emissive_intensity`: a screen has 300). 1 in the picture
  of a sky is white on a sunny day (39 322 nits), times the `Intensity` of the
  `Environment`. The light falls off with the square of the distance. Worlds and
  materials saved before are converted when they are read and look the same.
  The pictures of the graph hold 1.0 for those 39 322 nits (`units.rs`), so half
  floats are enough for the sun; in the dark they get coarse (0.1 nit has about 40
  steps, 0.01 only 4): a scene lit by nothing but the moon shows bands.
- **Exposure (stage 29).** In EV100, like on a camera: 15 is a sunny day, 8 a room with
  lamps, 3 a street at night. `auto_exposure` measures it between `min_ev100` and
  `max_ev100` (the same number in both sets it by hand). A world without any light and
  without an `Environment` is not measured: a 2D game keeps its colors.
  `local_exposure` gives each part of the picture its own, so the window and the corner by
  the lamp are both seen: `highlights` and `shadows` are the contrast that is left over
  and under middle gray (1 changes nothing), `detail`, `blend`. What comes out of it is
  exposed, so bloom, grading and lines go after it, and `tonemap` gets no `exposure`.
  Both nodes are in the built-in graph and in that of the editor. A graph without them
  is exposed by the `ev100` of `tonemap`.
- **The size of a lamp.** A point or a spot light is a ball of the radius `light_size` of
  `light_shadows` for its shadows, and a bulb of 3 cm for its highlight, which is as large
  and as bright as such a bulb gives: a pane a hand away from it shows a lamp and not a
  blinding dot. A strong lamp in a lantern is still far over white in the panes at dusk:
  an `ior` of 1.1 in the glass makes it mirror 17 times less than one of 1.5.
- **A lamp and its bulb.** What glows within 0.3 m of a lamp lights nothing by itself in the
  bounced light: the lamp does that already. A thing that glows with no lamp in it
  lights the room as before.
- **Area lights (stage 29).** `AreaLight` is a `Rectangle`, a `Disc` or a `Tube`:
  `Shape`, `Intensity` in lumens or nits (`Unit`), `Range`, `TwoSided`, `Shadows`,
  `Volumetric`. It shines along -Z, a tube to all sides. Its highlights have its shape
  (linearly transformed cosines; `examples/fit_ltc.rs` makes the table). Its shadow is
  that of a round lamp of its size in its middle, six maps like a point light; in the
  fog, in the bounced light and on cloth fibers it counts as a lamp in its
  middle as well. The light itself is not seen: put a model that glows there.
- **Bounced light (stage 27).** `light_probes` keeps three grids of probes around the
  camera and fills a few of them per frame by rays through a coarse copy of the
  scene; its `light_field` is read by `bounced_light`, which gives the light of the
  room for each pixel to `opaque` and `transparent`. `last_frame` hands the picture
  of the last frame (kept by `resolve`) to the passes that need it. A room is lit
  by its lamps and windows and not by the sky through its ceiling.
- **Reflections (stage 26).** Put a `ReflectionProbe` in the middle of a room with a
  box of its size: `reflections` takes what a surface mirrors from the screen, then
  from the picture of the probe, then from the sky. Params: `intensity` (0 sends no
  rays), `distance`, `steps`, `thickness`, `max_roughness`, `max_brightness`,
  `half_size`, `probes`. A changed room is photographed again when `Refresh` gets
  another number. The views of a probe are drawn by `probe_graph.json`. What light
  goes through looks at the probes itself (not at the screen), with no link in the graph.
- **Lens flare (stage 42).** `lens_flare` draws what the sun does between the lenses. Put
  it after `bloom`, with `depth` linked; after `local_exposure` link `exposure` as well.
  Params: `intensity` (0 is off), `size`, `fade` (how softly it goes out behind an edge),
  `clouds` (0 to 1), `dirt` (0 is a clean lens), `dirt_size` (how far from the sun it is
  lit), `dirt_picture` (an image asset; empty is the dirt of the engine) and `elements`,
  the list the flare is made of. Without it there is a standard one. The editor does not
  edit lists yet: write it in the file of the graph.

  ```json
  "elements": [
    { "type": "spot", "size": 0.5, "softness": 0.6, "color": [1, 0.7, 0.4, 1], "brightness": 8 },
    { "type": "polygon", "place": 1.3, "size": 0.05, "sides": 6, "softness": 0.4 }
  ]
  ```

  | Field | What it is |
  | --- | --- |
  | `type` | `polygon`, `circle`, `spot` (no edge), `ring`, `streak`, `picture` |
  | `place` | on the line: 0 the sun, 1 the middle of the picture, 2 across from the sun |
  | `aside` | how far beside the line |
  | `size` | the radius (of a streak half of its length), as a share of the height |
  | `color`, `brightness` | 1 is white paper in the light of the sun |
  | `softness` | 0 to 1, how much of it is a soft edge |
  | `sides`, `rotation` | of a polygon; the rotation in degrees, of anything but a ring |
  | `hollow` | 0 to 1, how much darker the middle of a polygon or a circle is |
  | `width` | how thick a ring or a streak is, as a share of its size |
  | `picture` | the path of an image asset; its bright parts give light |

  It goes out behind walls and at the edge of the picture by itself. For clouds, fog and
  glass put in two `sun_probe`: one that reads the `color` of `sky`, linked to `sun_in_sky`,
  and one after the fog (or `resolved_color` of `resolve`), linked to `sun_seen`. With
  `sun_in_sky` a sky with no sun drawn in it has no flare. Only the sun has it (the
  directional light that casts the shadow, or the first): for lamps there are the ghosts of
  `bloom` (`flare_intensity`, off by default). It is in no built-in graph; the house has it.
- **The shadow of glass (stage 42).** `shadow` in the `transmission` of a material, 0 to
  1, says how dark it is: 0 (the default) for a pane, 1 for a ball or a bottle, whose
  shadow is dark but for a light spot where the surface faces the light. It needs a
  `zenith.input_meshes` with the phase `transparent` linked to `glass` of `shadow` and
  `light_shadows`. The spot is no brighter than the light beside the shadow, and the
  shadow has no color (stage 34.1).
- **Volumetric fog (stage 19).** `volumetric_fog` lights a fog of cells with the sun,
  the lamps and the bounced light, with their shadows: shafts through a window, a
  cone under a lamp. `Volumetric` of a light says how strong it is in it. Params:
  `color`, `density`, `height_falloff`, `base_height`, `anisotropy`, `distance`,
  `ambient`, `sky_fog`, `sky_distance`, `cell_pixels`, `slices`, `memory`. It takes
  the place of `fog`.
- **Atmosphere (stage 19).** `atmosphere` makes a sky from the directional light:
  turn it down and there is a sunset. Link it to `sky`, to `environment_light` and to
  `aerial_perspective` (the haze before what is far away; between `resolve` and what
  follows). There it takes the place of the picture of the `Environment`; in a view
  with no directional light nothing changes. Params: `rayleigh`, `mie`,
  `mie_anisotropy`, `ozone`, `ground`, `sea_level`, `planet_radius`, `height`,
  `sun_size`, `sun_brightness`, `intensity`, `dim_sun`. It is in no built-in graph.
- **Decals (stage 19).** A `Decal` throws a material along -Z of its entity onto what
  stands in its box: dirt, cracks, puddles. `decals` writes them down after the
  pre-pass and `opaque` mixes them into its surfaces before the light, so they fit
  every material; linked to `reflections` a wet spot mirrors. Fields: `Material`,
  `Size`, `Opacity`, `Color`, `Normal`, `Gloss` (how much of each it covers),
  `FadeAngle`, `Order`, `DrawDistance`, `Lifetime`, `FadeOut`.
- **The graph of the editor** has the decals, the AO, the bloom, the TAA, the bounced light and
  the reflections as well; the grid and the gizmos come after the TAA and smooth
  their own edges.
- **Large worlds (stage 13a).** A `Transform` is relative to the parent
  (`ChildOf`), and the place of a child is put together from its parents in
  `f64` (`places.rs`); the position of the camera is taken off in `f64` too,
  and only then it becomes `f32`. The last frame is kept the same way, so a
  still thing has a velocity of exactly zero at any distance. What moves in
  ticks (physics) can have a `PreviousTransform`, written before each tick, and
  the resource `TickAlpha` (0 to 1) says how far between the two ticks the frame
  is. The importer warns about a mesh that reaches more than 4 km from its
  origin.
- **Passes.** `input_meshes`, `input_sprites`, `shadow`, `opaque`, `sky`,
  `scene_color` (a copy of the picture, sharp and blurred, that `transparent`
  reads for the materials with a `transmission`; it works only while one is in
  sight), `transparent` (what blends and what light goes through, from far to near by the
  middle of their bounds; `glass_layers`, 4: how many times a frame the copy may be made
  again, so that a lamp shade or another glass is seen through a pane. It is made only
  where such a thing is behind a glass), `sprites`, `tonemap` (`operator`: aces, reinhard, agx, neutral, none; `ev100`,
  `exposure`, `vignette`; reads the optional `exposure` data of `auto_exposure`, which
  takes the place of `ev100`),
  `bloom` (glow of bright light plus lens ghosts, halo and anamorphic streaks;
  params `threshold`, `knee`, `intensity`, `levels`, `radius`,
  `flare_intensity`, `ghosts`, `ghost_spacing`, `halo_width`, `ghost_strength`,
  `halo_strength`, `chromatic`, `streak_intensity`, `streak_length`),
  `ao` (GTAO from `depth` and `normal` of `resolve`; outputs `color` and the
  occlusion `ao`; params `radius`, `falloff`, `intensity`, `power`, `slices`,
  `steps`), `fog` (exponential height fog from `hdr` and `depth`; params
  `color`, `density`, `height_falloff`, `base_height`, `start_distance`,
  `max_opacity`, `sky_fog`, `sky_distance`),
  `color_grade` (HDR grading: `exposure`, `temperature`, `tint`, `contrast`,
  `saturation`, `gain`, `lift`, `gamma`, and a 3D lookup table: `lut` (asset
  path of a strip, imported as data), `lut_size`, `lut_strength`),
  `motion_blur` (reads the same `velocity` as `taa`, and `depth`; params
  `shutter`, `max_blur`, `samples`), `bokeh` (the blur of a lens from `depth`,
  lights become discs; params `focus_distance`, `focal_length`, `f_stop`,
  `sensor_width`, `max_radius`, `samples`, `blades`, `rotation`, `highlights`),
  `fxaa`, `smaa` and `taa` (anti-aliasing on the HDR picture: `hdr` in,
  `color` out; `taa` also reads `velocity` and `depth` of `resolve`, jitters the
  camera and keeps a history; params `feedback`, `sharpness`, `samples`,
  `jitter_scale`), `upscale` (in place of `taa`: the scene is drawn at the
  setting `render_scale` and put together at the full size; what comes after
  reads its `color` and `full_depth`; params `frames`, `sharpness`), `motion`
  (how the see-through things moved, for the input `motion` of `taa` and
  `upscale`: without it they leave trails), `auto_exposure` (histogram of the picture, eye adaptation; params
  `compensation` in EV, `min_ev100`, `max_ev100`, `speed_up`, `speed_down`, `low`,
  `high`),
  `output`, and the editor passes `editor.grid`, `editor.gizmos`,
  `editor.outline`. HDR scene color is `Rgba16Float`.
- **Clustered forward and culling (stage 13).** Compute passes and buffer
  slots in the graph; lights in storage buffers (point, spot and directional);
  `depth_prepass` (with the thin G-buffer `normal`, `velocity`, `entity_id` and `gloss`: the normal
  with its map and the roughness),
  `light_cull` (a 16 x 9 x 24 grid), `resolve` (MSAA 4x and the depth); the
  settings `msaa`, `render_scale`, `cull_distance`, `cull_min_size` and
  `occlusion_culling`; frustum and distance culling on the CPU, occlusion
  culling on the GPU from the depth of the last frame (`occlusion_cull`, with
  indirect draws, also for the models that blend, which keep their order and are
  never written to the depth); shadow casters are culled against the box of the
  light, not the camera; `resolve` also resolves `normal`, `velocity` and
  `entity_id` (the first sample of each, not a mean; `entity_id` is `Rg16Uint`).
  `RenderStats` says how many models a view has, how many are in view, how many
  the GPU drew, and how many casters the shadow map has.
- **Films (stage 36).** `zenith-cli film` and `crates/zenith-film` turn a world into
  PNG and EXR files with a clock of their own; see [Film.md](Film.md). The node `film` in
  front of the tone mapping makes a frame out of many pictures; a graph does not need
  it, the recorder puts it in. `Renderer::without_window` opens the GPU for a host that
  has none.
- **Picking.** `pick::PickRequest` and `pick::PickResult` resources and the node
  `zenith.pick` (in the editor graph, after `resolve`): the entity under a pixel of
  a view, read from `entity_id` without waiting for the GPU.
- **GPU timings.** Put `timing::GpuTimings` in the world and `averages()` gives the
  milliseconds of each node of the graphs (needs `TIMESTAMP_QUERY`); off otherwise.
- **Light grid debugging.** The node `zenith.light_heatmap` (in no graph; add it
  after `tonemap`, with `depth` from `resolve`) colors each pixel by the number of
  lights in its cell, and `LightGridStats` in the world gives the mean and the most
  over the cells that hold any.
- **Lines (stage 20).** The resource `DebugDraw`: lines, boxes, spheres, circles,
  arrows, frustums and grids in the world, with a width in pixels, hidden by
  things or seen through them (`Stroke::on_top`), for one frame or for some
  seconds (`Stroke::lasting`). The node `zenith.lines` (before `tonemap`) draws
  them and is skipped while there are none.
- **Debug views (stage 20).** The resource `DebugViews` says what a view shows in
  place of its picture: the depth, normals, roughness, velocity, a color for
  each entity, overdraw, the lights of a cell, the cascades, mip levels, a
  wireframe, or any texture output of its graph (`DebugShow::Slot`). The palette
  and the range are parameters of the node `zenith.debug_view`, which is put into a
  copy of the graph only while it is asked for.
- **Selection frame.** `pick::Outlined` (the entities to frame, written by the
  editor every frame) and the node `zenith.outline` after `tonemap` in the editor
  graph: an orange frame (`color`, `width`) outside the selected entities, seen
  through what is in front of them, weaker there (`hidden`); nothing is drawn
  without a selection. The host writes the scale of the screen into
  `targets::DisplayScale`. `editor.gizmos` draws over everything (`on_top`).
- **Frame context.** The camera, the lights and the environment are not wired
  between passes. Their input nodes are frame providers: every pass reads them
  by the name of the slot, a graph without them gets them with the default
  parameters, and they always run first. Old graphs that link them still load.
- **Default sky.** A 3D camera with no `Environment` gets a blue sky with a
  horizon and a grey ground; a 2D (orthographic) camera keeps its clear color.
- **Parameters.** Floats are written in their shortest form (`0.097`). An `Int`
  that is a size of a map is a power of two (`ParamDesc::power_of_two`), and
  `ParamDesc::clamp` moves any value to the nearest one.
- **Shaders.** WESL files marked `// zenith-shader: Name Version`. A copy in
  the project (`Assets/Shaders/Zenith/`) wins over the engine one and is never
  overwritten; newer engine versions are only reported.
- **Assets and cache.** Import of glTF, textures, materials; `GpuCache`.
- **Anisotropic filtering (stage 25.1).** The setting `anisotropic_filtering`, 1
  (off) to 16 (the default): a floor stays sharp to the horizon.
- **Compressed textures (stage 25.2).** BC7, BC5 for normal maps and BC6H for
  light, made by a compute shader when a texture is loaded: a quarter of the
  memory. The setting `texture_compression` and the field `compress` of a
  texture turn it off. A normal map has only red and green then: a shader makes the third.
- **Skeletal animation (stage 28).** A glTF comes in with its skins, morph targets
  and clips. The crate `zenith-animation` (on `ozz-animation-rs`) plays them: an
  `Animator` beside the `Model` names the clips, in layers that blend, add up or
  move a part of the body; root motion, events at a moment of a clip, and `Ik` for
  hands, feet and heads. What it makes is a `Pose`; anything else may write one.
  The renderer puts the vertices there in a compute pass (`skin.wesl`), so shadows
  and velocity are right. A host calls `register_components`, `install` and
  `add_systems` of `zenith_animation` (the runtime does).
- **A material for each part (stage 28).** `Model::new(mesh)` draws each part of a
  model with the material the import gave it (`builtin::OWN_MATERIALS`); a `Model`
  with any other material draws all of it with that one, as before. A `Materials`
  component changes some of the parts: a list by the number of the slot, which is
  the number of the mesh in the import settings (`mesh_materials`).
- **Levels of detail (stage 28).** Meshes named `Tree_LOD0`, `Tree_LOD1` in one file
  are levels of one thing; each view takes one by the size on the screen
  (`lod_sizes` in the import settings). One goes over into the other pixel by pixel in
  `RenderSettings::lod_fade` seconds (0.3; 0 changes at once).

## Next (by the plan's stages)

The order is: the depth convention, then the buffers, then the picture, then
the surface and the light, then the extras. Post-processing is early on purpose
(the picture gets better for every later stage), PBR is not urgent.

12a reversed-Z (inverted depth, against z-fighting; done), 13 clustered forward, the
buffers (also the thin G-buffer the effects read) and culling (done), 14
post-processing, in steps: 14.1 exposure and tone mapping, 14.2 bloom and lens
effects, 14.3 anti-aliasing, 14.4 SSAO and fog, 14.5 color grading, 14.6 motion
blur and physical bokeh, 14.7 outline and picking, 15 depth of field, 16 PBR
model, 17 PBR detail, 18 shadows and ambient light, 19 atmosphere, volumetric
fog and decals (done), 20 line rendering and debug views (done), 21 Software/Hardware graphs,
22 scriptable passes (after the scripting), 23 later, 24 the big
ones. What is missing next to HDRP is in the stages after them: 25 sharp and small
textures (done), 26 reflections (done), 27 bounced light without ray tracing (done), 28 skeletal
animation (on `ozz-animation-rs`, done but for a character in the sample scene), 29 area lights and physical units (done), 30 skin, hair and leaves, 31 an
upscaler (done), 32 volumes and loading, 33 the sample scene, 34 caustics, 35 effects
(particles on the GPU, wind), 36 frames into files (done). The number is not the
order: anisotropic filtering (25.1, done) and the sample scene come right after
17, and 21 and 24 last; see section 16 of the plan. The editor stages are in
[Editor.md](Editor.md).

## Rules for the graph

- Only what really flows between passes is a link: textures and the data of the
  input nodes for meshes and sprites.
- A new global input (the camera, the lights, the environment, a time) is a
  frame provider, not a wire into every pass.
- A parameter that is a size is a power of two; a range is clamped by
  `ParamDesc::clamp`, in the engine, not only in an editor.
