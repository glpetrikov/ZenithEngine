//! Lights sorted into a grid: many point lights give the same picture as
//! looking at every light, and a spot light shines in its cone only.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use std::time::Instant;

use common::{FORMAT, SIZE, Scene};
use glam::{DVec3, Quat};
use zenith_components::Transform;
use zenith_renderer::{
	Renderer,
	components::{PointLight, SpotLight},
	extract::{ExtraViews, ViewTarget},
	graph::GraphId,
	targets::RenderTargets,
};

/// A number from 0 to 1, the same every run.
fn random(state: &mut u64) -> f64 {
	*state = state
		.wrapping_mul(6_364_136_223_846_793_005)
		.wrapping_add(1_442_695_040_888_963_407);
	((*state >> 33) as f64) / f64::from(1_u32 << 31)
}

/// A floor, a back wall and pillars at different depths, so the lights fall on
/// surfaces all over the picture, near and far.
fn spawn_surroundings(scene: &mut Scene) {
	scene.spawn_box(DVec3::new(0.0, -2.0, -1.0), DVec3::new(14.0, 0.2, 10.0));
	scene.spawn_box(DVec3::new(0.0, 0.0, -5.0), DVec3::new(14.0, 8.0, 0.2));
	for (x, z) in [
		(-2.5, 0.0),
		(2.5, -1.0),
		(-1.5, -2.5),
		(1.5, -3.5),
		(-3.5, -3.0),
		(3.5, -2.5),
	] {
		scene.spawn_box(DVec3::new(x, -1.0, z), DVec3::new(0.5, 2.0, 0.5));
	}
}

/// `count` point lights spread around the cube.
fn spawn_lights(scene: &mut Scene, count: usize) {
	let mut state = 7;
	for _ in 0..count {
		let position = DVec3::new(
			random(&mut state).mul_add(10.0, -5.0),
			random(&mut state).mul_add(6.0, -3.0),
			random(&mut state).mul_add(8.0, -4.0),
		);
		scene.world.world_mut().spawn((
			PointLight {
				color: [random(&mut state) as f32, random(&mut state) as f32, 1.0],
				intensity: 6.0,
				range: 2.5,
			},
			Transform {
				position,
				..Transform::default()
			},
		));
	}
}

/// The built-in graph without the pass that sorts the lights: the passes look
/// at every light.
fn without_the_grid(scene: &mut Scene) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	let mut desc = renderer
		.graphs()
		.get(GraphId::BUILTIN)
		.expect("the built-in graph")
		.desc
		.clone();
	let cull = desc
		.nodes
		.iter()
		.find(|node| node.pass == "zenith.light_cull")
		.map(|node| node.id)
		.expect("the built-in graph sorts the lights");
	desc.remove_node(cull);
	renderer.set_graph(desc);
}

/// Sets the parameter `max_lights` of the node that sorts the lights.
fn set_grid_room(scene: &mut Scene, room: u32) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	let mut desc = renderer
		.graphs()
		.get(GraphId::BUILTIN)
		.expect("the built-in graph")
		.desc
		.clone();
	let cull = desc
		.nodes
		.iter_mut()
		.find(|node| node.pass == "zenith.light_cull")
		.expect("the built-in graph sorts the lights");
	cull.params.insert("max_lights".into(), room.into());
	renderer.set_graph(desc);
}

/// Draws `count` lights with the grid and without it: the pictures must be the
/// same.
fn the_grid_changes_nothing(count: usize, room: Option<u32>) {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	spawn_surroundings(&mut scene);
	if let Some(room) = room {
		set_grid_room(&mut scene, room);
	}
	scene.render_frames(30);
	let dark = scene.image();
	spawn_lights(&mut scene, count);
	scene.render_frames(3);
	let clustered = scene.image();
	let lit = dark.iter().zip(&clustered).filter(|(a, b)| a != b).count();
	assert!(
		lit > dark.len() / 2,
		"the lights light most of the picture: {lit} pixels"
	);

	without_the_grid(&mut scene);
	scene.render_frames(3);
	let all = scene.image();
	let differ = clustered.iter().zip(&all).filter(|(a, b)| a != b).count();
	let worst = clustered
		.iter()
		.zip(&all)
		.flat_map(|(a, b)| (0..3).map(move |i| a[i].abs_diff(b[i])))
		.max()
		.unwrap_or(0);
	assert_eq!(differ, 0, "the grid changes {differ} pixels, by up to {worst}");
}

