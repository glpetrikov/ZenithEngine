// zenith-shader: Zenith/debug_view 1
// What a debug view shows, as colors (`zenith.debug_view`), and the copy of a
// texture of the graph it is made from (`zenith.debug_tap`).
//
// There is an entry for each kind of texture (floats, numbers, depth, and the
// same multisampled, of which the first sample is read). All do the same with
// what they read.

import package::Zenith::common::{GRID_X, GRID_Y, GRID_Z, unpack_bounced};

struct Params {
	// x: the mode, y: the palette (0 heat, 1 viridis, 2 gray), z: 1 if the ramp is
	// logarithmic, w: the channel (0 rgb, 1 to 4 one of rgba).
	mode: vec4<f32>,
	// x: where the ramp begins, y: where it ends, z: how much of the picture under it
	// is covered, w: 1 if the texture has one channel, which is gray then.
	range: vec4<f32>,
	inv_view_proj: mat4x4<f32>,
	view: mat4x4<f32>,
	// The depths of the view where the cascades of the sun end.
	cascades: vec4<f32>,
	// x: the cascades, y: the lights, z: where the first slice of the grid of
	// lights ends, w: its slices per unit of ln(distance) past it.
	counts: vec4<f32>,
	// xy: the size of the view in pixels.
	size: vec4<f32>,
}

// Twins of `Mode` in `passes/debug_view.rs`.
const TAP: u32 = 0u;
const TEXTURE: u32 = 1u;
const DEPTH: u32 = 2u;
const NORMAL: u32 = 3u;
const ROUGHNESS: u32 = 4u;
const VELOCITY: u32 = 5u;
const ENTITY_ID: u32 = 6u;
const BOUNCED_LIGHT: u32 = 7u;
const LIGHTS: u32 = 8u;
const CASCADES: u32 = 9u;
// Drawn by `Zenith/debug_mesh`: how many surfaces there are in red, or the color
// as it is.
const OVERDRAW: u32 = 10u;
const PICTURE: u32 = 11u;

// Where there is nothing.
const NOTHING: vec3<f32> = vec3<f32>(0.0);

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
// The texture: one of these, by the entry.
@group(0) @binding(2) var floats: texture_2d<f32>;
@group(0) @binding(2) var numbers: texture_2d<u32>;
@group(0) @binding(2) var depths: texture_depth_2d;
@group(0) @binding(2) var floats_ms: texture_multisampled_2d<f32>;
@group(0) @binding(2) var numbers_ms: texture_multisampled_2d<u32>;
@group(0) @binding(2) var depths_ms: texture_depth_multisampled_2d;
// The lights of each cell (see `light_cull.wesl`).
@group(0) @binding(3) var<storage, read> light_grid: array<u32>;

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: VertexOutput;
	out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
	return out;
}

fn texel(uv: vec2<f32>, size: vec2<u32>) -> vec2<u32> {
	return min(vec2<u32>(uv * vec2<f32>(size)), size - 1u);
}

