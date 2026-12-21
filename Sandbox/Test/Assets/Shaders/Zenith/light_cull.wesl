// zenith-shader: Zenith/light_cull 3
// Sorts the point and spot lights into the cells of the grid (see
// `prepare/cluster.rs`): one thread per cell works out the box of the cell in
// view space and marks the lights whose range reaches it.
//
// Group 0: the numbers of the pass, the lights, the grid it fills. For each
// cell the grid has a bit for every light: bit `i % 32` of word `i / 32` is
// set if light `i` reaches the cell. No light is ever dropped.

import package::Zenith::common::{GpuLight, GRID_X, GRID_Y, GRID_Z};

struct Cluster {
	inv_proj: mat4x4<f32>,
	view: mat4x4<f32>,
	// x, y, z: the grid; w: the number of lights.
	grid: vec4<u32>,
	// x: near; y: far; z: where the first slice ends.
	depth: vec4<f32>,
}

@group(0) @binding(0) var<uniform> cluster: Cluster;
@group(0) @binding(1) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(2) var<storage, read_write> grid: array<u32>;

// The point of the view space at `ndc` (x and y, then the depth in 0..1,
// 1 at the near plane).
fn unproject(x: f32, y: f32, z: f32) -> vec3<f32> {
	let p = cluster.inv_proj * vec4<f32>(x, y, z, 1.0);
	return p.xyz / p.w;
}

// Where the line through the near plane at (x, y) meets the plane `-distance`
// along the view direction (the same for a perspective and an orthographic
// view).
fn at_depth(x: f32, y: f32, distance: f32) -> vec3<f32> {
	let a = unproject(x, y, 1.0);
	let b = unproject(x, y, 0.5);
	let t = (-distance - a.z) / (b.z - a.z);
	return a + (b - a) * t;
}

// The distance along the view direction at which slice `k` starts.
fn slice_start(k: u32) -> f32 {
	// One slice from the near plane to `first`, the rest by the logarithm.
	let near = cluster.depth.x;
	let far = cluster.depth.y;
	let first = cluster.depth.z;
	if (k == 0u) {
		return near;
	}
	if (k >= GRID_Z) {
		// Past the last slice: it goes on.
		return 1.0e6;
	}
	return first * pow(far / first, f32(k - 1u) / f32(GRID_Z - 1u));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
	let cell = id.x;
	if (cell >= GRID_X * GRID_Y * GRID_Z) {
		return;
	}
	let tile_x = cell % GRID_X;
	let tile_y = (cell / GRID_X) % GRID_Y;
	let slice = cell / (GRID_X * GRID_Y);

	// The edges of the tile in ndc: y goes up there, down on the screen.
	let x0 = -1.0 + 2.0 * f32(tile_x) / f32(GRID_X);
	let x1 = -1.0 + 2.0 * f32(tile_x + 1u) / f32(GRID_X);
	let y0 = 1.0 - 2.0 * f32(tile_y + 1u) / f32(GRID_Y);
	let y1 = 1.0 - 2.0 * f32(tile_y) / f32(GRID_Y);
	let d0 = slice_start(slice);
	let d1 = slice_start(slice + 1u);

	var low = vec3<f32>(1.0e30);
	var high = vec3<f32>(-1.0e30);
	for (var i = 0u; i < 8u; i++) {
		var x = x0;
		if ((i & 1u) != 0u) {
			x = x1;
		}
		var y = y0;
		if ((i & 2u) != 0u) {
			y = y1;
		}
		var d = d0;
		if ((i & 4u) != 0u) {
			d = d1;
		}
		let p = at_depth(x, y, d);
		low = min(low, p);
		high = max(high, p);
	}

	// The room of a cell, and how much of it the lights of this frame use.
	let start = cell * (arrayLength(&grid) / (GRID_X * GRID_Y * GRID_Z));
	let words = (cluster.grid.w + 31u) / 32u;
	for (var word = 0u; word < words; word++) {
		var bits = 0u;
		let first = word * 32u;
		for (var i = first; i < min(first + 32u, cluster.grid.w); i++) {
			let light = lights[i];
			let center = (cluster.view * vec4<f32>(light.position.xyz, 1.0)).xyz;
			let radius = light.position.w;
			// The distance from the center to the box, squared.
			let outside = max(low - center, vec3<f32>(0.0)) + max(center - high, vec3<f32>(0.0));
			if (dot(outside, outside) <= radius * radius) {
				bits |= 1u << (i - first);
			}
		}
		grid[start + word] = bits;
	}
}
