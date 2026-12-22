//! Far from the origin the picture is the same as at the origin, and moves as
//! smoothly.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::Scene;
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::components::{DirectionalLight, PointLight};

/// How far from the origin, in whole meters.
const FAR: DVec3 = DVec3::new(1.0e7, 2.0e5, -1.0e7);
/// Where the camera is, from the middle of the scene.
const EYE: DVec3 = DVec3::new(0.4, 0.7, 3.0);

/// A few things around `origin`.
fn scene_at(origin: DVec3) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(origin);
	scene.spawn_box(origin + DVec3::new(1.1, -0.2, -1.3), DVec3::new(0.6, 1.7, 0.6));
	scene.spawn_glass(origin + DVec3::new(-0.6, 0.1, 0.9), DVec3::splat(0.5));
	scene.world.world_mut().spawn((
		PointLight {
			intensity: 60.0,
			..PointLight::default()
		},
		Transform {
			position: origin + DVec3::new(1.5, 1.5, 2.0),
			..Transform::default()
		},
	));
	scene.look(origin + EYE, 0.1, -0.2);
	scene.render_frames(30);
	Some(scene)
}

/// The largest difference between two pictures, in levels of a color.
fn difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> u8 {
	a.iter()
		.flatten()
		.zip(b.iter().flatten())
		.map(|(a, b)| a.abs_diff(*b))
		.max()
		.unwrap_or(0)
}

#[test]
fn a_slow_camera_sees_the_same_far_away_as_at_the_origin() {
	let (Some(mut near), Some(mut far)) = (scene_at(DVec3::ZERO), scene_at(FAR)) else {
		return;
	};
	let first = near.image();
	for frame in 0..40 {
		// A millimeter a frame: an `f32` at this distance has steps of a meter.
		let eye = EYE + DVec3::new(f64::from(frame) * 0.001, 0.0, 0.0);
		near.look(eye, 0.1, -0.2);
		far.look(FAR + eye, 0.1, -0.2);
		near.render_frames(1);
		far.render_frames(1);
		let off = difference(&near.image(), &far.image());
		assert!(off <= 1, "frame {frame}: {off} levels apart");
	}
	assert!(difference(&first, &near.image()) > 1, "the camera did move");
}

/// For each of a few very small steps of the camera, the pixels that are not
/// what they were before the first.
fn jumps(shadows: bool) -> Option<Vec<Vec<usize>>> {
	let mut scene = Scene::new()?;
	scene.spawn_box(FAR + DVec3::new(0.0, -0.5, 0.0), DVec3::new(20.0, 1.0, 20.0));
	scene.spawn_cube(FAR + DVec3::new(0.0, 0.5, 0.0));
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows,
			..DirectionalLight::default()
		},
		Transform {
			orientation: glam::Quat::from_euler(glam::EulerRot::YXZ, 0.6, -0.8, 0.0),
			..Transform::default()
		},
	));
	let mut picture = |step: i32| {
		// Far less than a pixel of the picture and a texel of the map.
		scene.look(FAR + DVec3::new(f64::from(step) * 1.0e-5, 5.0, 4.0), 0.0, -0.9);
		scene.render_frames(if step == 0 { 30 } else { 1 });
		scene.image()
	};
	let first = picture(0);
	let steps = (1..=20).map(|step| {
		first
			.iter()
			.zip(picture(step))
			.enumerate()
			.filter(|(_, (a, b))| (0..3).any(|i| a[i].abs_diff(b[i]) > 8))
			.map(|(at, _)| at)
			.collect()
	});
	Some(steps.collect())
}

#[test]
fn the_edge_of_a_shadow_far_away_stays_when_the_camera_moves_a_little() {
	let (Some(plain), Some(shaded)) = (jumps(false), jumps(true)) else {
		return;
	};
	for (step, (plain, shaded)) in plain.iter().zip(&shaded).enumerate() {
		// The outline of the cube may go over the middle of a pixel: that is so
		// without the shadows too.
		let of_shadow: Vec<_> = shaded.iter().filter(|at| !plain.contains(at)).collect();
		assert!(of_shadow.is_empty(), "step {step}: the pixels {of_shadow:?} jump");
	}
}
