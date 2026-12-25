// zenith-shader: Zenith/voxel_gaps 1
// How far the next thing is from each voxel, along the axis where it is farthest:
// a ray may jump over that many. An axis at a time, and the last step puts it
// together with the color.

import package::Zenith::probes::{VOXELS, VOXEL_COUNT};

struct Work {
	// x: the box.
	box: vec4<u32>,
}

@group(0) @binding(0) var<uniform> work: Work;
@group(0) @binding(1) var<storage, read> grid: array<u32>;
// Twice the voxels: what the first and the second step found.
@group(0) @binding(2) var<storage, read_write> gaps: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<vec2<u32>>;

// The farthest that is looked for.
const MOST: i32 = 7;

fn index_of(cell: vec3<i32>) -> u32 {
	return u32(cell.x + VOXELS.x * (cell.y + VOXELS.y * cell.z));
}

@compute @workgroup_size(8, 4, 8)
fn along_x(@builtin(global_invocation_id) id: vec3<u32>) {
	let cell = vec3<i32>(id);
	var gap = MOST;
	for (var i = 0; i < MOST; i++) {
		let a = cell.x - i;
		let b = cell.x + i;
		if ((a >= 0 && grid[2u * index_of(vec3<i32>(a, cell.yz))] != 0u)
			|| (b < VOXELS.x && grid[2u * index_of(vec3<i32>(b, cell.yz))] != 0u)) {
			gap = i;
			break;
		}
	}
	gaps[index_of(cell)] = u32(gap);
}

@compute @workgroup_size(8, 4, 8)
fn along_y(@builtin(global_invocation_id) id: vec3<u32>) {
	let cell = vec3<i32>(id);
	var gap = MOST;
	for (var i = 0; i < gap; i++) {
		if (cell.y >= i) {
			gap = min(gap, max(i, i32(gaps[index_of(cell - vec3<i32>(0, i, 0))])));
		}
		if (cell.y + i < VOXELS.y) {
			gap = min(gap, max(i, i32(gaps[index_of(cell + vec3<i32>(0, i, 0))])));
		}
	}
	gaps[VOXEL_COUNT + index_of(cell)] = u32(gap);
}

@compute @workgroup_size(8, 4, 8)
fn along_z(@builtin(global_invocation_id) id: vec3<u32>) {
	let cell = vec3<i32>(id);
	// What is outside of the box is not known: no jump goes there.
	let to_edge = min(cell + 1, VOXELS - cell);
	var gap = min(MOST, min(to_edge.x, min(to_edge.y, to_edge.z)));
	for (var i = 0; i < gap; i++) {
		if (cell.z >= i) {
			gap = min(gap, max(i, i32(gaps[VOXEL_COUNT + index_of(cell - vec3<i32>(0, 0, i))])));
		}
		if (cell.z + i < VOXELS.z) {
			gap = min(gap, max(i, i32(gaps[VOXEL_COUNT + index_of(cell + vec3<i32>(0, 0, i))])));
		}
	}
	let at = index_of(cell);
	let color = grid[2u * at] & 0xffffffu;
	result[work.box.x * VOXEL_COUNT + at] = vec2<u32>((u32(gap) << 24u) | color, grid[2u * at + 1u]);
}
