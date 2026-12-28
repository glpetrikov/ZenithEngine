// zenith-shader: Zenith/shadow 7
// The shadow pass: the depth of the meshes seen from the light. A solid mesh
// has no fragment stage (`vs_main`); one with holes cut by the alpha of its
// texture is drawn with `vs_masked` and `fs_masked`, which leave them out. The
// `fading` ones have a part of the texels, for a model that goes over to another
// level of detail; `glass` is what light goes through, with a hole in the middle.

import package::Zenith::common::{world_position, clip_position, is_faded};
// Group 1, of the masked entries only.
import package::Zenith::surface::{material, placed_uv, is_cut};

struct Light {
	view_proj: mat4x4<f32>,
	// x: 1 for a directional light. yzw: the way to it, or the place of the lamp.
	params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> light: Light;


struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
	@location(2) normal: vec3<f32>,
}

struct Instance {
	@location(5) model_0: vec4<f32>,
	@location(6) model_1: vec4<f32>,
	@location(7) model_2: vec4<f32>,
	@location(8) model_3: vec4<f32>,
	@location(9) normal_0: vec4<f32>,
	// w: see `is_faded`.
	@location(10) normal_1: vec4<f32>,
	@location(11) normal_2: vec4<f32>,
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

struct Glass {
	@builtin(position) @invariant clip: vec4<f32>,
	@location(0) normal: vec3<f32>,
	@location(1) to_light: vec3<f32>,
}

@vertex
fn vs_glass(vertex: Vertex, instance: Instance) -> Glass {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	var to_light = light.params.yzw;
	if (light.params.x < 0.5) {
		to_light -= world_position(model, vertex.position).xyz;
	}
	let normals = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
	return Glass(light_position(vertex.position, instance), normals * vertex.normal, to_light);
}

// A ball of glass gathers the light that meets it into a spot a fifth as wide as its
// shadow: there the surface looks to the light, within this cosine.
const GATHERED: f32 = 0.98;

// Glass bends the light away, so its shadow is dark but for the spot in the middle. A
// lighter one has holes, which the filter of the shadow makes even.
@fragment
fn fs_glass(in: Glass) {
	let hole = fract(52.9829189 * fract(dot(floor(in.clip.xy), vec2<f32>(0.06711056, 0.00583715))));
	if (abs(dot(normalize(in.normal), normalize(in.to_light))) > GATHERED || hole >= material.glass.w) {
		discard;
	}
}
