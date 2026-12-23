// zenith-shader: Zenith/outline_mask 1
// Where the selected entities are in the picture, whether something stands in
// front of them or not: 1 where one is seen, 0.5 where it is behind something,
// 0 where there is none. The larger one wins (the blending is `max`), so the
// order of the triangles does not matter.
//
// Group 0: the camera and the depth of the scene (one sample a pixel). Group 1:
// the material, for the holes of a masked one.

import package::Zenith::common::{Camera, world_position, clip_position};
import package::Zenith::surface::{placed_uv, is_cut};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
}

struct Instance {
	@location(5) model_0: vec4<f32>,
	@location(6) model_1: vec4<f32>,
	@location(7) model_2: vec4<f32>,
	@location(8) model_3: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	var clip = clip_position(camera.view_proj, world_position(model, vertex.position));
	// Without the jitter of temporal anti-aliasing: the frame is drawn after it
	// and would shake.
	clip = vec4<f32>(clip.xy - camera.jitter.xy * clip.w, clip.zw);
	var out: VertexOutput;
	out.clip = clip;
	out.uv = placed_uv(vertex.uv);
	return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let depth = in.clip.z;
	// The depth of the scene is that of a point up to a pixel away. At the edge of
	// a round thing the slope has no end: what is far behind a wall would be seen.
	let slope = min(abs(dpdx(depth)) + abs(dpdy(depth)), depth * 0.02);
	if (is_cut(in.uv)) {
		discard;
	}
	let scene = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
	// Nearer is larger.
	let seen = depth + slope + depth * 0.0002 >= scene;
	return vec4<f32>(select(0.5, 1.0, seen), 0.0, 0.0, 1.0);
}
