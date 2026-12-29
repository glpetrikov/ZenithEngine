use bevy_ecs::{entity::Entity, hierarchy::ChildOf, world::World};
use glam::Quat;
use gpui::App;
use zenith_components::{Name, Transform};
use zenith_renderer::{
	assets::builtin,
	components::{DirectionalLight, Model, PointLight, SpotLight},
};

use crate::{
	selection::Selection,
	undo::{self, Command},
	viewport::Viewport,
};

/// How far down from the horizon a new sun shines.
const SUN_TILT_DEGREES: f32 = 50.0;

/// What the Create menu can make.
#[derive(Clone, Copy)]
pub enum Kind {
	Empty,
	/// An index into `builtin::MESHES`.
	Mesh(usize),
	DirectionalLight,
	PointLight,
	SpotLight,
}

impl Kind {
	pub const fn label(self) -> &'static str {
		match self {
			Self::Empty => "Empty",
			Self::Mesh(index) => builtin::MESHES[index].1,
			Self::DirectionalLight => "Directional Light",
			Self::PointLight => "Point Light",
			Self::SpotLight => "Spot Light",
		}
	}
}

/// Spawns an entity of `kind` at the origin, under `parent` if given.
fn spawn(world: &mut World, kind: Kind, parent: Option<Entity>) -> Entity {
	let name = Name {
		name: kind.label().to_string(),
	};
	let mut entity = world.spawn((name, Transform::default()));
	match kind {
		Kind::Empty => {}
		Kind::Mesh(index) => {
			entity.insert(Model {
				mesh: builtin::MESHES[index].0,
				material: builtin::MATERIAL,
			});
		}
		Kind::DirectionalLight => {
			// It shines along its -Z: tilted down, or it would only graze the
			// ground.
			let tilt = Quat::from_rotation_x(-SUN_TILT_DEGREES.to_radians());
			entity.insert((
				DirectionalLight::default(),
				Transform {
					orientation: tilt,
					..Transform::default()
				},
			));
		}
		Kind::PointLight => {
			entity.insert(PointLight::default());
		}
		Kind::SpotLight => {
			entity.insert(SpotLight::default());
		}
	}
	if let Some(parent) = parent {
		entity.insert(ChildOf(parent));
	}
	entity.id()
}

/// Creating an entity as one undo step. The selection moves to it.
struct Create {
	viewport: gpui::Entity<Viewport>,
	kind: Kind,
	parent: Option<Entity>,
	spawned: Option<Entity>,
	selected_before: Option<Entity>,
}

impl Command for Create {
	fn name(&self) -> String {
		"Create".to_string()
	}

	fn apply(&mut self, cx: &mut App) {
		let (kind, parent) = (self.kind, self.parent);
		let spawned = self.viewport.update(cx, |viewport, _| {
			viewport.world_mut().map(|world| spawn(world.world_mut(), kind, parent))
		});
		self.spawned = spawned;
		cx.global_mut::<Selection>().0 = spawned;
	}

	fn revert(&mut self, cx: &mut App) {
		if let Some(entity) = self.spawned.take() {
			self.viewport.update(cx, |viewport, _| {
				if let Some(world) = viewport.world_mut() {
					world.world_mut().despawn(entity);
				}
			});
		}
		cx.global_mut::<Selection>().0 = self.selected_before;
	}
}

pub fn create(viewport: gpui::Entity<Viewport>, kind: Kind, parent: Option<Entity>, cx: &mut App) {
	let selected_before = cx.global::<Selection>().0;
	let cmd = Create {
		viewport,
		kind,
		parent,
		spawned: None,
		selected_before,
	};
	undo::execute(Box::new(cmd), cx);
}
