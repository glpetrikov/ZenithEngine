//! The cascades of a directional light: the part of the view that has shadows
//! is cut into slices along the depth, and each slice has a square of the
//! shadow map of its own, so the near ones are sharp.
//!
//! A slice is covered by the sphere around it. The sphere is as large however
//! the camera is turned, and its center is moved to a whole texel of the map,
//! counted in `f64` from the origin of the world: the texels stay where they
//! are in the world when the camera moves, and the edges of the shadows do not
//! crawl.

use glam::{DVec3, Mat4, Vec3};

/// The most cascades a light has.
pub const MAX_CASCADES: usize = 4;

/// What of the camera the cascades are fitted to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
	/// In the world.
	pub position: DVec3,
	pub forward: Vec3,
	/// Half the size of what is seen, across and up: at a distance of 1 for a
	/// perspective camera, everywhere for an orthographic one.
	pub half: [f32; 2],
	pub perspective: bool,
	pub near: f32,
}

impl Eye {
	/// The camera of a uniform (`view` and `proj` of `CameraUniform`).
	pub fn new(position: DVec3, view: Mat4, proj: Mat4, near: f32) -> Self {
		Self {
			position,
			forward: -view.row(2).truncate(),
			half: [1.0 / proj.x_axis.x, 1.0 / proj.y_axis.y],
			// The w of a perspective projection is the depth, that of an
			// orthographic one is 1.
			perspective: proj.w_axis.w.abs() < 0.5,
			near,
		}
	}

	/// The sphere around what is seen between two depths: how deep its center
	/// is, and its radius.
	fn sphere(&self, near: f32, far: f32) -> (f32, f32) {
		let k2 = self.half[0].mul_add(self.half[0], self.half[1] * self.half[1]);
		if !self.perspective {
			let half = (far - near) * 0.5;
			return (near + half, half.mul_add(half, k2).sqrt());
		}
		// The center for which the near and the far corners are as far.
		let center = (f32::midpoint(far, near) * (1.0 + k2)).min(far);
		let radius = k2.mul_add(far * far, (far - center) * (far - center)).sqrt();
		(center, radius)
	}
}

/// How the cascades are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
	pub count: usize,
	/// The depth where the shadows end.
	pub distance: f32,
	/// 0: slices of the same depth, 1: each as many times deeper than the one
	/// before.
	pub split: f32,
	/// The share of a slice in which it goes over into the next one.
	pub blend: f32,
	/// The side of the square of a cascade in the map, in texels.
	pub texels: u32,
	/// Room around a slice, in world units, for the blur of the edges.
	pub margin: f32,
	/// How far in front of a slice (toward the light) the depth begins.
	pub caster_distance: f32,
}

/// One cascade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cascade {
	/// The space relative to the camera to the clip space of the square.
	pub view_proj: Mat4,
	/// The depth of the view where it ends.
	pub far: f32,
	/// The size of a texel in world units.
	pub texel: f32,
	/// Half the side of what it covers, and the length its depth goes over.
	pub half: f32,
	pub range: f32,
}

/// The depths where the slices end.
pub fn splits(near: f32, layout: &Layout) -> Vec<f32> {
	let count = layout.count.clamp(1, MAX_CASCADES);
	let far = layout.distance;
	let near = near.max(far * 0.002).min(far * 0.5);
	(1..=count)
		.map(|i| {
			let share = i as f32 / count as f32;
			let even = (far - near).mul_add(share, near);
			let steep = near * (far / near).powf(share);
			(steep - even).mul_add(layout.split, even)
		})
		.collect()
}

/// The cascades of a light that travels along `direction`.
pub fn fit(eye: &Eye, direction: Vec3, layout: &Layout) -> Vec<Cascade> {
	let direction = direction.try_normalize().unwrap_or(Vec3::NEG_Y);
	let up = if direction.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
	let right = direction.cross(up).normalize();
	let up = right.cross(direction);
	let layout = Layout {
		split: if eye.perspective { layout.split } else { 0.0 },
		..*layout
	};
	let mut start = if eye.perspective { 0.0 } else { eye.near };
	let mut last = start;
	let mut cascades = Vec::with_capacity(layout.count);
	for far in splits(eye.near, &layout) {
		let (depth, radius) = eye.sphere(start, far);
		// Rounded up, so the last digits of the sphere do not change the size
		// of a texel; and two texels to move the center in and to filter.
		let texels = layout.texels.max(16) as f32;
		let half = ((radius + layout.margin) * 16.0).ceil() / 16.0 * (texels / (texels - 8.0));
		let texel = 2.0 * half / texels;
		let center = eye.forward * depth;
		let world = eye.position + center.as_dvec3();
		let to_texel = |axis: Vec3| {
			let at = world.dot(axis.as_dvec3());
			let step = f64::from(texel);
			axis * ((at / step).floor().mul_add(step, -at) as f32)
		};
		let center = center + to_texel(right) + to_texel(up);
		let range = 2.0f32.mul_add(half, layout.caster_distance);
		let view =
			glam::camera::rh::view::look_at_mat4(center - direction * (half + layout.caster_distance), center, up);
		let proj = glam::camera::rh::proj::directx::orthographic(-half, half, -half, half, range, 0.0);
		cascades.push(Cascade {
			view_proj: proj * view,
			far,
			texel,
			half,
			range,
		});
		start = (far - last).mul_add(-layout.blend, far);
		last = far;
	}
	cascades
}

