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
/// The most lights one cell keeps (the nearest ones, in the order of the
/// buffer, when there are more).
pub const MAX_PER_CLUSTER: u32 = 128;
/// The size of the list of a cell: its count and its lights.
pub const CELL_SIZE: u32 = MAX_PER_CLUSTER + 1;
/// The size of the grid buffer in bytes.
pub const GRID_BYTES: u64 = CELLS as u64 * CELL_SIZE as u64 * 4;

/// The farthest the slices go: past it, the last slice goes on.
pub const MAX_FAR: f32 = 500.0;

/// The depths the grid is cut at: `near`, and `far` limited by [`MAX_FAR`].
pub fn depth_range(near: f32, far: f32) -> (f32, f32) {
	let near = near.max(1e-4);
	(near, far.clamp(near * 2.0, MAX_FAR.max(near * 2.0)))
}

/// The slice a distance along the view direction is in (the same as the
/// shader works out).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
pub fn slice_of(distance: f32, near: f32, far: f32) -> u32 {
	let (near, far) = depth_range(near, far);
	let scale = GRID_Z as f32 / (far / near).ln();
	let slice = ((distance.max(near) / near).ln() * scale).floor();
	(slice.max(0.0) as u32).min(GRID_Z - 1)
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
	/// x: near; y: far (see [`depth_range`]).
	pub depth: [f32; 4],
}

impl ClusterUniform {
	pub fn new(proj: Mat4, view: Mat4, lights: u32, near: f32, far: f32) -> Self {
		let (near, far) = depth_range(near, far);
		Self {
			inv_proj: proj.inverse().to_cols_array_2d(),
			view: view.to_cols_array_2d(),
			grid: [GRID_X, GRID_Y, GRID_Z, lights],
			depth: [near, far, 0.0, 0.0],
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
	fn the_grid_is_about_two_megabytes() {
		assert_eq!(CELLS, 3456);
		const { assert!(GRID_BYTES < 2_000_000) };
	}
}
