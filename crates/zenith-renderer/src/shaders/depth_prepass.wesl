// zenith-shader: Zenith/depth_prepass 4
// The depth pre-pass and the thin G-buffer: the depth of the opaque meshes,
// and on the side the normal, the velocity and the number of the entity of
// each pixel. The passes that shade the meshes then run once for each pixel.
//
// Group 0: the camera. Group 1: the material (the base color and the alpha
// test only). A fragment entry is made for each set of the targets that the
// graph reads: `fs_N`, where bit 0 of N is the normal, bit 1 the velocity and
// bit 2 the entity (a target that is not read is not made, and the entries
// write the ones that are, in this order).
//
// The normal is in view space, packed in an octahedron: x and y in the first
// two channels, the roughness in the third. The velocity is how far the pixel
// moved on the screen since the last frame, in 0..1 units of the picture.

import package::Zenith::common::{Camera, Material, world_position, clip_position};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_texture: texture_2d<f32>;
@group(1) @binding(2) var base_sampler: sampler;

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
	@location(12) prev_0: vec4<f32>,
	@location(13) prev_1: vec4<f32>,
	@location(14) prev_2: vec4<f32>,
	@location(15) prev_3: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) @invariant clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) normal: vec3<f32>,
	@location(2) now: vec4<f32>,
	@location(3) before: vec4<f32>,
	@location(4) @interpolate(flat) id: u32,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let prev = mat4x4<f32>(instance.prev_0, instance.prev_1, instance.prev_2, instance.prev_3);
	let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);

	let world = world_position(model, vertex.position);
	var out: VertexOutput;
	out.clip = clip_position(camera.view_proj, world);
	out.uv = vertex.uv;
	out.normal = (camera.view * vec4<f32>(normalize(normal_matrix * vertex.normal), 0.0)).xyz;
	out.now = out.clip;
	// The same steps as for this frame: what stands still gets the same number,
	// to the last bit.
	out.before = clip_position(camera.prev_view_proj, world_position(prev, vertex.position));
	out.id = u32(instance.normal_0.w);
	return out;
}

const MASKED: u32 = 1u;

// The same test as `standard.wesl` makes, at the same level of the texture, so
// the two passes keep the same pixels.
fn alpha_test(uv: vec2<f32>) {
	if ((material.flags & MASKED) != 0u) {
		let alpha = material.base_color.a * textureSampleLevel(base_texture, base_sampler, uv, 0.0).a;
		if (alpha < material.alpha_cutoff) {
			discard;
		}
	}
}

fn octahedral(n: vec3<f32>) -> vec2<f32> {
	let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
	var e = p;
	if (n.z < 0.0) {
		e = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
	}
	return e * 0.5 + 0.5;
}

fn packed_normal(in: VertexOutput) -> vec4<f32> {
	let e = octahedral(normalize(in.normal));
	return vec4<f32>(e, clamp(material.roughness, 0.0, 1.0), 0.0);
}

fn velocity(in: VertexOutput) -> vec2<f32> {
	// The jitter of temporal anti-aliasing moves the picture, not the things in
	// it: it is taken off, so that only real motion is left.
	let now = in.now.xy / in.now.w - camera.jitter.xy;
	let before = in.before.xy / in.before.w;
	let moved = now - before;
	// y goes up in ndc and down in the picture.
	return vec2<f32>(moved.x * 0.5, -moved.y * 0.5);
}

// The number of the entity as two halves of 16 bits (the target is `Rg16Uint`: a
// 32 bit one cannot be multisampled). Read as one little-endian number, it is
// the number back.
fn id_pair(id: u32) -> vec2<u32> {
	return vec2<u32>(id & 0xffffu, id >> 16u);
}

struct N { @location(0) a: vec4<f32> }
struct V { @location(0) a: vec2<f32> }
struct E { @location(0) a: vec2<u32> }
struct NV { @location(0) a: vec4<f32>, @location(1) b: vec2<f32> }
struct NE { @location(0) a: vec4<f32>, @location(1) b: vec2<u32> }
struct VE { @location(0) a: vec2<f32>, @location(1) b: vec2<u32> }
struct NVE { @location(0) a: vec4<f32>, @location(1) b: vec2<f32>, @location(2) c: vec2<u32> }

@fragment
fn fs_0(in: VertexOutput) {
	alpha_test(in.uv);
}

@fragment
fn fs_1(in: VertexOutput) -> N {
	alpha_test(in.uv);
	return N(packed_normal(in));
}

@fragment
fn fs_2(in: VertexOutput) -> V {
	alpha_test(in.uv);
	return V(velocity(in));
}

@fragment
fn fs_3(in: VertexOutput) -> NV {
	alpha_test(in.uv);
	return NV(packed_normal(in), velocity(in));
}

@fragment
fn fs_4(in: VertexOutput) -> E {
	alpha_test(in.uv);
	return E(id_pair(in.id));
}

@fragment
fn fs_5(in: VertexOutput) -> NE {
	alpha_test(in.uv);
	return NE(packed_normal(in), id_pair(in.id));
}

@fragment
fn fs_6(in: VertexOutput) -> VE {
	alpha_test(in.uv);
	return VE(velocity(in), id_pair(in.id));
}

@fragment
fn fs_7(in: VertexOutput) -> NVE {
	alpha_test(in.uv);
	return NVE(packed_normal(in), velocity(in), id_pair(in.id));
}
