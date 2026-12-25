// zenith-shader: Zenith/voxelize 1
// The things around the camera as voxels, for the rays of `zenith.light_probes`.
//
// The meshes are drawn three times, along each axis; a triangle counts in the one
// it is seen best from. Nothing goes into the target: the fragments write what they
// are into the grid.

import package::Zenith::common::world_position;
import package::Zenith::surface::{material, placed_uv, is_cut, base_texture, base_sampler, emissive_texture, emissive_sampler, PLANAR};
import package::Zenith::probes::{VOXELS};

struct Look {
	// xyz: the corner of the box relative to the camera, w: the side of a voxel.
	corner: vec4<f32>,
	// x: the axis that is looked along.
	axis: vec4<f32>,
	// The place of the camera in the world, for the textures that are laid on by it.
	origin: vec4<f32>,
}

@group(0) @binding(0) var<uniform> look: Look;
// Two words a voxel: the color, and the light it gives off.
@group(0) @binding(1) var<storage, read_write> grid: array<atomic<u32>>;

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

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	// In voxels, from the corner of the box.
	@location(0) place: vec3<f32>,
	@location(1) uv: vec2<f32>,
	@location(2) normal: vec3<f32>,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
	var out: VertexOutput;
	out.place = (world_position(model, vertex.position).xyz - look.corner.xyz) / look.corner.w;
	out.uv = placed_uv(vertex.uv);
	out.normal = normalize(normal_matrix * vertex.normal);
	let share = out.place / vec3<f32>(VOXELS) * 2.0 - 1.0;
	var flat_place = share.xy;
	if (look.axis.x < 0.5) {
		flat_place = share.zy;
	} else if (look.axis.x < 1.5) {
		flat_place = share.xz;
	}
	out.clip = vec4<f32>(flat_place, 0.5, 1.0);
	return out;
}

fn hash(p: vec2<u32>) -> u32 {
	var h = (p.x * 0x9e3779b1u) ^ (p.y * 0x85ebca77u);
	h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
	return h ^ (h >> 12u);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let across = cross(dpdx(in.place), dpdy(in.place));
	// Where the texture is laid on by the place: from the side it is seen best.
	let world = in.place * look.corner.w + look.corner.xyz + look.origin.xyz;
	let best = abs(across);
	var axis = 2.0;
	var planar = world.xy;
	if (best.x >= best.y && best.x >= best.z) {
		axis = 0.0;
		planar = world.zy;
	} else if (best.y >= best.z) {
		axis = 1.0;
		planar = world.xz;
	}
	let by_place = (material.flags & PLANAR) != 0u;
	let uv = select(in.uv, planar * vec2<f32>(1.0, -1.0) * material.planar.x, by_place);
	let picture = textureSample(base_texture, base_sampler, uv).rgb;
	let glow_picture = textureSample(emissive_texture, emissive_sampler, uv).rgb;
	if (axis != look.axis.x || is_cut(in.uv)) {
		discard;
	}
	// Into the thing: a wall that ends where a voxel does would be in the one or in the
	// other by chance.
	let normal = normalize(in.normal);
	let cell = vec3<i32>(floor(in.place - normal * 0.3));
	if (any(cell < vec3<i32>(0)) || any(cell >= VOXELS)) {
		discard;
	}
	let index = 2u * u32(cell.x + VOXELS.x * (cell.y + VOXELS.y * cell.z));
	// Many fragments may fall into a voxel. One of them is taken, by a number that has
	// nothing to do with its color, and is the same every time.
	let chance = hash(vec2<u32>(in.clip.xy)) & 0x7fu;
	let color = clamp(material.base_color.rgb * picture, vec3<f32>(0.0), vec3<f32>(1.0));
	let word = pack4x8unorm(vec4<f32>(sqrt(color), 0.0)) & 0xffffffu;
	atomicMax(&grid[index], 0x80000000u | (chance << 24u) | word);
	let glow = max(material.emissive.rgb * glow_picture, vec3<f32>(0.0));
	let most = max(glow.r, max(glow.g, glow.b));
	if (most > 0.001) {
		let steps = u32(clamp(ceil(log2(most) * 8.0) + 128.0, 1.0, 255.0));
		let scale = exp2((f32(steps) - 128.0) / 8.0);
		let share = pack4x8unorm(vec4<f32>(glow / scale, 0.0)) & 0xffffffu;
		atomicMax(&grid[index + 1u], (steps << 24u) | share);
	}
	return vec4<f32>(0.0);
}
