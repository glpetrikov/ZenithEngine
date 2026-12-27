// zenith-shader: Zenith/shadow 6
// The shadow pass: the depth of the meshes seen from the light. A solid mesh
// has no fragment stage (`vs_main`); one with holes cut by the alpha of its
// texture is drawn with `vs_masked` and `fs_masked`, which leave them out. The
// `fading` ones have a part of the texels, for a model that goes over to another
// level of detail.

import package::Zenith::common::{world_position, clip_position, is_faded};
// Group 1, of the masked entries only.
import package::Zenith::surface::{placed_uv, is_cut};

struct Light {
	view_proj: mat4x4<f32>,
	// x: 1 for a directional light.
	params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> light: Light;


struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
}

struct Instance {
	@location(5) model_0: vec4<f32>,
	@location(6) model_1: vec4<f32>,
	@location(7) model_2: vec4<f32>,
	@location(8) model_3: vec4<f32>,
	// w: see `is_faded`.
	@location(10) normal_1: vec4<f32>,
}

fn light_position(position: vec3<f32>, instance: Instance) -> vec4<f32> {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	var clip = clip_position(light.view_proj, world_position(model, position));
	if (light.params.x > 0.5) {
		// Nearer to the light than the map begins: it casts from the near plane.
		clip.z = min(clip.z, clip.w);
	}
	return clip;
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> @builtin(position) @invariant vec4<f32> {
	return light_position(vertex.position, instance);
}

struct Masked {
	@builtin(position) @invariant clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_masked(vertex: Vertex, instance: Instance) -> Masked {
	return Masked(light_position(vertex.position, instance), placed_uv(vertex.uv));
}

// The shadow has the holes that are seen.
@fragment
fn fs_masked(in: Masked) {
	if (is_cut(in.uv)) {
		discard;
	}
}

struct Fading {
	@builtin(position) @invariant clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) @interpolate(flat) fade: f32,
}

@vertex
fn vs_fading(vertex: Vertex, instance: Instance) -> Fading {
	return Fading(light_position(vertex.position, instance), vertex.uv, instance.normal_1.w);
}

@fragment
fn fs_fading(in: Fading) {
	if (is_faded(in.clip.xy, in.fade, 0.0)) {
		discard;
	}
}

@vertex
fn vs_masked_fading(vertex: Vertex, instance: Instance) -> Fading {
	return Fading(light_position(vertex.position, instance), placed_uv(vertex.uv), instance.normal_1.w);
}

@fragment
fn fs_masked_fading(in: Fading) {
	if (is_cut(in.uv) || is_faded(in.clip.xy, in.fade, 0.0)) {
		discard;
	}
}
