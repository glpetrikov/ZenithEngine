//! Culling (the frustum, the distance, what is hidden behind others): what the
//! camera cannot see is not in its draw list, the
//! picture is the same, and the shadow pass still gets every model.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene};
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::{
	RenderSettings, components::DirectionalLight, extract::ExtractedViews, prepare::DrawLists, stats::RenderStats,
};

/// How many instances the first view draws to the camera, and in all.
fn counts(scene: &Scene) -> Option<(u32, u32)> {
	let world = scene.world.world();
	let key = world.resource::<ExtractedViews>().0.first()?.key();
	let lists = world.resource::<DrawLists>().get(key)?;
	Some((lists.seen_opaque.instance_count(), lists.opaque.instance_count()))
}

#[test]
fn models_out_of_sight_are_left_out_of_the_camera_list_only() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	// Behind the camera (it looks down -Z from z = 4), far to the side, and
	// far below.
	scene.spawn_cube(DVec3::new(0.0, 0.0, 20.0));
	scene.spawn_cube(DVec3::new(500.0, 0.0, 0.0));
	scene.spawn_cube(DVec3::new(0.0, -500.0, 0.0));
	scene.render_frames(30);
	// (camera list, every model)
	assert_eq!(
		counts(&scene),
		Some((1, 4)),
		"the camera gets the one in view, the shadow pass all"
	);
}

#[test]
fn the_picture_is_the_same_with_the_hidden_models_there_or_not() {
	let Some(mut alone) = Scene::new() else {
		return;
	};
	alone.spawn_cube(DVec3::ZERO);
	alone.render_frames(30);

	let Some(mut crowd) = Scene::new() else {
		return;
	};
	crowd.spawn_cube(DVec3::ZERO);
	for i in 0..50 {
		crowd.spawn_cube(DVec3::new(0.0, 0.0, 10.0 + f64::from(i)));
	}
	crowd.render_frames(30);
	assert_eq!(alone.image(), crowd.image());
}

#[test]
fn nothing_is_cut_when_everything_is_in_view() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.spawn_cube(DVec3::new(1.0, 0.0, 0.0));
	scene.render_frames(30);
	assert_eq!(counts(&scene), Some((2, 2)));
}

fn set_limits(scene: &mut Scene, distance: f32, min_size: f32) {
	scene.world.world_mut().insert_resource(RenderSettings {
		cull_distance: distance,
		cull_min_size: min_size,
		..RenderSettings::default()
	});
}

#[test]
fn models_beyond_the_distance_are_not_given_to_the_camera() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.spawn_cube(DVec3::new(0.0, 0.0, -100.0));
	scene.render_frames(30);
	assert_eq!(counts(&scene), Some((2, 2)), "no limit: both");
	set_limits(&mut scene, 50.0, 0.0);
	scene.render_frames(2);
	assert_eq!(
		counts(&scene),
		Some((1, 2)),
		"the far one is left out, and still casts shadows"
	);
}

#[test]
fn models_that_are_too_small_on_the_screen_are_not_given_to_the_camera() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.spawn_cube(DVec3::new(0.0, 0.0, -400.0));
	scene.render_frames(30);
	// A cube of 1 unit at 4 units covers about a third of the height; at 404
	// units, under a thousandth.
	set_limits(&mut scene, 0.0, 0.01);
	scene.render_frames(2);
	assert_eq!(counts(&scene), Some((1, 2)));
}

#[test]
fn the_stats_say_how_many_models_there_are_and_how_many_are_in_view() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	for i in 0..20 {
		scene.spawn_cube(DVec3::new(0.0, 0.0, 10.0 + f64::from(i)));
	}
	scene.render_frames(30);
	let key = scene.world.world().resource::<ExtractedViews>().0[0].key();
	let stats = scene.world.world().resource::<RenderStats>().get(key).expect("stats");
	assert_eq!((stats.models, stats.in_view), (21, 1));
}

/// A scene of 10 000 models, most of them behind the camera: only the ones in
/// view are given to it, and the picture is the same as without the others.
#[test]
fn ten_thousand_models_mostly_out_of_sight_draw_only_the_ones_in_view() {
	let Some(mut alone) = Scene::new() else {
		return;
	};
	alone.spawn_cube(DVec3::ZERO);
	alone.render_frames(30);

	let Some(mut crowd) = Scene::new() else {
		return;
	};
	crowd.spawn_cube(DVec3::ZERO);
	for i in 0..10_000_u32 {
		// Behind the camera (it is at z = 4 and looks along -Z), on a grid.
		let (x, y) = (f64::from(i % 100) - 50.0, f64::from(i / 100 % 100) - 50.0);
		crowd.spawn_cube(DVec3::new(x, y, 10.0 + f64::from(i % 7)));
	}
	crowd.render_frames(30);
	assert_eq!(counts(&crowd), Some((1, 10_001)));
	assert_eq!(alone.image(), crowd.image(), "the same picture");
}

