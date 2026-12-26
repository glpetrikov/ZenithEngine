// zenith-shader: Zenith/debug_mesh 1
// The debug views that draw the meshes again: how many surfaces are over each
// other, which mip level of its texture a surface shows, and its triangles.
//
// Group 0: the camera and the settings. Group 1: the material, and for the
// triangles the buffers of the mesh. Those are drawn without a vertex buffer:
// a vertex is told apart by its number, so each corner of a triangle knows
// which one it is and the edges need no geometry of their own.

import package::Zenith::common::{Camera, world_position};
import package::Zenith::surface::{material, placed_uv, is_cut, base_texture, PLANAR};

struct Settings {
	// x: the anisotropic filtering, y: the width of an edge in pixels.
	look: vec4<f32>,
}

// Where a mesh begins in its buffers.
struct Start {
	index: u32,
	vertex: u32,
	pad0: u32,
	pad1: u32,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> settings: Settings;

@group(1) @binding(0) var<storage, read> vertices: array<f32>;
@group(1) @binding(1) var<storage, read> indices: array<u32>;
@group(1) @binding(2) var<uniform> start: Start;

// The floats of a vertex (`Vertex` in `assets/import/mesh.rs`): the position is
// the first three.
const STRIDE: u32 = 13u;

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
	@location(10) normal_1: vec4<f32>,
	@location(11) normal_2: vec4<f32>,
}

struct Surface {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) world: vec3<f32>,
	@location(2) normal: vec3<f32>,
}

// Without the jitter of temporal anti-aliasing: nothing smooths these pictures.
fn seen(world: vec4<f32>) -> vec4<f32> {
	return camera.proj * camera.view * world;
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> Surface {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let turn = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
	let world = world_position(model, vertex.position);
	return Surface(seen(world), placed_uv(vertex.uv), world.xyz, normalize(turn * vertex.normal));
}

@fragment
fn fs_overdraw(in: Surface) -> @location(0) vec4<f32> {
	if (is_cut(in.uv)) {
		discard;
	}
	return vec4<f32>(1.0, 0.0, 0.0, 1.0);
}

// From red (the whole texture) to violet, and gray for what is smaller.
fn level_color(level: u32) -> vec3<f32> {
	var colors = array<vec3<f32>, 7>(
		vec3<f32>(1.0, 0.03, 0.03),
		vec3<f32>(1.0, 0.25, 0.0),
		vec3<f32>(1.0, 0.9, 0.0),
		vec3<f32>(0.05, 0.8, 0.05),
		vec3<f32>(0.0, 0.7, 0.8),
		vec3<f32>(0.05, 0.1, 1.0),
		vec3<f32>(0.5, 0.05, 0.9),
	);
	if (level > 6u) {
		return vec3<f32>(0.15);
	}
	return colors[level];
}

@fragment
fn fs_mips(in: Surface) -> @location(0) vec4<f32> {
	var dx = dpdx(in.uv);
	var dy = dpdy(in.uv);
	let world_dx = dpdx(in.world) * material.planar.x;
	let world_dy = dpdy(in.world) * material.planar.x;
	if ((material.flags & PLANAR) != 0u) {
		// The side the surface looks to most.
		let n = abs(in.normal);
		if (n.x >= n.y && n.x >= n.z) {
			dx = world_dx.zy;
			dy = world_dy.zy;
		} else if (n.y >= n.z) {
			dx = world_dx.xz;
			dy = world_dy.xz;
		} else {
			dx = world_dx.xy;
			dy = world_dy.xy;
		}
	}
	if (is_cut(in.uv)) {
		discard;
	}
	let size = vec2<f32>(textureDimensions(base_texture));
	let levels = textureNumLevels(base_texture);
	if (levels <= 1u) {
		// No texture, or one without smaller ones.
		return vec4<f32>(0.02, 0.02, 0.02, 1.0);
	}
	// The texels a pixel covers, along it and across: with anisotropic filtering
	// the texture is read many times along, not in a smaller level.
	let a = length(dx * size);
	let b = length(dy * size);
	let texels = max(min(a, b), max(a, b) / max(settings.look.x, 1.0));
	let level = clamp(log2(max(texels, 1e-6)), 0.0, f32(levels - 1u));
	let low = u32(level);
	return vec4<f32>(mix(level_color(low), level_color(min(low + 1u, levels - 1u)), fract(level)), 1.0);
}

struct Corner {
	@builtin(position) clip: vec4<f32>,
	// 1 at its own corner, 0 at the two others.
	@location(0) corner: vec3<f32>,
	@location(1) world: vec3<f32>,
}

@vertex
fn vs_wire(@builtin(vertex_index) number: u32, instance: Instance) -> Corner {
	let at = (indices[start.index + number] + start.vertex) * STRIDE;
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let world = world_position(model, vec3<f32>(vertices[at], vertices[at + 1u], vertices[at + 2u]));
	let which = number % 3u;
	return Corner(seen(world), vec3<f32>(vec3<u32>(which) == vec3<u32>(0u, 1u, 2u)), world.xyz);
}

@fragment
fn fs_wire(in: Corner) -> @location(0) vec4<f32> {
	// How far the edges are, in pixels.
	let away = in.corner / max(fwidth(in.corner), vec3<f32>(1e-6));
	let edge = clamp(settings.look.y * 0.5 + 0.5 - min(away.x, min(away.y, away.z)), 0.0, 1.0);
	// The surface between them, a bit lighter where it looks at the eye.
	let normal = normalize(cross(dpdx(in.world), dpdy(in.world)));
	let facing = abs(dot(normal, normalize(in.world)));
	return vec4<f32>(mix(vec3<f32>(0.01, 0.014, 0.02) * (0.4 + facing), vec3<f32>(0.35, 0.75, 0.55), edge), 1.0);
}
