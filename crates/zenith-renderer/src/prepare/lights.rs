//! The lights of a view, as the shaders read them (`Lights` of
//! `common.wesl`).
//!
//! Positions are relative to the camera, like everything the GPU sees. The
//! directional lights are few and go in the uniform buffer; the point and spot
//! lights go in a storage buffer ([`GpuLight`]) of a size the graph chooses,
//! and the clustered pass hands each pixel the ones that reach it.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec3};

use crate::extract::ExtractedLights;

/// The most directional lights a view is lit by.
pub const MAX_DIRECTIONAL: usize = 4;
/// How many point and spot lights a view has room for, if the graph does not
/// say.
pub const DEFAULT_MAX_LIGHTS: usize = 1024;

/// A directional light on the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct DirectionalGpu {
	/// The way the light travels (xyz); w is how strong it is in the fog.
	pub direction: [f32; 4],
	/// Color times illuminance; w is 1 for the light that casts the shadow.
	pub color: [f32; 4],
}

/// A point or a spot light on the GPU: 64 bytes, 4 vectors.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuLight {
	/// Relative to the camera; w is the range.
	pub position: [f32; 4],
	/// Color times intensity; w is 0 for a point light, 1 for a spot light.
	pub color: [f32; 4],
	/// The way a spot light shines (xyz); w is the cosine of its outer angle.
	pub direction: [f32; 4],
	/// x is the cosine of the inner angle of a spot light, y the place of a
	/// light with shadows among those (from 1, the nearest first), or 0, z how
	/// strong it is in the fog.
	pub params: [f32; 4],
}

/// The uniform buffer of the lights of a view.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct LightsUniform {
	/// The ambient light that does not come from the environment (rgb).
	pub ambient: [f32; 4],
	/// The number of directional lights, then of point and spot lights (the
	/// ones in the storage buffer).
	pub counts: [u32; 4],
	pub directional: [DirectionalGpu; MAX_DIRECTIONAL],
}

impl Default for LightsUniform {
	fn default() -> Self {
		Self::zeroed()
	}
}

impl LightsUniform {
	/// The directional lights of the frame as a camera sees them, and the
	/// point and spot lights of it (the nearest `capacity` of them when there
	/// are more), which go in the storage buffer.
	#[allow(clippy::cast_possible_truncation)] // the counts are small
	pub fn build(lights: &ExtractedLights, camera: DVec3, ambient: [f32; 3], capacity: usize) -> (Self, Vec<GpuLight>) {
		let mut uniform = Self {
			ambient: [ambient[0], ambient[1], ambient[2], 0.0],
			..Self::zeroed()
		};
		let mut shadow_given = false;
		for (slot, light) in uniform.directional.iter_mut().zip(&lights.directional) {
			let cast = light.shadows && !shadow_given;
			shadow_given |= cast;
			let direction = light.direction.normalize_or_zero();
			let color = Vec3::from(light.color) * light.illuminance;
			*slot = DirectionalGpu {
				direction: [direction.x, direction.y, direction.z, light.volumetric],
				color: [color.x, color.y, color.z, f32::from(u8::from(cast))],
			};
		}
		uniform.counts[0] = lights.directional.len().min(MAX_DIRECTIONAL) as u32;

		// (distance squared, the light), the nearest first.
		let mut all: Vec<(f64, GpuLight)> = Vec::with_capacity(lights.point.len() + lights.spot.len());
		for light in &lights.point {
			let position = (light.position - camera).as_vec3();
			let color = Vec3::from(light.color) * light.intensity;
			all.push((
				(light.position - camera).length_squared(),
				GpuLight {
					position: [position.x, position.y, position.z, light.range],
					color: [color.x, color.y, color.z, 0.0],
					params: [0.0, f32::from(u8::from(light.shadows)), light.volumetric, 0.0],
					..GpuLight::zeroed()
				},
			));
		}
		for light in &lights.spot {
			let position = (light.position - camera).as_vec3();
			let color = Vec3::from(light.color) * light.intensity;
			let direction = light.direction.normalize_or_zero();
			all.push((
				(light.position - camera).length_squared(),
				GpuLight {
					position: [position.x, position.y, position.z, light.range],
					color: [color.x, color.y, color.z, 1.0],
					direction: [direction.x, direction.y, direction.z, light.outer_angle.cos()],
					params: [
						light.inner_angle.cos(),
						f32::from(u8::from(light.shadows)),
						light.volumetric,
						0.0,
					],
				},
			));
		}
		if all.len() > capacity {
			all.sort_by(|a, b| a.0.total_cmp(&b.0));
			all.truncate(capacity);
		}
		let mut gpu: Vec<GpuLight> = all.into_iter().map(|(_, light)| light).collect();
		number_shadowed(&mut gpu);
		uniform.counts[1] = gpu.len() as u32;
		(uniform, gpu)
	}

	/// The way the light that casts the shadow travels.
	pub fn shadow_direction(&self) -> Option<Vec3> {
		self.directional
			.iter()
			.take(self.counts[0] as usize)
			.find(|light| light.color[3] > 0.5)
			.map(|light| Vec3::new(light.direction[0], light.direction[1], light.direction[2]))
	}
}