// A color as it is seen (sRGB) as light: the target makes it sRGB again.
fn light_of(c: vec3<f32>) -> vec3<f32> {
	return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn viridis(t: f32) -> vec3<f32> {
	var stops = array<vec3<f32>, 5>(
		vec3<f32>(0.267, 0.004, 0.329),
		vec3<f32>(0.231, 0.322, 0.545),
		vec3<f32>(0.129, 0.569, 0.549),
		vec3<f32>(0.369, 0.788, 0.384),
		vec3<f32>(0.992, 0.906, 0.145),
	);
	let at = t * 4.0;
	let i = min(u32(at), 3u);
	return mix(stops[i], stops[i + 1u], at - f32(i));
}

// Blue over green and yellow to red.
fn heat(t: f32) -> vec3<f32> {
	let x = t * 3.0;
	return vec3<f32>(clamp(x - 1.0, 0.0, 1.0), clamp(min(x, 3.0 - x), 0.0, 1.0), clamp(1.0 - x, 0.0, 1.0));
}

// The color of a number on the ramp.
fn ramp(value: f32) -> vec3<f32> {
	var t = (value - params.range.x) / (params.range.y - params.range.x);
	if (params.mode.z > 0.5) {
		let low = max(params.range.x, 1e-4);
		t = log(max(value, low) / low) / log(max(params.range.y, low * 1.001) / low);
	}
	t = clamp(t, 0.0, 1.0);
	let palette = u32(params.mode.y);
	if (palette == 0u) {
		return light_of(heat(t));
	}
	if (palette == 1u) {
		return light_of(viridis(t));
	}
	return light_of(vec3<f32>(t));
}

// The color of an angle (in turns).
fn hue(turn: f32) -> vec3<f32> {
	return clamp(abs(fract(turn + vec3<f32>(0.0, 2.0, 1.0) / 3.0) * 6.0 - 3.0) - 1.0, vec3<f32>(0.0), vec3<f32>(1.0));
}

// A color for a number, far from those of the numbers beside it.
fn color_of_id(id: u32) -> vec3<f32> {
	let mixed = (id * 2654435769u) ^ (id >> 3u);
	let turn = fract(f32(id) * 0.61803399);
	let strong = 0.55 + 0.45 * f32((mixed >> 24u) & 3u) / 3.0;
	let pale = 0.25 * f32((mixed >> 28u) & 1u);
	return light_of(mix(hue(turn), vec3<f32>(1.0), pale) * strong);
}

fn normal_of(packed: vec2<f32>) -> vec3<f32> {
	let e = packed * 2.0 - 1.0;
	var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
	if (n.z < 0.0) {
		n = vec3<f32>((1.0 - abs(e.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), e >= vec2<f32>(0.0)), n.z);
	}
	return normalize(n);
}

// How far along the view a pixel is.
fn view_depth(uv: vec2<f32>, depth: f32) -> f32 {
	let h = params.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
	return -(params.view * vec4<f32>(h.xyz / h.w, 1.0)).z;
}

fn lights_at(uv: vec2<f32>, far: f32) -> f32 {
	var slice = 0u;
	if (far >= params.counts.z) {
		slice = 1u + u32(clamp(floor(log(far / params.counts.z) * params.counts.w), 0.0, f32(GRID_Z - 2u)));
	}
	let tile = texel(uv, vec2<u32>(GRID_X, GRID_Y));
	let room = arrayLength(&light_grid) / (GRID_X * GRID_Y * GRID_Z);
	let first = ((slice * GRID_Y + tile.y) * GRID_X + tile.x) * room;
	var count = 0u;
	for (var word = 0u; word < min((u32(params.counts.y) + 31u) / 32u, room); word++) {
		count += countOneBits(light_grid[first + word]);
	}
	return f32(count);
}

fn cascade_color(far: f32) -> vec3<f32> {
	var colors = array<vec3<f32>, 4>(
		vec3<f32>(0.9, 0.25, 0.2),
		vec3<f32>(0.3, 0.8, 0.3),
		vec3<f32>(0.25, 0.45, 0.95),
		vec3<f32>(0.95, 0.85, 0.25),
	);
	for (var i = 0u; i < u32(params.counts.x); i++) {
		if (far < params.cascades[i]) {
			return light_of(colors[i]);
		}
	}
	// Past the last one there are no shadows of the sun.
	return light_of(vec3<f32>(0.35));
}

fn color_at(raw: vec4<f32>, uv: vec2<f32>) -> vec3<f32> {
	switch (u32(params.mode.x)) {
		case TEXTURE: {
			let channel = u32(params.mode.w);
			if (channel > 0u) {
				return light_of(clamp(
					vec3<f32>((raw[channel - 1u] - params.range.x) / (params.range.y - params.range.x)),
					vec3<f32>(0.0),
					vec3<f32>(1.0),
				));
			}
			return clamp(
				(raw.rgb - params.range.x) / (params.range.y - params.range.x),
				vec3<f32>(0.0),
				vec3<f32>(1.0),
			);
		}
		case DEPTH, LIGHTS, CASCADES: {
			// Reversed depth: 0 is where nothing was drawn.
			if (raw.x <= 0.0) {
				return NOTHING;
			}
			let far = view_depth(uv, raw.x);
			if (u32(params.mode.x) == DEPTH) {
				return ramp(far);
			}
			if (u32(params.mode.x) == LIGHTS) {
				return ramp(lights_at(uv, far));
			}
			return cascade_color(far);
		}
		case NORMAL, ROUGHNESS: {
			// No surface that is seen looks straight away from the eye: this is where
			// nothing was drawn.
			if (all(raw.xy == vec2<f32>(0.0))) {
				return NOTHING;
			}
			if (u32(params.mode.x) == ROUGHNESS) {
				return ramp(raw.z);
			}
			// In the world: x is red, y is green, z is blue.
			let n = normal_of(raw.xy);
			let turn = transpose(mat3x3<f32>(params.view[0].xyz, params.view[1].xyz, params.view[2].xyz));
			return light_of((turn * n) * 0.5 + 0.5);
		}
		case VELOCITY: {
			// The way as the hue, how far as the brightness.
			let moved = raw.xy * params.size.xy;
			let far = clamp((length(moved) - params.range.x) / (params.range.y - params.range.x), 0.0, 1.0);
			return light_of(hue(atan2(moved.y, moved.x) / 6.2831853) * far);
		}
		case ENTITY_ID: {
			let id = u32(raw.x) | (u32(raw.y) << 16u);
			if (id == 0u) {
				return NOTHING;
			}
			return color_of_id(id);
		}
		case BOUNCED_LIGHT: {
			return max(unpack_bounced(vec4<u32>(raw)).light, vec3<f32>(0.0)) / params.range.y;
		}
		case OVERDRAW: {
			return ramp(raw.x);
		}
		default: {
			return raw.rgb;
		}
	}
}

fn show(raw: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {
	var value = raw;
	if (params.range.w > 0.5) {
		value = vec4<f32>(raw.xxx, 1.0);
	}
	if (u32(params.mode.x) == TAP) {
		return value;
	}
	return vec4<f32>(color_at(value, uv) * params.range.z, params.range.z);
}

@fragment
fn fs_float(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(textureLoad(floats, texel(in.uv, textureDimensions(floats)), 0), in.uv);
}

@fragment
fn fs_uint(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(vec4<f32>(textureLoad(numbers, texel(in.uv, textureDimensions(numbers)), 0)), in.uv);
}

@fragment
fn fs_depth(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(vec4<f32>(textureLoad(depths, texel(in.uv, textureDimensions(depths)), 0)), in.uv);
}

@fragment
fn fs_float_ms(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(textureLoad(floats_ms, texel(in.uv, textureDimensions(floats_ms)), 0), in.uv);
}

@fragment
fn fs_uint_ms(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(vec4<f32>(textureLoad(numbers_ms, texel(in.uv, textureDimensions(numbers_ms)), 0)), in.uv);
}

@fragment
fn fs_depth_ms(in: VertexOutput) -> @location(0) vec4<f32> {
	return show(vec4<f32>(textureLoad(depths_ms, texel(in.uv, textureDimensions(depths_ms)), 0)), in.uv);
}