/// A cube behind a big wall: the camera is given both, the occlusion test
/// leaves the cube out, and the picture is the one with the wall alone.
#[test]
fn a_model_hidden_behind_another_is_not_drawn_and_the_picture_is_the_same() {
	let wall = |scene: &mut Scene| scene.spawn_box(DVec3::new(0.0, 0.0, -3.0), DVec3::new(12.0, 12.0, 0.5));
	let Some(mut alone) = Scene::new() else {
		return;
	};
	wall(&mut alone);
	alone.render_frames(30);

	let Some(mut hidden) = Scene::new() else {
		return;
	};
	wall(&mut hidden);
	hidden.spawn_cube(DVec3::new(0.0, 0.0, -8.0));
	hidden.render_frames(30);
	let key = hidden.world.world().resource::<ExtractedViews>().0[0].key();
	// The GPU's count comes some frames late.
	let stats = wait_for_drawn(&mut hidden, key, 1);
	assert_eq!((stats.models, stats.in_view), (2, 2), "the frustum keeps both");
	assert_eq!(stats.drawn, Some(1), "the cube is behind the wall");
	assert_eq!(alone.image(), hidden.image(), "the same picture");

	// With the test off both are drawn.
	hidden.world.world_mut().insert_resource(RenderSettings {
		occlusion_culling: false,
		..RenderSettings::default()
	});
	hidden.render_frames(5);
	assert_eq!(alone.image(), hidden.image(), "and still the same picture");
}

/// A model is drawn again when what hid it gets out of the way.
#[test]
fn a_model_is_drawn_again_when_what_hid_it_gets_out_of_the_way() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_box(DVec3::new(0.0, 0.0, -3.0), DVec3::new(12.0, 12.0, 0.5));
	scene.spawn_cube(DVec3::new(0.0, 0.0, -8.0));
	let wall = {
		let world = scene.world.world_mut();
		let mut query = world.query::<(bevy_ecs::entity::Entity, &zenith_components::Transform)>();
		query
			.iter(world)
			.find(|(_, transform)| transform.position.z > -4.0)
			.map(|(entity, _)| entity)
			.expect("the wall")
	};
	scene.render_frames(30);
	let key = scene.world.world().resource::<ExtractedViews>().0[0].key();
	let drawn = |scene: &Scene| {
		scene
			.world
			.world()
			.resource::<RenderStats>()
			.get(key)
			.and_then(|stats| stats.drawn)
	};
	wait_for_drawn(&mut scene, key, 1);
	assert_eq!(drawn(&scene), Some(1));
	scene
		.world
		.world_mut()
		.entity_mut(wall)
		.get_mut::<zenith_components::Transform>()
		.expect("transform")
		.scale = DVec3::splat(0.5);
	wait_for_drawn(&mut scene, key, 2);
	assert_eq!(drawn(&scene), Some(2), "the wall is gone from before it");
}

/// Renders until the GPU's count of what is drawn is `drawn`, for at most 100
/// frames; the count of a frame comes a few frames late.
fn wait_for_drawn(
	scene: &mut Scene,
	key: zenith_renderer::graph::ViewKey,
	drawn: u32,
) -> zenith_renderer::stats::ViewStats {
	wait_until(scene, key, |stats| stats.drawn == Some(drawn))
}

/// Renders until `done` is true of the stats of the view, for at most 100
/// frames.
fn wait_until(
	scene: &mut Scene,
	key: zenith_renderer::graph::ViewKey,
	done: impl Fn(&zenith_renderer::stats::ViewStats) -> bool,
) -> zenith_renderer::stats::ViewStats {
	let stats = |scene: &Scene| scene.world.world().resource::<RenderStats>().get(key).expect("stats");
	for _ in 0..100 {
		if done(&stats(scene)) {
			break;
		}
		scene.render_frames(1);
		// The GPU may be frames behind: wait for it, so its count is read.
		scene.wait_for_gpu();
	}
	stats(scene)
}

fn brightness(pixel: [u8; 4]) -> u32 {
	u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

/// A light that travels along -Z (down the view), with shadows, over a wall
/// behind the origin.
fn shadowed_wall(scene: &mut Scene) {
	scene.spawn_box(DVec3::new(0.0, 0.0, -1.5), DVec3::new(10.0, 10.0, 0.2));
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform::default(),
	));
}