/// Numbers the lights that ask for a shadow, the nearest to the camera first:
/// the shadow atlas serves them in that order while it has room.
#[allow(clippy::cast_precision_loss)] // there are fewer than 2^24 lights
fn number_shadowed(lights: &mut [GpuLight]) {
	// How far the camera is from the light, or from where it ends.
	let distance = |light: &GpuLight| Vec3::from_slice(&light.position[..3]).length() - light.position[3];
	let mut shadowed: Vec<&mut GpuLight> = lights.iter_mut().filter(|light| light.params[1] > 0.5).collect();
	shadowed.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
	for (i, light) in shadowed.into_iter().enumerate() {
		light.params[1] = (i + 1) as f32;
	}
}

/// The lights that ask for a shadow, in the order of their numbers.
pub fn shadowed(lights: &[GpuLight]) -> Vec<GpuLight> {
	let mut shadowed: Vec<GpuLight> = lights.iter().filter(|light| light.params[1] > 0.5).copied().collect();
	shadowed.sort_by(|a, b| a.params[1].total_cmp(&b.params[1]));
	shadowed
}

#[cfg(test)]
mod tests {
	use bevy_ecs::entity::Entity;

	use super::*;
	use crate::extract::{ExtractedDirectionalLight, ExtractedPointLight, ExtractedSpotLight};

	fn sun(shadows: bool) -> ExtractedDirectionalLight {
		ExtractedDirectionalLight {
			entity: Entity::PLACEHOLDER,
			direction: Vec3::NEG_Y,
			color: [1.0, 0.5, 0.0],
			illuminance: 2.0,
			shadows,
			volumetric: 1.0,
		}
	}

	fn lamp(x: f64) -> ExtractedPointLight {
		ExtractedPointLight {
			entity: Entity::PLACEHOLDER,
			position: DVec3::new(x, 0.0, 0.0),
			color: [1.0; 3],
			intensity: 1.0,
			range: 10.0,
			shadows: false,
			volumetric: 1.0,
		}
	}

	#[test]
	fn the_lights_with_shadows_are_numbered_from_the_nearest() {
		let lights = ExtractedLights {
			point: [30.0, 5.0, 20.0, 1.0]
				.into_iter()
				.map(|x| ExtractedPointLight {
					shadows: x > 2.0,
					..lamp(x)
				})
				.collect(),
			..ExtractedLights::default()
		};
		let (_, gpu) = LightsUniform::build(&lights, DVec3::ZERO, [0.0; 3], 16);
		let numbers: Vec<f32> = gpu.iter().map(|light| light.params[1]).collect();
		assert_eq!(numbers, [3.0, 1.0, 2.0, 0.0]);
		let order: Vec<f32> = shadowed(&gpu).iter().map(|light| light.position[0]).collect();
		assert_eq!(order, [5.0, 20.0, 30.0]);
	}

	#[test]
	fn the_first_light_that_asks_for_a_shadow_casts_it() {
		let lights = ExtractedLights {
			directional: vec![sun(false), sun(true), sun(true)],
			..ExtractedLights::default()
		};
		let (uniform, gpu) = LightsUniform::build(&lights, DVec3::ZERO, [0.1; 3], 16);
		assert_eq!(uniform.counts[0], 3);
		assert_eq!(gpu.len(), 0);
		let flags: Vec<f32> = uniform.directional.iter().map(|light| light.color[3]).collect();
		assert_eq!(flags, [0.0, 1.0, 0.0, 0.0]);
		assert_eq!(uniform.directional[0].color[..3], [2.0, 1.0, 0.0]);
		assert_eq!(uniform.shadow_direction(), Some(Vec3::NEG_Y));
	}

	#[test]
	fn point_lights_are_relative_to_the_camera_and_the_nearest_are_kept() {
		let lights = ExtractedLights {
			point: (0..20).map(|i| lamp(100.0 - f64::from(i))).collect(),
			..ExtractedLights::default()
		};
		let (uniform, gpu) = LightsUniform::build(&lights, DVec3::new(100.0, 0.0, 0.0), [0.0; 3], 16);
		assert_eq!(uniform.counts[1], 16);
		assert_eq!(gpu.len(), 16);
		assert_eq!(gpu[0].position[0], 0.0, "the nearest is at the camera");
		assert_eq!(gpu[15].position[0], -15.0, "16 of 20, the farthest 4 dropped");
	}

	#[test]
	fn a_spot_light_carries_its_cone() {
		let lights = ExtractedLights {
			spot: vec![ExtractedSpotLight {
				entity: Entity::PLACEHOLDER,
				position: DVec3::new(0.0, 5.0, 0.0),
				direction: Vec3::NEG_Y,
				color: [1.0; 3],
				intensity: 2.0,
				range: 8.0,
				inner_angle: 0.0,
				outer_angle: std::f32::consts::FRAC_PI_3,
				shadows: false,
				volumetric: 1.0,
			}],
			..ExtractedLights::default()
		};
		let (uniform, gpu) = LightsUniform::build(&lights, DVec3::ZERO, [0.0; 3], 16);
		assert_eq!(uniform.counts[1], 1);
		assert_eq!(gpu[0].color, [2.0, 2.0, 2.0, 1.0], "w marks a spot light");
		assert_eq!(gpu[0].direction[..3], [0.0, -1.0, 0.0]);
		assert!((gpu[0].direction[3] - 0.5).abs() < 1e-6, "the cosine of 60 degrees");
		assert_eq!(gpu[0].params[0], 1.0, "the cosine of 0");
	}

	#[test]
	fn a_light_is_64_bytes() {
		assert_eq!(size_of::<GpuLight>(), 64);
	}
}
