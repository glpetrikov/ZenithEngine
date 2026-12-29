//! The editor camera: orbits a pivot, flies while the right button is held.

use bevy_ecs::prelude::*;
use glam::{DVec3, EulerRot, Quat, Vec2, Vec3};
use zenith_input::{Input, ZKeyCode, ZMouseButton};
use zenith_renderer::extract::{ExtraViews, ViewSource};
use zenith_world::Time;

use super::scene::CAMERA;

/// The camera sits `distance` behind `pivot`. Flying moves the pivot along,
/// so orbit and fly share one state and need no modes.
#[derive(Resource, Debug)]
pub struct EditorCamera {
	pub pivot: DVec3,
	/// Turn around the world Y axis, radians.
	pub yaw: f32,
	/// Tilt, radians, kept inside +-89 degrees.
	pub pitch: f32,
	pub distance: f64,
	/// Fly speed, metres per second.
	pub speed: f32,
	/// Radians per pixel of mouse movement.
	pub sensitivity: f32,
}

impl Default for EditorCamera {
	fn default() -> Self {
		Self {
			pivot: DVec3::new(0.0, 0.5, 0.0),
			yaw: 0.0,
			pitch: -0.45,
			distance: 4.5,
			speed: 5.0,
			sensitivity: 0.005,
		}
	}
}

impl EditorCamera {
	/// A camera that stands at `position` and looks along the -Z of `rotation`.
	/// It has no roll.
	pub fn at(position: DVec3, rotation: Quat) -> Self {
		let (yaw, pitch, _) = rotation.to_euler(EulerRot::YXZ);
		let mut camera = Self {
			yaw,
			pitch,
			..Self::default()
		};
		camera.pivot = position - (camera.rotation() * Vec3::Z).as_dvec3() * camera.distance;
		camera
	}

	/// The camera looks along its -Z.
	pub fn rotation(&self) -> Quat {
		Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch)
	}

	pub fn position(&self) -> DVec3 {
		self.pivot + (self.rotation() * Vec3::Z).as_dvec3() * self.distance
	}

	/// Orbit: turns around the pivot.
	fn orbit(&mut self, delta: Vec2) {
		self.yaw -= delta.x * self.sensitivity;
		let limit = 89f32.to_radians();
		self.pitch = (self.pitch - delta.y * self.sensitivity).clamp(-limit, limit);
	}

	/// Look around: turns in place, the pivot moves instead.
	fn look(&mut self, delta: Vec2) {
		let position = self.position();
		self.orbit(delta);
		self.pivot = position - (self.rotation() * Vec3::Z).as_dvec3() * self.distance;
	}
}

/// Moves the editor camera from the input and puts it into its view.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn editor_camera(
	input: Res<'_, Input>,
	time: Res<'_, Time>,
	mut camera: ResMut<'_, EditorCamera>,
	mut views: ResMut<'_, ExtraViews>,
) {
	let delta = input.mouse_delta();
	let scroll = input.scroll().y;
	let alt = input.is_key_pressed(ZKeyCode::LeftAlt) || input.is_key_pressed(ZKeyCode::RightAlt);
	let held = |key| if input.is_key_pressed(key) { 1.0 } else { 0.0 };

	if alt && input.is_mouse_pressed(ZMouseButton::Left) {
		camera.orbit(delta);
	} else if alt && input.is_mouse_pressed(ZMouseButton::Right) {
		let factor = (1.0 + f64::from(delta.y) * 0.01).max(0.1);
		camera.distance = (camera.distance * factor).clamp(0.05, 10_000.0);
	} else if input.is_mouse_pressed(ZMouseButton::Right) {
		// Fly: look with the mouse, WASD to move, Q/E down and up.
		camera.look(delta);
		if scroll != 0.0 {
			camera.speed = (camera.speed * 1.2f32.powf(scroll)).clamp(0.1, 500.0);
		}
		let rotation = camera.rotation();
		let direction = rotation * Vec3::NEG_Z * (held(ZKeyCode::W) - held(ZKeyCode::S))
			+ rotation * Vec3::X * (held(ZKeyCode::D) - held(ZKeyCode::A))
			+ Vec3::Y * (held(ZKeyCode::E) - held(ZKeyCode::Q));
		let fast = 1.0 + 2.0 * held(ZKeyCode::LeftShift);
		let step = direction.normalize_or_zero() * camera.speed * fast * time.delta;
		camera.pivot += step.as_dvec3();
	} else if input.is_mouse_pressed(ZMouseButton::Middle) {
		// Pan: the scene follows the cursor, faster when far away.
		let scale = camera.distance as f32 * 0.002;
		let shift = camera.rotation() * Vec3::new(-delta.x, delta.y, 0.0) * scale;
		camera.pivot += shift.as_dvec3();
	} else if scroll != 0.0 {
		camera.distance = (camera.distance * 0.85f64.powf(f64::from(scroll))).clamp(0.05, 10_000.0);
	}

	for view in &mut views.0 {
		if matches!(view.source, ViewSource::Host(id) if id == CAMERA) {
			view.position = camera.position();
			view.rotation = camera.rotation();
		}
	}
}
