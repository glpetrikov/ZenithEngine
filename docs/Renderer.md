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
- **Passes.** `input_meshes`, `input_sprites`, `shadow`, `opaque`, `sky`,
  `transparent`, `sprites`, `tonemap` (ACES or Reinhard, with `exposure`),
  `output`, and the editor passes `editor.grid`, `editor.gizmos`,
  `editor.outline`. HDR scene color is `Rgba16Float`.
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

## Next (by the plan's stages)

13 PBR model, 14 PBR detail, 14a depth of field (early), 15 line rendering and
debug views, 16 editor panels, 16a editor camera copies the main camera,
17 scriptable passes, 18 clustered forward, 19 shadows and ambient,
20 post-processing (SSAO, fog, bloom, vignette, auto exposure, anti-aliasing,
tone mappers including AgX, LUT grading), 21 atmosphere, volumetrics, decals,
22 Software/Hardware graphs, 24 the big ones.

## Rules for the graph

- Only what really flows between passes is a link: textures and the data of the
  input nodes for meshes and sprites.
- A new global input (the camera, the lights, the environment, a time) is a
  frame provider, not a wire into every pass.
- A parameter that is a size is a power of two; a range is clamped by
  `ParamDesc::clamp`, in the engine, not only in an editor.
