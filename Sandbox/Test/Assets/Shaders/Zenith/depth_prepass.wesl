// zenith-shader: Zenith/depth_prepass 10
// The depth pre-pass and the thin G-buffer: the depth of the opaque meshes,
// and on the side the normal, the velocity and the number of the entity of
// each pixel. The passes that shade the meshes then run once for each pixel.
//
// Group 0: the camera. Group 1: the material (the base color and the alpha
// test, and for the fourth target the normal map and the roughness). A fragment entry is made for each set of the targets that the
// graph reads: `fs_N`, where bit 0 of N is the normal, bit 1 the velocity, bit
// 2 the entity and bit 3 the gloss (a target that is not read is not made, and the entries
// write the ones that are, in this order).
//
// The normal is in view space, packed in an octahedron: x and y in the first
// two channels, the roughness in the third. The velocity is how far the pixel
// moved on the screen since the last frame, in 0..1 units of the picture. The
// gloss is packed like the normal, with the normal map in it and the roughness of
// the texture: what a reflection needs.
//
// `fs_motion` is for what is see-through (`zenith.motion`), which has no place in the
// velocity: it covers a pixel in part, and more than one can.
//
// A model that moves in itself (`posed`: bones, morph targets) also gives the place
// each vertex had the frame before; any other has the same vertices then. One that goes
// over to another level of detail (`fade`) has a part of its pixels.

import package::Zenith::common::{Camera, world_position, clip_position, is_faded, fade_shift};
import package::Zenith::surface::{
	material, placed_uv, is_cut, base_texture, base_sampler, normal_texture, normal_sampler, orm_texture, orm_sampler, slope_of, PLANAR,
};

@group(0) @binding(0) var<uniform> camera: Camera;
// The depth of the opaque things, for `fs_motion`.
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
	@location(2) normal: vec3<f32>,
	@if(posed) @location(3) before: vec3<f32>,
}

@if(posed) fn stood(vertex: Vertex) -> vec3<f32> {
	return vertex.before;
}

@if(!posed) fn stood(vertex: Vertex) -> vec3<f32> {
	return vertex.position;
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
	// In view space.
	@location(5) place: vec3<f32>,
	@if(fade) @location(6) @interpolate(flat) fade: f32,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let prev = mat4x4<f32>(instance.prev_0, instance.prev_1, instance.prev_2, instance.prev_3);
	let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);

	let world = world_position(model, vertex.position);
	var out: VertexOutput;
	out.clip = clip_position(camera.view_proj, world);
	out.uv = placed_uv(vertex.uv);
	out.normal = (camera.view * vec4<f32>(normalize(normal_matrix * vertex.normal), 0.0)).xyz;
	out.now = out.clip;
	// The same steps as for this frame: what stands still gets the same number,
	// to the last bit.
	out.before = clip_position(camera.prev_view_proj, world_position(prev, stood(vertex)));
	out.id = u32(instance.normal_0.w);
	out.place = (camera.view * vec4<f32>(world.xyz, 0.0)).xyz;
	@if(fade) {
		out.fade = instance.normal_1.w;
	}
	return out;
}

