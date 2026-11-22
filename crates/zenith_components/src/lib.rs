use bevy_ecs::{component::Component, resource::Resource};
use glam::{DVec3, Quat};
use serde::{Deserialize, Serialize};

/// The time of the frame. The world sets it before its systems run; a system
/// reads it as `Res<Time>`.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Time {
	/// Seconds since the previous frame.
	#[serde(alias = "Dt")]
	pub delta: f32,
	/// Seconds per fixed step.
	pub fixed_delta: f32,
	/// Seconds since the engine started.
	pub elapsed: f64,
	/// Frames since the engine started.
	pub frame: u64,
}

impl Default for Time {
	fn default() -> Self {
		Self {
			delta: 0.0,
			fixed_delta: 1.0 / 60.0,
			elapsed: 0.0,
			frame: 0,
		}
	}
}

impl Time {
	/// Call once per frame with the measured frame time.
	pub fn advance(&mut self, delta: f32) {
		self.delta = delta;
		self.elapsed += f64::from(delta);
		self.frame += 1;
	}
}

#[derive(Component, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Name {
	pub name: String,
}

#[derive(Component, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IsActive {
	pub active: bool,
}

#[derive(Component, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ExcludeFromBuild;

#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Transform {
	pub position: DVec3,
	pub orientation: Quat,
	pub scale: DVec3,
}

impl Default for Transform {
	fn default() -> Self {
		Self {
			position: DVec3::ZERO,
			orientation: Quat::IDENTITY,
			scale: DVec3::ONE,
		}
	}
}

// TODO: add anywhere "enabled" flag

impl IsActive {
	pub const fn new(active: bool) -> Self {
		Self { active }
	}

	/// An entity without this component counts as active.
	pub const fn is_active(&self) -> bool {
		self.active
	}
}
