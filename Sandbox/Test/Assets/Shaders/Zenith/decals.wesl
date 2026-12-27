// zenith-shader: Zenith/decals 2
// Pictures put on top of the surfaces that are already there (`zenith.decals`).
//
// The box of each decal is drawn over the depth of the pre-pass. What stands in
// the box takes the picture as it is projected along the box, and it is written
// down for `zenith.opaque`, which mixes it into the surface before it is lit:
//
// - layer 0: the base color;
// - layer 1: the normal in the world, as a color;
// - layer 2: the roughness, the metallic and the occlusion.
//
// What is written is multiplied by how much of it there is, and the alpha is the
// share of the surface below that is left.
//
// Group 1 is an ordinary material. Its base color, its normal map and its
// roughness, metallic and occlusion are used, with the uv it asks for.

import package::Zenith::common::Camera;
import package::Zenith::surface::{
	material, base_texture, base_sampler, normal_texture, normal_sampler, orm_texture, orm_sampler, placed_uv,
	slope_of, MASKED,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var depth_one: texture_depth_2d;
@group(0) @binding(1) var depth_many: texture_depth_multisampled_2d;

struct Decal {
	// The rows of the matrix from the box (0.5 to each side) to the world.
	@location(0) world_0: vec4<f32>,
	@location(1) world_1: vec4<f32>,
	@location(2) world_2: vec4<f32>,
	// And of the one back.
	@location(3) box_0: vec4<f32>,
	@location(4) box_1: vec4<f32>,
	@location(5) box_2: vec4<f32>,
	// How much there is of the base color, of the normal and of the rest.
	@location(6) strength: vec4<f32>,
	// The cosines of the angles at which it is gone and at which it is whole.
	@location(7) angle: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) @interpolate(flat) box_0: vec4<f32>,
	@location(1) @interpolate(flat) box_1: vec4<f32>,
	@location(2) @interpolate(flat) box_2: vec4<f32>,
	@location(3) @interpolate(flat) strength: vec4<f32>,
	@location(4) @interpolate(flat) angle: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, decal: Decal) -> VertexOutput {
	// Six sides of two triangles, each turned counterclockwise to the outside.
	let side = index / 6u;
	var corners = array<vec2<f32>, 6>(
		vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
		vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5),
	);
	let c = corners[index % 6u];
	let out_of = select(-0.5, 0.5, side < 3u);
	let flat_place = vec3<f32>(c.x * out_of * 2.0, c.y, out_of);
	var place = flat_place;
	if (side % 3u == 1u) {
		place = flat_place.yzx;
	} else if (side % 3u == 2u) {
		place = flat_place.zxy;
	}
	let p = vec4<f32>(place, 1.0);
	let world = vec4<f32>(dot(decal.world_0, p), dot(decal.world_1, p), dot(decal.world_2, p), 1.0);
	var out: VertexOutput;
	out.clip = camera.view_proj * world;
	out.box_0 = decal.box_0;
	out.box_1 = decal.box_1;
	out.box_2 = decal.box_2;
	out.strength = decal.strength;
	out.angle = decal.angle;
	return out;
}

struct Written {
	@location(0) color: vec4<f32>,
	@location(1) normal: vec4<f32>,
	@location(2) rest: vec4<f32>,
}

// The place a pixel shows, from its depth.
fn place_of(pixel: vec2<f32>, size: vec2<f32>, depth: f32) -> vec3<f32> {
	let ndc = vec2<f32>(pixel.x / size.x * 2.0 - 1.0, 1.0 - pixel.y / size.y * 2.0) - camera.jitter.xy;
	let p = camera.inv_view_proj * vec4<f32>(ndc, max(depth, 1e-7), 1.0);
	return p.xyz / p.w;
}

// How the place changes from this pixel to the next: on the side that is on the
// same surface.
fn change(here: vec3<f32>, before: vec3<f32>, after: vec3<f32>) -> vec3<f32> {
	let a = here - before;
	let b = after - here;
	return select(b, a, dot(a, a) < dot(b, b));
}

