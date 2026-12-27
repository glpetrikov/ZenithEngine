//! Which level of detail of a model a view draws.
//!
//! The levels are meshes of the model named for it (`Tree_LOD0`, `Tree_LOD1`,
//! see [`lod_of`](crate::assets::import::mesh::lod_of)). The smaller the model
//! is on the screen, the further down the list
//! ([`ModelImport::lod_sizes`](crate::assets::import::mesh::ModelImport)) its
//! level is. A view draws one level of a model everywhere, in its shadows too:
//! a shadow from another shape would not fit the thing that casts it.

use glam::{DVec3, Vec3};

use super::{culling::transformed_box, draw_lists::Standing, views::PreparedView};
use crate::{
	cache::{Bounds, GpuMesh},
	prepare::InstanceData,
};

/// The eye that sees the models.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
	position: DVec3,
	/// The y scale of the projection.
	scale: f32,
	/// Things get smaller with the distance.
	perspective: bool,
}

impl Eye {
	pub const fn of(view: &PreparedView) -> Self {
		let proj = &view.uniform.proj;
		Self {
			position: view.position,
			scale: proj[1][1],
			// An orthographic matrix has 1 in the corner, a perspective one 0.
			perspective: proj[3][3] == 0.0,
		}
	}

	/// How much of the height of the view the sphere around the model covers;
	/// more than all of it for one the camera is inside of.
	fn size(&self, bounds: Bounds, stands: Standing) -> f32 {
		let model = InstanceData::model_matrix(stands, self.position);
		let (center, half) = transformed_box(model, bounds);
		let radius = half.length();
		if !self.perspective {
			return radius * self.scale;
		}
		let distance = center.distance(Vec3::ZERO);
		if distance > radius {
			radius * self.scale / distance
		} else {
			f32::INFINITY
		}
	}

	/// The level of `mesh` for this eye. The size is that of the model at rest,
	/// so a move of its arms does not change it.
	pub fn level(&self, mesh: &GpuMesh, stands: Standing) -> u8 {
		if !mesh.has_levels() {
			return 0;
		}
		level_at(&mesh.lod_sizes, self.size(mesh.bounds, stands))
	}
}

/// The level of a model that covers `size` of the height of the view.
fn level_at(sizes: &[f32], size: f32) -> u8 {
	let level = sizes.iter().take_while(|begins| size < **begins).count();
	u8::try_from(level).unwrap_or(u8::MAX - 1)
}

#[cfg(test)]
mod tests {
	use glam::Mat3;

	use super::*;

	#[test]
	fn a_smaller_model_is_at_a_later_level() {
		let sizes = [0.5, 0.2, 0.1];
		let levels = [f32::INFINITY, 0.6, 0.5, 0.4, 0.15, 0.01].map(|size| level_at(&sizes, size));
		assert_eq!(levels, [0, 0, 0, 1, 2, 3]);
		assert_eq!(level_at(&sizes, f32::NAN), 0, "what has no size is drawn whole");
	}

	#[test]
	fn the_size_is_a_share_of_the_height_of_the_view() {
		let bounds = ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
		let at = |z: f64| Standing {
			position: DVec3::new(0.0, 0.0, z),
			linear: Mat3::IDENTITY,
		};
		// 90 degrees: at 10 m the view is 20 m high.
		let mut eye = Eye {
			position: DVec3::ZERO,
			scale: 1.0,
			perspective: true,
		};
		assert!((eye.size(bounds, at(-10.0)) - 0.1).abs() < 1e-6);
		assert!(eye.size(bounds, at(-0.5)).is_infinite());
		// Flat: 8 m high, however far away.
		eye.perspective = false;
		eye.scale = 0.25;
		assert!((eye.size(bounds, at(-10.0)) - 0.25).abs() < 1e-6);
		assert!((eye.size(bounds, at(-900.0)) - 0.25).abs() < 1e-6);
	}
}