#[test]
fn many_lights_give_the_same_picture_as_looking_at_all_of_them() {
	the_grid_changes_nothing(500, None);
}

/// Far more lights in one place than any fixed list of a cell would hold.
#[test]
fn very_dense_lights_are_all_kept() {
	the_grid_changes_nothing(1000, None);
}

#[test]
fn more_lights_than_the_grid_has_room_for_are_all_looked_at() {
	the_grid_changes_nothing(500, Some(32));
}

/// Seconds a frame takes on a view of 1280 by 720.
fn seconds_per_frame(scene: &mut Scene, frames: u32) -> f64 {
	scene.render_frames(3);
	let renderer = scene.world.world().resource::<Renderer>();
	let device = renderer.device().clone();
	let started = Instant::now();
	scene.render_frames(frames as usize);
	device
		.poll(zenith_renderer::wgpu::PollType::wait_indefinitely())
		.expect("wait for the GPU");
	started.elapsed().as_secs_f64() / f64::from(frames)
}

/// `cargo test -p zenith-renderer --test light_cull -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check: the times depend on the machine"]
fn the_grid_makes_the_frame_faster() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	spawn_surroundings(&mut scene);
	let big = {
		let device = scene.world.world().resource::<Renderer>().device().clone();
		scene
			.world
			.world_mut()
			.resource_mut::<RenderTargets>()
			.create(&device, (1280, 720), FORMAT)
	};
	scene.world.world_mut().resource_mut::<ExtraViews>().0[0].target = ViewTarget::Target(big);
	scene.render_frames(30);
	spawn_lights(&mut scene, 500);
	let with = seconds_per_frame(&mut scene, 30);
	without_the_grid(&mut scene);
	let without = seconds_per_frame(&mut scene, 30);
	eprintln!("500 lights, 1280x720: grid {with:.4} s a frame, every light {without:.4} s a frame");
	assert!(with < without, "the grid is faster");
}

fn spot_scene(direction: Quat) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(DVec3::ZERO);
	scene.render_frames(30);
	scene.world.world_mut().spawn((
		SpotLight {
			intensity: 80.0,
			range: 20.0,
			inner_angle: 0.2,
			outer_angle: 0.4,
			..SpotLight::default()
		},
		Transform {
			position: DVec3::new(0.0, 0.0, 3.0),
			orientation: direction,
			..Transform::default()
		},
	));
	scene.render_frames(2);
	Some(scene)
}

fn brightness(pixel: [u8; 4]) -> u32 {
	u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

#[test]
fn a_spot_light_shines_in_its_cone_only() {
	// The cone looks along -Z, at the cube in the middle of the view.
	let Some(at_the_cube) = spot_scene(Quat::IDENTITY) else {
		return;
	};
	// And turned away, along +Z.
	let Some(away) = spot_scene(Quat::from_rotation_y(std::f32::consts::PI)) else {
		return;
	};
	let middle = at_the_cube.pixel(SIZE / 2, SIZE / 2);
	let unlit = away.pixel(SIZE / 2, SIZE / 2);
	assert!(
		brightness(middle) > brightness(unlit),
		"lit {middle:?}, unlit {unlit:?}"
	);
}

#[test]
fn a_spot_light_aimed_beside_the_cube_leaves_it_dark() {
	let Some(at_the_cube) = spot_scene(Quat::IDENTITY) else {
		return;
	};
	// 30 degrees to the side: far outside a cone of 0.4 radians (23 degrees).
	let Some(beside) = spot_scene(Quat::from_rotation_y(std::f32::consts::FRAC_PI_6)) else {
		return;
	};
	let Some(away) = spot_scene(Quat::from_rotation_y(std::f32::consts::PI)) else {
		return;
	};
	assert_eq!(
		beside.pixel(SIZE / 2, SIZE / 2),
		away.pixel(SIZE / 2, SIZE / 2),
		"outside the cone, nothing"
	);
	assert_ne!(beside.pixel(SIZE / 2, SIZE / 2), at_the_cube.pixel(SIZE / 2, SIZE / 2));
}
