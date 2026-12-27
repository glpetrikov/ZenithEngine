//! From the clips of a model on disk to the picture: the animation and the
//! renderer in one world, as a game has them.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../zenith-renderer/tests/common/mod.rs"]
mod common;
#[path = "../../zenith-renderer/tests/common/rigged.rs"]
mod rigged;

use bevy_ecs::entity::Entity;
use common::{Scene, id_of};
use glam::{DVec3, Quat};
use zenith_animation::Animator;
use zenith_components::{Time, Transform};
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::ops,
	components::{DirectionalLight, Model},
};

/// The arm playing `clip` on a floor in the sun.
fn playing(clip: &str) -> Option<(Scene, Entity)> {
	let mut mesh = None;
	let mut scene = Scene::with_own_assets(|project, registry, sources| {
		let file = sources.join("Arm.glb");
		std::fs::write(&file, rigged::arm()).expect("write the model");
		let folder = ZPath::new("Assets://").expect("a path");
		ops::import_model(project, registry, &file, &folder).expect("import it");
		mesh = Some(id_of(registry, "Assets://Arm.zenithmodel"));
	})?;
	zenith_animation::install(&mut scene.world);
	zenith_animation::add_systems(&mut scene.render);
	scene.look(DVec3::new(0.0, 1.6, 5.0), 0.0, -0.1);
	scene.spawn_box(DVec3::new(0.0, -0.1, 0.0), DVec3::new(12.0, 0.2, 12.0));
	let model = Model {
		mesh: mesh?,
		material: scene.material,
	};
	let world = scene.world.world_mut();
	world.spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9),
			..Transform::default()
		},
	));
	let entity = world.spawn((model, Animator::new(clip), Transform::default())).id();
	// The assets load, and the clock stands still.
	scene.render_frames(30);
	Some((scene, entity))
}

/// Lets `frames` of 1/50 s go by.
fn go_on(scene: &mut Scene, frames: usize) {
	for _ in 0..frames {
		scene.world.world_mut().resource_mut::<Time>().advance(0.02);
		scene.render_frames(1);
	}
}

/// How many pixels differ by more than a little.
fn changed(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
	a.iter()
		.zip(b)
		.filter(|(a, b)| (0..3).any(|at| a[at].abs_diff(b[at]) > 12))
		.count()
}

#[test]
fn a_clip_moves_the_picture_and_comes_back() {
	let Some((mut scene, _)) = playing("Bend") else {
		return;
	};
	let start = scene.image();
	scene.render_frames(4);
	assert_eq!(changed(&start, &scene.image()), 0, "the clock stands still");
	go_on(&mut scene, 50);
	let moved = changed(&start, &scene.image());
	assert!(moved > 150, "{moved}");
	// The clip is 2 s long, and it goes over and over.
	go_on(&mut scene, 50);
	let left = changed(&start, &scene.image());
	assert!(left < 10, "{left}");
}

#[test]
fn root_motion_takes_the_entity_along() {
	let Some((mut scene, entity)) = playing("Walk") else {
		return;
	};
	with_root_motion(&mut scene, entity);
	let start = scene.image();
	go_on(&mut scene, 25);
	let place = scene.world.world().get::<Transform>(entity).expect("a place").position;
	assert!((place - DVec3::X).length() < 0.05, "{place}");
	let moved = changed(&start, &scene.image());
	assert!(moved > 150, "{moved}");
}

fn with_root_motion(scene: &mut Scene, entity: Entity) {
	scene
		.world
		.world_mut()
		.get_mut::<Animator>(entity)
		.expect("the animator")
		.root_motion = true;
}

/// Writes `target/tmp/walk.png`: the arm as it walks past.
#[test]
#[ignore = "a picture to look at"]
fn write_walk_pictures() {
	let Some((mut scene, entity)) = playing("Walk") else {
		return;
	};
	with_root_motion(&mut scene, entity);
	scene.resize((320, 320));
	let mut pictures = Vec::new();
	for _ in 0..5 {
		go_on(&mut scene, 12);
		pictures.push(scene.image());
	}
	common::write_sheet("walk", (320, 320), &pictures);
}
