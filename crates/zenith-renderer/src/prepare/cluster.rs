//! The grid the lights are sorted into.
//!
//! The view is cut into tiles on the screen and slices in depth, and every cell
//! has the list of the lights that reach it, so a pixel looks at a few lights,
//! not all of them.
//!
//! The numbers here are the twins of the ones in `common.wesl`; change both
//! together.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

/// Cells across the screen.
pub const GRID_X: u32 = 16;
/// Cells down the screen.
pub const GRID_Y: u32 = 9;
/// Slices in depth.
pub const GRID_Z: u32 = 24;
/// Cells in all.
pub const CELLS: u32 = GRID_X * GRID_Y * GRID_Z;
/// The grid holds a set of bits for each cell, a bit for a light: bit `i % 32`
/// of word `i / 32` is set if light `i` reaches the cell. So a cell has room
/// for every light and none is ever dropped.
///
/// The words a cell needs for `lights` lights.
pub const fn words_per_cell(lights: u32) -> u32 {
	lights.div_ceil(32)
}

/// The bytes of the grid that one light of room takes: a bit in every cell.
pub const BYTES_PER_LIGHT: u64 = CELLS as u64 / 8;

/// Whether a grid of `bytes` bytes has room for `lights` lights in every cell.
pub const fn grid_fits(bytes: u64, lights: u32) -> bool {
	bytes >= CELLS as u64 * 4 * words_per_cell(lights) as u64
}

/// The farthest the slices go: past it, the last slice goes on.
pub const MAX_FAR: f32 = 500.0;

/// Where the first slice ends.
///
/// It is one slice from the near plane to here, and the logarithm starts here:
/// with it from a near plane of 0.1 most of the
/// slices would be spent on the first metre, and the far ones would be metres
/// deep.
pub const FIRST_SLICE: f32 = 1.0;

/// The depths the grid is cut at: where the first slice ends
/// ([`FIRST_SLICE`], or the near plane if that is farther), and where the last
/// one starts to go on (`far`, limited by [`MAX_FAR`]).
pub fn depth_range(near: f32, far: f32) -> (f32, f32) {
	let first = near.max(FIRST_SLICE);
	(first, far.clamp(first * 2.0, MAX_FAR.max(first * 2.0)))
}

/// The slices per unit of `ln(distance)` past the first one.
pub fn slice_scale(near: f32, far: f32) -> f32 {
	let (first, far) = depth_range(near, far);
	(GRID_Z - 1) as f32 / (far / first).ln()
}

/// The slice a distance along the view direction is in (the same as the
/// shader works out).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
pub fn slice_of(distance: f32, near: f32, far: f32) -> u32 {
	let (first, _) = depth_range(near, far);
	if distance < first {
		return 0;
	}
	let slice = 1.0 + ((distance / first).ln() * slice_scale(near, far)).floor();
	(slice.max(1.0) as u32).min(GRID_Z - 1)
}

/// What the pass that sorts the lights is told (`Cluster` of
/// `light_cull.wesl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct ClusterUniform {
	pub inv_proj: [[f32; 4]; 4],
	/// The matrix from the world (relative to the camera) to the view.
	pub view: [[f32; 4]; 4],
	/// x, y, z: the grid; w: the number of lights.
	pub grid: [u32; 4],
	/// x: near; y: far; z: where the first slice ends (see [`depth_range`]).
	pub depth: [f32; 4],
}

impl ClusterUniform {
	pub fn new(proj: Mat4, view: Mat4, lights: u32, near: f32, far: f32) -> Self {
		let (first, far) = depth_range(near, far);
		Self {
			inv_proj: proj.inverse().to_cols_array_2d(),
			view: view.to_cols_array_2d(),
			grid: [GRID_X, GRID_Y, GRID_Z, lights],
			depth: [near.max(1e-4), far, first, 0.0],
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn slices_grow_with_the_distance_and_stay_in_the_grid() {
		let (near, far) = (0.1, 100.0);
		assert_eq!(slice_of(0.01, near, far), 0, "before the near plane");
		assert_eq!(slice_of(near, near, far), 0);
		assert_eq!(slice_of(0.99, near, far), 0, "one slice up to the first metre");
		assert_eq!(slice_of(1.01, near, far), 1);
		assert_eq!(slice_of(5.0, 5.0, far), 1, "a near plane past the first slice");
		assert_eq!(slice_of(1e6, near, far), GRID_Z - 1, "past the far one, the last");
		let mut last = 0;
		for i in 0..200 {
			let slice = slice_of(near * 1.05_f32.powi(i), near, far);
			assert!(slice >= last, "never goes back");
			last = slice;
		}
		assert_eq!(last, GRID_Z - 1);
	}

	#[test]
	fn a_grid_has_a_bit_for_each_light_in_each_cell() {
		assert_eq!(CELLS, 3456);
		assert_eq!(u64::from(CELLS) % 8, 0);
		assert!(grid_fits(4096 * BYTES_PER_LIGHT, 4096));
		assert!(!grid_fits(4096 * BYTES_PER_LIGHT, 4097));
		assert!(grid_fits(32 * BYTES_PER_LIGHT, 1));
		assert!(grid_fits(0, 0));
	}
}
