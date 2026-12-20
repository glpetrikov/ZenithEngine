//! Picking: the entity under a pixel of the editor's view, read from the GPU
//! without waiting for it.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use bevy_ecs::entity::Entity;
use common::{SIZE, Scene};
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::{
	RenderSettings,
	graph::GraphId,
	pick::{PickQuery, PickRequest, PickResult},
};

/// A cube at the origin seen by the editor graph; returns its entity.
fn scene(msaa: u32) -> Option<(Scene, Entity)> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(DVec3::ZERO);
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
	scene.render_frames(30);
	let world = scene.world.world_mut();
	let entity = world
		.query::<(Entity, &Transform)>()
		.iter(world)
		.map(|(entity, _)| entity)
		.next()
		.expect("the cube");
	// The cube is seen from above and behind: its middle is in the middle of
	// the picture, and nothing is in the corner.
	scene.world.world_mut().insert_resource(PickResult(None));
	Some((scene, entity))
}

/// Asks about `pixel` of the view and renders until the answer is there.
fn pick(scene: &mut Scene, pixel: (u32, u32)) -> PickResult {
	scene
		.world
		.world_mut()
		.insert_resource(PickRequest(Some(PickQuery { host: 1, pixel })));
	for _ in 0..100 {
		scene.render_frames(1);
		// The GPU may be behind: wait for it, so its answer is read.
		scene.wait_for_gpu();
		let result = *scene.world.world().resource::<PickResult>();
		if result.0.is_some() {
			return result;
		}
	}
	PickResult(None)
}

fn the_cube_is_picked_and_the_corner_is_empty(msaa: u32) {
	let Some((mut scene, cube)) = scene(msaa) else {
		return;
	};
	assert_eq!(
		pick(&mut scene, (SIZE / 2, SIZE / 2)),
		PickResult(Some(Some(cube))),
		"the middle is the cube"
	);
	assert_eq!(
		scene.world.world().resource::<PickRequest>().0,
		None,
		"the request is taken"
	);
	assert_eq!(
		pick(&mut scene, (1, 1)),
		PickResult(Some(None)),
		"the corner is nothing"
	);
	assert_eq!(
		pick(&mut scene, (SIZE + 10, 3)),
		PickResult(Some(None)),
		"outside the target is nothing"
	);
	// And once more, to see that a second question is answered as well.
	assert_eq!(
		pick(&mut scene, (SIZE / 2, SIZE / 2)),
		PickResult(Some(Some(cube))),
		"the second question is answered too"
	);
}

#[test]
fn the_cube_is_picked_and_the_corner_is_empty_without_multisampling() {
	the_cube_is_picked_and_the_corner_is_empty(1);
}

#[test]
fn the_cube_is_picked_and_the_corner_is_empty_with_multisampling() {
	the_cube_is_picked_and_the_corner_is_empty(4);
}

#[test]
fn nothing_is_answered_while_nothing_is_asked() {
	let Some((mut scene, _)) = scene(1) else {
		return;
	};
	scene.render_frames(5);
	scene.wait_for_gpu();
	scene.render_frames(2);
	assert_eq!(scene.world.world().resource::<PickResult>().0, None);
}

#[test]
fn a_question_about_another_view_waits() {
	let Some((mut scene, _)) = scene(1) else {
		return;
	};
	scene.world.world_mut().insert_resource(PickRequest(Some(PickQuery {
		host: 99,
		pixel: (3, 3),
	})));
	scene.render_frames(5);
	scene.wait_for_gpu();
	scene.render_frames(2);
	assert_eq!(scene.world.world().resource::<PickResult>().0, None);
	assert!(scene.world.world().resource::<PickRequest>().0.is_some(), "still asked");
}