fn decal_at(in: VertexOutput, size: vec2<f32>, here: f32, sides: vec4<f32>) -> Written {
	let place = place_of(in.clip.xy, size, here);
	let p = vec4<f32>(place, 1.0);
	let box = vec3<f32>(dot(in.box_0, p), dot(in.box_1, p), dot(in.box_2, p));
	if (here <= 0.0 || any(abs(box) > vec3<f32>(0.5))) {
		discard;
	}
	let x = vec2<f32>(1.0, 0.0);
	let dx = change(
		place, place_of(in.clip.xy - x.xy, size, sides.x), place_of(in.clip.xy + x.xy, size, sides.y),
	);
	let dy = change(
		place, place_of(in.clip.xy - x.yx, size, sides.z), place_of(in.clip.xy + x.yx, size, sides.w),
	);
	var normal = normalize(cross(dy, dx));
	normal = select(normal, -normal, dot(normal, place) > 0.0);

	// It is thrown along -Z of the box: a wall that stands along the way is not
	// smeared over.
	let facing = dot(normal, normalize(in.box_2.xyz));
	var amount = smoothstep(in.angle.x, in.angle.y, facing) * (1.0 - smoothstep(0.4, 0.5, abs(box.z)));

	// The uv of the box from pixel to pixel, and those of the material.
	let raw_dx = vec2<f32>(dot(in.box_0.xyz, dx), -dot(in.box_1.xyz, dx));
	let raw_dy = vec2<f32>(dot(in.box_0.xyz, dy), -dot(in.box_1.xyz, dy));
	let uv_dx = vec2<f32>(dot(material.uv_u.xy, raw_dx), dot(material.uv_v.xy, raw_dx));
	let uv_dy = vec2<f32>(dot(material.uv_u.xy, raw_dy), dot(material.uv_v.xy, raw_dy));

	// A picture that repeats would show its other side at the edge of the box: it is
	// read as far from it as a texel is wide, or a pixel.
	let repeats = vec2<f32>(length(material.uv_u.xy), length(material.uv_v.xy));
	let texel_width = 0.5 / max(vec2<f32>(textureDimensions(base_texture)) * repeats, vec2<f32>(1.0));
	let margin = min(max(texel_width, max(abs(raw_dx), abs(raw_dy))), vec2<f32>(0.5));
	let uv = placed_uv(clamp(vec2<f32>(box.x + 0.5, 0.5 - box.y), margin, 1.0 - margin));

	let sharper = exp2(camera.origin.w);
	let read_dx = uv_dx * sharper;
	let read_dy = uv_dy * sharper;
	let base = material.base_color * textureSampleGrad(base_texture, base_sampler, uv, read_dx, read_dy);
	let texel = textureSampleGrad(normal_texture, normal_sampler, uv, read_dx, read_dy).xy * 2.0 - 1.0;
	let orm = textureSampleGrad(orm_texture, orm_sampler, uv, read_dx, read_dy);
	if ((material.flags & MASKED) != 0u) {
		amount *= step(material.alpha_cutoff, base.a);
	} else {
		amount *= clamp(base.a, 0.0, 1.0);
	}
	if (amount <= 0.0) {
		discard;
	}

	// The picture lies in the surface: its two sides without what sticks out.
	let right = in.box_0.xyz - normal * dot(in.box_0.xyz, normal);
	let up = in.box_1.xyz - normal * dot(in.box_1.xyz, normal);
	let rise = slope_of(texel) * material.maps.x;
	let down = vec2<f32>(rise.x, -rise.y);
	let bent = normalize(
		normal + right / max(length(right), 1e-6) * dot(down, material.uv_turn.xy)
			- up / max(length(up), 1e-6) * dot(down, material.uv_turn.zw),
	);
	let parts = in.strength.xyz * amount;
	var out: Written;
	out.color = vec4<f32>(base.rgb, parts.x);
	out.normal = vec4<f32>(bent * 0.5 + 0.5, parts.y);
	out.rest = vec4<f32>(
		clamp(material.roughness * orm.g, 0.0, 1.0),
		clamp(material.metallic * orm.b, 0.0, 1.0),
		mix(1.0, orm.r, clamp(material.maps.y, 0.0, 1.0)),
		parts.z,
	);
	return out;
}

@fragment
fn fs_one(in: VertexOutput) -> Written {
	let size = vec2<i32>(textureDimensions(depth_one));
	let at = vec2<i32>(in.clip.xy);
	let last = size - 1;
	let sides = vec4<f32>(
		textureLoad(depth_one, max(at - vec2<i32>(1, 0), vec2<i32>(0)), 0),
		textureLoad(depth_one, min(at + vec2<i32>(1, 0), last), 0),
		textureLoad(depth_one, max(at - vec2<i32>(0, 1), vec2<i32>(0)), 0),
		textureLoad(depth_one, min(at + vec2<i32>(0, 1), last), 0),
	);
	return decal_at(in, vec2<f32>(size), textureLoad(depth_one, at, 0), sides);
}

// With MSAA: by the first sample of each pixel.
@fragment
fn fs_many(in: VertexOutput) -> Written {
	let size = vec2<i32>(textureDimensions(depth_many));
	let at = vec2<i32>(in.clip.xy);
	let last = size - 1;
	let sides = vec4<f32>(
		textureLoad(depth_many, max(at - vec2<i32>(1, 0), vec2<i32>(0)), 0),
		textureLoad(depth_many, min(at + vec2<i32>(1, 0), last), 0),
		textureLoad(depth_many, max(at - vec2<i32>(0, 1), vec2<i32>(0)), 0),
		textureLoad(depth_many, min(at + vec2<i32>(0, 1), last), 0),
	);
	return decal_at(in, vec2<f32>(size), textureLoad(depth_many, at, 0), sides);
}