fn alpha_test(in: VertexOutput) {
	if (is_cut(in.uv)) {
		discard;
	}
	@if(fade) {
		if (is_faded(in.clip.xy, in.fade, fade_shift(camera))) {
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

fn packed_gloss(in: VertexOutput) -> vec4<f32> {
	var normal = normalize(in.normal);
	var roughness = material.roughness;
	let texel = textureSampleBias(normal_texture, normal_sampler, in.uv, camera.origin.w).xy * 2.0 - 1.0;
	let green = textureSampleBias(orm_texture, orm_sampler, in.uv, camera.origin.w).g;
	// Where u and v go up in the surface, by how they change from pixel to pixel.
	let place_x = dpdx(in.place);
	let place_y = dpdy(in.place);
	let uv_x = dpdx(in.uv);
	let uv_y = dpdy(in.uv);
	// Textures that are laid on by the place are not looked at: they would be read
	// three times.
	if ((material.flags & PLANAR) == 0u) {
		roughness *= green;
		let across_x = cross(place_y, normal);
		let across_y = cross(normal, place_x);
		let along_u = across_x * uv_x.x + across_y * uv_y.x;
		let along_v = across_x * uv_x.y + across_y * uv_y.y;
		let longest = max(dot(along_u, along_u), dot(along_v, along_v));
		if (longest > 0.0) {
			let up = slope_of(texel) * material.maps.x;
			normal = normalize(normal + (along_u * up.x - along_v * up.y) / sqrt(longest));
		}
	}
	// The varnish on top is what mirrors.
	roughness = mix(roughness, min(roughness, material.coat.y), clamp(material.coat.x, 0.0, 1.0));
	return vec4<f32>(octahedral(normal), clamp(roughness, 0.0, 1.0), 0.0);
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

// How a see-through thing moved, for `with_layer` of `temporal.wesl`: the motion (xy), how
// much it changes by itself (z: a mesh does not) and how much it covers (w), the first
// three times the last, so that they can be laid over each other.
@fragment
fn fs_motion(in: VertexOutput) -> @location(0) vec4<f32> {
	alpha_test(in);
	// Reversed depth: what is behind is smaller.
	if (in.clip.z < textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0)) {
		discard;
	}
	var cover = material.base_color.a;
	if ((material.flags & PLANAR) == 0u) {
		cover *= textureSampleLevel(base_texture, base_sampler, in.uv, 0.0).a;
	}
	// Through a glass one sees what is behind it, which moves its own way.
	cover = clamp(cover * (1.0 - material.glass.x), 0.0, 1.0);
	return vec4<f32>(velocity(in) * cover, 0.0, cover);
}

struct N { @location(0) a: vec4<f32> }
struct V { @location(0) a: vec2<f32> }
struct E { @location(0) a: vec2<u32> }
struct NV { @location(0) a: vec4<f32>, @location(1) b: vec2<f32> }
struct NE { @location(0) a: vec4<f32>, @location(1) b: vec2<u32> }
struct VE { @location(0) a: vec2<f32>, @location(1) b: vec2<u32> }
struct NVE { @location(0) a: vec4<f32>, @location(1) b: vec2<f32>, @location(2) c: vec2<u32> }
struct G { @location(0) a: vec4<f32> }
struct NG { @location(0) a: vec4<f32>, @location(1) b: vec4<f32> }
struct VG { @location(0) a: vec2<f32>, @location(1) b: vec4<f32> }
struct NVG { @location(0) a: vec4<f32>, @location(1) b: vec2<f32>, @location(2) c: vec4<f32> }
struct EG { @location(0) a: vec2<u32>, @location(1) b: vec4<f32> }
struct NEG { @location(0) a: vec4<f32>, @location(1) b: vec2<u32>, @location(2) c: vec4<f32> }
struct VEG { @location(0) a: vec2<f32>, @location(1) b: vec2<u32>, @location(2) c: vec4<f32> }
struct NVEG { @location(0) a: vec4<f32>, @location(1) b: vec2<f32>, @location(2) c: vec2<u32>, @location(3) d: vec4<f32> }

@fragment
fn fs_0(in: VertexOutput) {
	alpha_test(in);
}

@fragment
fn fs_1(in: VertexOutput) -> N {
	alpha_test(in);
	return N(packed_normal(in));
}

@fragment
fn fs_2(in: VertexOutput) -> V {
	alpha_test(in);
	return V(velocity(in));
}

@fragment
fn fs_3(in: VertexOutput) -> NV {
	alpha_test(in);
	return NV(packed_normal(in), velocity(in));
}

@fragment
fn fs_4(in: VertexOutput) -> E {
	alpha_test(in);
	return E(id_pair(in.id));
}

@fragment
fn fs_5(in: VertexOutput) -> NE {
	alpha_test(in);
	return NE(packed_normal(in), id_pair(in.id));
}

@fragment
fn fs_6(in: VertexOutput) -> VE {
	alpha_test(in);
	return VE(velocity(in), id_pair(in.id));
}

@fragment
fn fs_7(in: VertexOutput) -> NVE {
	alpha_test(in);
	return NVE(packed_normal(in), velocity(in), id_pair(in.id));
}

@fragment
fn fs_8(in: VertexOutput) -> G {
	alpha_test(in);
	return G(packed_gloss(in));
}

@fragment
fn fs_9(in: VertexOutput) -> NG {
	alpha_test(in);
	return NG(packed_normal(in), packed_gloss(in));
}

@fragment
fn fs_10(in: VertexOutput) -> VG {
	alpha_test(in);
	return VG(velocity(in), packed_gloss(in));
}

@fragment
fn fs_11(in: VertexOutput) -> NVG {
	alpha_test(in);
	return NVG(packed_normal(in), velocity(in), packed_gloss(in));
}

@fragment
fn fs_12(in: VertexOutput) -> EG {
	alpha_test(in);
	return EG(id_pair(in.id), packed_gloss(in));
}

@fragment
fn fs_13(in: VertexOutput) -> NEG {
	alpha_test(in);
	return NEG(packed_normal(in), id_pair(in.id), packed_gloss(in));
}

@fragment
fn fs_14(in: VertexOutput) -> VEG {
	alpha_test(in);
	return VEG(velocity(in), id_pair(in.id), packed_gloss(in));
}

@fragment
fn fs_15(in: VertexOutput) -> NVEG {
	alpha_test(in);
	return NVEG(packed_normal(in), velocity(in), id_pair(in.id), packed_gloss(in));
}
