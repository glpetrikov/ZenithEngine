//! The depth convention of the renderer: reversed-Z.
//!
//! Depth is stored the other way round: the near plane is 1 and the far plane
//! is 0 (an infinite far plane in a perspective camera, so it is 0 only at
//! infinity). A float depth buffer has most of its precision near 0, and the
//! usual projection spends the precision near the camera, where it is not
//! needed; with reversed-Z the precision is where the far surfaces are, so
//! z-fighting goes away in almost every scene.
//!
//! Nothing else in the crate knows the convention: a pass that clears depth or
//! tests it uses these constants, and a shader that reads depth treats `0` as
//! the far plane.

/// What a depth buffer is cleared to: the far plane.
pub const CLEAR: f32 = 0.0;

/// The depth test of a surface: what is nearer or at the same depth wins.
pub const COMPARE: wgpu::CompareFunction = wgpu::CompareFunction::GreaterEqual;

/// The depth test of a surface that writes depth: only what is nearer wins.
pub const COMPARE_STRICT: wgpu::CompareFunction = wgpu::CompareFunction::Greater;

#[cfg(test)]
mod tests {
	use glam::Vec4;

	use crate::components::Projection;

	fn depth_of(matrix: glam::Mat4, distance: f32) -> f32 {
		let clip = matrix * Vec4::new(0.0, 0.0, -distance, 1.0);
		clip.z / clip.w
	}

	#[test]
	fn a_perspective_camera_gives_1_at_the_near_plane_and_goes_to_0_far_away() {
		let projection = Projection::Perspective {
			fov_y: 1.0,
			near: 0.1,
			far: 1000.0,
		};
		let matrix = projection.reversed_matrix((200, 100));
		assert!((depth_of(matrix, 0.1) - 1.0).abs() < 1e-5);
		assert!(depth_of(matrix, 1000.0) > 0.0 && depth_of(matrix, 1000.0) < 1e-3);
		assert!(depth_of(matrix, 1.0e9) >= 0.0);
		// Nearer is larger, everywhere.
		assert!(depth_of(matrix, 1.0) > depth_of(matrix, 2.0));
		assert!(depth_of(matrix, 2000.0) > depth_of(matrix, 4000.0));
	}

	#[test]
	fn an_orthographic_camera_gives_1_at_the_near_plane_and_0_at_the_far_plane() {
		let projection = Projection::Orthographic {
			height: 10.0,
			near: 1.0,
			far: 3.0,
		};
		let matrix = projection.reversed_matrix((100, 100));
		assert!((depth_of(matrix, 1.0) - 1.0).abs() < 1e-6);
		assert!(depth_of(matrix, 3.0).abs() < 1e-6);
		assert!((depth_of(matrix, 2.0) - 0.5).abs() < 1e-6);
	}

	#[test]
	fn two_surfaces_a_millimeter_apart_at_two_kilometers_have_different_depths() {
		let projection = Projection::Perspective {
			fov_y: 1.0,
			near: 0.1,
			far: 100_000.0,
		};
		let matrix = projection.reversed_matrix((100, 100));
		let (a, b) = (depth_of(matrix, 2000.0), depth_of(matrix, 2000.001));
		assert!(a > b, "{a} {b}");
		// The usual projection cannot tell them apart in a float buffer.
		let usual = projection.matrix((100, 100));
		let (a, b) = (depth_of(usual, 2000.0), depth_of(usual, 2000.001));
		assert!((a - b).abs() < 1e-6, "{a} {b}");
	}
}
