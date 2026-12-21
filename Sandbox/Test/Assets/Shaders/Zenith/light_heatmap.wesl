// zenith-shader: Zenith/light_heatmap 1
// A debug picture of the grid of lights: each pixel with geometry gets the
// color of the number of lights its cell holds (see `light_cull.wesl`).
//
// Mode 0: a heat map, blue (none) over green and yellow to red (`scale.x`
// lights or more). Mode 1: the numbers themselves, for measuring: red is the
// count of the cell, green is how many of those reach the point of the pixel,
// blue is 1 (there is geometry), each as a byte of an sRGB target.

import package::Zenith::common::{Camera, GpuLight, GRID_X, GRID_Y, GRID_Z};

struct Params {
	// x, y, width, height of the part of the target the view draws, in pixels.
	viewport: vec4<f32>,
	// x, y: the size of the depth in texels; z: where the first slice ends;
	// w: slices per unit of ln(distance) past it.
	grid: vec4<f32>,
	// x: the count that is full red; y: the mode; z: the number of lights.
	scale: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> light_grid: array<u32>;
@group(0) @binding(3) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(4) var depth: texture_depth_2d;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// A byte that an sRGB target stores as it is.
fn byte(value: u32) -> f32 {
	let c = f32(min(value, 255u)) / 255.0;
	if (c <= 0.04045) {
		return c / 12.92;
	}
	return pow((c + 0.055) / 1.055, 2.4);
}

fn ramp(t: f32) -> vec3<f32> {
	let x = clamp(t, 0.0, 1.0) * 3.0;
	if (x < 1.0) {
		return mix(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(0.0, 1.0, 0.0), x);
	}
	if (x < 2.0) {
		return mix(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 1.0, 0.0), x - 1.0);
	}
	return mix(vec3<f32>(1.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), x - 2.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let uv = (position.xy - params.viewport.xy) / params.viewport.zw;
	let at = vec2<i32>(floor(uv * params.grid.xy));
	let z = textureLoad(depth, at, 0);
	// Reversed depth: 0 is where nothing was drawn.
	if (z <= 0.0) {
		discard;
	}
	let center = (vec2<f32>(at) + vec2<f32>(0.5)) / params.grid.xy;
	let ndc = vec4<f32>(center.x * 2.0 - 1.0, 1.0 - center.y * 2.0, z, 1.0);
	let h = camera.inv_view_proj * ndc;
	let world = h.xyz / h.w;

	let view_z = -(camera.view * vec4<f32>(world, 1.0)).z;
	var slice = 0u;
	if (view_z >= params.grid.z) {
		let past = floor(log(view_z / params.grid.z) * params.grid.w);
		slice = 1u + u32(clamp(past, 0.0, f32(GRID_Z - 2u)));
	}
	let tile_x = u32(clamp(center.x * f32(GRID_X), 0.0, f32(GRID_X - 1u)));
	let tile_y = u32(clamp(center.y * f32(GRID_Y), 0.0, f32(GRID_Y - 1u)));
	let room = arrayLength(&light_grid) / (GRID_X * GRID_Y * GRID_Z);
	let first = ((slice * GRID_Y + tile_y) * GRID_X + tile_x) * room;

	let words = (u32(params.scale.z) + 31u) / 32u;
	var count = 0u;
	var reaching = 0u;
	for (var word = 0u; word < words; word++) {
		var bits = light_grid[first + word];
		count += countOneBits(bits);
		while (bits != 0u) {
			let light = lights[word * 32u + countTrailingZeros(bits)];
			bits &= bits - 1u;
			if (distance(light.position.xyz, world) < light.position.w) {
				reaching += 1u;
			}
		}
	}
	if (params.scale.y > 0.5) {
		return vec4<f32>(byte(count), byte(reaching), byte(1u), 1.0);
	}
	return vec4<f32>(ramp(f32(count) / params.scale.x), 1.0);
}