#[cfg(test)]
mod tests {
	use glam::Quat;

	use super::*;
	use crate::components::Projection;

	const LAYOUT: Layout = Layout {
		count: 4,
		distance: 100.0,
		split: 0.75,
		blend: 0.1,
		texels: 1024,
		margin: 0.1,
		caster_distance: 50.0,
	};

	fn eye(position: DVec3, rotation: Quat) -> Eye {
		let projection = Projection::default();
		let view = Mat4::from_quat(rotation.inverse());
		Eye::new(
			position,
			view,
			projection.reversed_matrix((1600, 900)),
			projection.near(),
		)
	}

	#[test]
	fn the_slices_grow_and_end_at_the_distance() {
		let splits = splits(0.1, &LAYOUT);
		assert_eq!(splits.len(), 4);
		assert!((splits[3] - 100.0).abs() < 1e-3, "{splits:?}");
		assert!(
			splits[1] - splits[0] > splits[0] && splits[3] - splits[2] > splits[2] - splits[1],
			"{splits:?}"
		);
	}

	/// The corners of what is seen at `depth`.
	fn corners(eye: &Eye, rotation: Quat, depth: f32) -> [Vec3; 4] {
		let scale = if eye.perspective { depth } else { 1.0 };
		[(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
			.map(|(x, y)| rotation * Vec3::new(x * eye.half[0] * scale, y * eye.half[1] * scale, -depth))
	}

	#[test]
	fn a_cascade_covers_its_slice() {
		for (yaw, pitch) in [(0.0, 0.0), (1.0, 0.4), (-2.5, -1.2)] {
			let rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
			let eye = eye(DVec3::new(5.0, 2.0, -3.0), rotation);
			let mut near = 0.1;
			for cascade in fit(&eye, Vec3::new(0.3, -1.0, 0.2), &LAYOUT) {
				for corner in [near, cascade.far]
					.into_iter()
					.flat_map(|depth| corners(&eye, rotation, depth))
				{
					let at = cascade.view_proj.project_point3(corner);
					assert!(
						at.x.abs() < 1.0 && at.y.abs() < 1.0 && (0.0..1.0).contains(&at.z),
						"{corner} is at {at}"
					);
				}
				near = cascade.far;
			}
		}
	}

	#[test]
	fn the_texels_stay_in_the_world_when_the_camera_moves_and_turns() {
		// Far from the origin, where an `f32` position has steps of a meter.
		let origin = DVec3::new(1.0e7, 300.0, -2.0e7);
		let light = Vec3::new(0.3, -1.0, 0.2);
		let point = origin + DVec3::new(1.0, 0.5, -4.0);
		// Where the point is inside of its texel.
		let phase = |position: DVec3, turn: f32| -> Vec<[f32; 2]> {
			fit(&eye(position, Quat::from_rotation_y(turn)), light, &LAYOUT)
				.iter()
				.map(|cascade| {
					let at = cascade.view_proj.project_point3((point - position).as_vec3());
					[at.x, at.y].map(|x| x.mul_add(0.5, 0.5) * 1024.0)
				})
				.collect()
		};
		let still = phase(origin, 0.0);
		for step in 1..20 {
			let moved = phase(
				origin + DVec3::new(0.0013, 0.0007, 0.0021) * f64::from(step),
				0.01 * step as f32,
			);
			for (a, b) in still.iter().zip(&moved) {
				for axis in 0..2 {
					let slid = (a[axis] - b[axis]).abs();
					let off = (slid - slid.round()).abs();
					assert!(off < 0.02, "step {step}: {a:?} and {b:?}");
				}
			}
		}
	}

	#[test]
	fn a_light_straight_down_and_one_with_no_direction_do_not_break() {
		for direction in [Vec3::NEG_Y, Vec3::Y, Vec3::ZERO] {
			for cascade in fit(&eye(DVec3::ZERO, Quat::IDENTITY), direction, &LAYOUT) {
				assert!(cascade.view_proj.is_finite(), "{direction}");
			}
		}
	}

	#[test]
	fn a_point_nearer_to_the_light_has_more_depth() {
		let cascades = fit(&eye(DVec3::ZERO, Quat::IDENTITY), Vec3::new(0.3, -1.0, 0.2), &LAYOUT);
		let depth = |y: f32| cascades[0].view_proj.project_point3(Vec3::new(0.0, y, -2.0)).z;
		assert!(depth(1.0) > depth(-1.0));
	}

	#[test]
	fn an_orthographic_camera_has_even_slices() {
		let projection = Projection::Orthographic {
			height: 10.0,
			near: 0.0,
			far: 100.0,
		};
		let eye = Eye::new(DVec3::ZERO, Mat4::IDENTITY, projection.reversed_matrix((100, 100)), 0.0);
		assert!(!eye.perspective);
		let cascades = fit(&eye, Vec3::NEG_Y, &LAYOUT);
		for corner in corners(&eye, Quat::IDENTITY, cascades[0].far) {
			let at = cascades[0].view_proj.project_point3(corner);
			assert!(at.x.abs() < 1.0 && at.y.abs() < 1.0, "{at}");
		}
	}
}