/// A model behind the camera is out of its frustum, and still casts its
/// shadow on what the camera sees: the casters are tested against the box of
/// the light.
#[test]
fn a_caster_out_of_the_camera_frustum_still_casts_its_shadow() {
	let Some(mut open) = Scene::new() else {
		return;
	};
	shadowed_wall(&mut open);
	open.render_frames(30);
	let lit = brightness(open.pixel(SIZE / 2, SIZE / 2));

	let Some(mut shaded) = Scene::new() else {
		return;
	};
	shadowed_wall(&mut shaded);
	// Behind the camera (it is at z = 4 and looks along -Z), right in the
	// way of the light.
	shaded.spawn_cube(DVec3::new(0.0, 0.0, 12.0));
	shaded.render_frames(30);
	assert_eq!(counts(&shaded), Some((1, 2)), "the camera is given the wall only");
	let key = shaded.world.world().resource::<ExtractedViews>().0[0].key();
	assert_eq!(
		shaded
			.world
			.world()
			.resource::<RenderStats>()
			.get(key)
			.map(|stats| stats.shadow_casters),
		Some(2),
		"the shadow map is drawn from both"
	);
	let dark = brightness(shaded.pixel(SIZE / 2, SIZE / 2));
	assert!(dark < lit, "in the shadow {dark}, in the light {lit}");
}

/// A model outside the box of the light is not drawn into the shadow map, and
/// the picture is the same.
#[test]
fn a_caster_outside_the_box_of_the_light_is_not_drawn_into_the_shadow_map() {
	let Some(mut alone) = Scene::new() else {
		return;
	};
	shadowed_wall(&mut alone);
	alone.render_frames(30);

	let Some(mut crowd) = Scene::new() else {
		return;
	};
	shadowed_wall(&mut crowd);
	// The box is 40 around the camera.
	crowd.spawn_cube(DVec3::new(500.0, 0.0, 0.0));
	crowd.spawn_cube(DVec3::new(0.0, -500.0, 0.0));
	crowd.spawn_cube(DVec3::new(0.0, 0.0, 12.0));
	crowd.render_frames(30);
	let key = crowd.world.world().resource::<ExtractedViews>().0[0].key();
	let casters = crowd
		.world
		.world()
		.resource::<RenderStats>()
		.get(key)
		.map(|stats| stats.shadow_casters);
	assert_eq!(casters, Some(2), "the wall and the one in the box, not the far ones");

	// The one behind the camera is in the way of the light, so compare with a
	// scene that has it alone.
	let Some(mut behind) = Scene::new() else {
		return;
	};
	shadowed_wall(&mut behind);
	behind.spawn_cube(DVec3::new(0.0, 0.0, 12.0));
	behind.render_frames(30);
	assert_eq!(crowd.image(), behind.image(), "the far ones change nothing");
	assert_ne!(crowd.image(), alone.image());
}

/// A model that blends is tested against the depth of the opaque ones: the
/// glass behind a wall is not drawn, the one in front of it is.
#[test]
fn glass_behind_a_wall_is_not_drawn_and_glass_in_front_of_it_is() {
	let wall = |scene: &mut Scene| scene.spawn_box(DVec3::new(0.0, 0.0, -3.0), DVec3::new(12.0, 12.0, 0.5));
	let Some(mut alone) = Scene::new() else {
		return;
	};
	wall(&mut alone);
	alone.render_frames(30);

	let Some(mut hidden) = Scene::new() else {
		return;
	};
	wall(&mut hidden);
	hidden.spawn_glass(DVec3::new(0.0, 0.0, -8.0), DVec3::ONE);
	hidden.render_frames(30);
	let key = hidden.world.world().resource::<ExtractedViews>().0[0].key();
	let stats = wait_until(&mut hidden, key, |stats| stats.transparent_drawn == Some(0));
	assert_eq!(stats.transparent_drawn, Some(0), "the glass is behind the wall");
	assert_eq!(alone.image(), hidden.image(), "the same picture");

	let Some(mut front) = Scene::new() else {
		return;
	};
	wall(&mut front);
	front.spawn_glass(DVec3::new(0.0, 0.0, -1.0), DVec3::ONE);
	front.render_frames(30);
	let stats = wait_until(&mut front, key, |stats| stats.transparent_drawn == Some(1));
	assert_eq!(stats.transparent_drawn, Some(1), "the glass is in front of the wall");
	assert_ne!(alone.image(), front.image(), "and it is seen");
}

/// The models that blend do not write the depth: what is behind glass is
/// still drawn.
#[test]
fn glass_does_not_hide_what_is_behind_it() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::new(0.0, 0.0, -3.0));
	scene.spawn_glass(DVec3::ZERO, DVec3::new(3.0, 3.0, 0.5));
	scene.render_frames(30);
	let key = scene.world.world().resource::<ExtractedViews>().0[0].key();
	let stats = wait_for_drawn(&mut scene, key, 1);
	assert_eq!(stats.drawn, Some(1), "the cube behind the glass is drawn");
	assert_eq!(stats.transparent_drawn, Some(1), "so is the glass");
}
