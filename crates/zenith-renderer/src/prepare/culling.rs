//! Frustum culling: the models a view cannot see are left out of its draw
//! lists.
//!
//! The test is a box against the six planes of the view. It is conservative:
//! a model that touches the frustum, or that has no known bounds yet, is kept.

use glam::{Mat4, Vec3, Vec4};

/// The planes of a view frustum, pointing inward: a point is inside when
/// `dot(normal, point) + d >= 0` for every plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frustum {
	planes: [Vec4; 6],
}

impl Frustum {
	/// The frustum of a clip matrix (`view_proj`), in the space the matrix
	/// takes. The depth is Direct3D style, `0..=w`, and either way round: the
	/// reversed one the renderer uses has no far plane (it is at infinity),
	/// and that plane is left out.
	pub fn from_view_proj(view_proj: Mat4) -> Self {
		let (x, y, z, w) = (view_proj.row(0), view_proj.row(1), view_proj.row(2), view_proj.row(3));
		Self {
			planes: [
				normalized(w + x),
				normalized(w - x),
				normalized(w + y),
				normalized(w - y),
				normalized(z),
				normalized(w - z),
			],
		}
	}

	/// The same without the near plane: what is in front of it counts as
	/// inside.
	#[must_use]
	pub const fn without_near(mut self) -> Self {
		self.planes[5] = Vec4::ZERO;
		self
	}

	/// Whether a box (a center and half the size on each axis) is at least
	/// partly inside.
	pub fn intersects_box(&self, center: Vec3, half: Vec3) -> bool {
		self.planes.iter().all(|plane| {
			let normal = plane.truncate();
			// The corner of the box that lies the furthest along the normal.
			normal.dot(center) + normal.abs().dot(half) + plane.w >= 0.0
		})
	}
}

/// A plane with a unit normal. A plane without a direction (the far plane of
/// an infinite projection) becomes all zeros, and every box passes it.
fn normalized(plane: Vec4) -> Vec4 {
	let length = plane.truncate().length();
	if length > 1.0e-6 { plane / length } else { Vec4::ZERO }
}

/// The box around a box of a model: its center and half the size, in the
/// space `model` leads to.
pub fn transformed_box(model: Mat4, (min, max): ([f32; 3], [f32; 3])) -> (Vec3, Vec3) {
	let (min, max) = (Vec3::from(min), Vec3::from(max));
	let center = model.transform_point3((min + max) * 0.5);
	let half = (max - min) * 0.5;
	let linear = glam::Mat3::from_mat4(model);
	let abs = glam::Mat3::from_cols(linear.x_axis.abs(), linear.y_axis.abs(), linear.z_axis.abs());
	(center, abs * half)
}

#[cfg(test)]
mod tests {
	use glam::Quat;

	use super::*;
	use crate::components::Projection;

	/// The view of the camera at the origin, looking down -Z: the same
	/// matrices as the camera uniform.
	fn frustum() -> Frustum {
		let projection = Projection::Perspective {
			fov_y: 90.0_f32.to_radians(),
			near: 0.1,
			far: 100.0,
		};
		Frustum::from_view_proj(projection.reversed_matrix((1600, 900)) * Mat4::from_quat(Quat::IDENTITY))
	}

	fn visible(at: Vec3, half: f32) -> bool {
		frustum().intersects_box(at, Vec3::splat(half))
	}

	#[test]
	fn a_box_in_front_is_seen() {
		assert!(visible(Vec3::new(0.0, 0.0, -10.0), 1.0));
	}

	#[test]
	fn a_box_behind_the_camera_is_not() {
		assert!(!visible(Vec3::new(0.0, 0.0, 10.0), 1.0));
	}

	#[test]
	fn a_box_far_to_the_side_is_not() {
		assert!(!visible(Vec3::new(50.0, 0.0, -10.0), 1.0));
		assert!(!visible(Vec3::new(0.0, -50.0, -10.0), 1.0));
	}

	#[test]
	fn a_box_that_touches_the_edge_is_kept() {
		// The right plane is at x = 10 * aspect there (the half angle is 45
		// degrees on Y), so a wide box that starts inside still counts.
		assert!(visible(Vec3::new(18.0, 0.0, -10.0), 2.0));
	}

	#[test]
	fn a_box_that_surrounds_the_camera_is_seen() {
		assert!(visible(Vec3::ZERO, 5.0));
	}

	#[test]
	fn the_far_end_is_at_infinity() {
		// The projection says far = 100, the reversed one has no far plane:
		// distance culling is a separate step.
		assert!(visible(Vec3::new(0.0, 0.0, -5000.0), 1.0));
	}

	#[test]
	fn a_rotated_model_has_a_larger_box() {
		let model = Mat4::from_quat(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4));
		let (center, half) = transformed_box(model, ([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]));
		assert_eq!(center, Vec3::ZERO);
		assert!((half.x - 2.0_f32.sqrt()).abs() < 1.0e-5);
		assert!((half.z - 1.0).abs() < 1.0e-5);
	}

	#[test]
	fn an_orthographic_view_cuts_to_its_box() {
		let projection = Projection::Orthographic {
			height: 10.0,
			near: 0.1,
			far: 50.0,
		};
		let frustum = Frustum::from_view_proj(projection.reversed_matrix((1000, 1000)));
		assert!(frustum.intersects_box(Vec3::new(0.0, 0.0, -10.0), Vec3::ONE));
		assert!(
			!frustum.intersects_box(Vec3::new(0.0, 0.0, -80.0), Vec3::ONE),
			"beyond far"
		);
		assert!(
			!frustum.intersects_box(Vec3::new(20.0, 0.0, -10.0), Vec3::ONE),
			"to the side"
		);
	}
}
