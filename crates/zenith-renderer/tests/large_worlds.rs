//! Far from the origin the picture is the same as at the origin, and moves as
//! smoothly.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use std::fmt::Write;

use common::{Scene, edit_graph, set_param, write_sheet};
use glam::DVec3;
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::ops,
	components::{DirectionalLight, LampUnit, Model, PointLight},
	graph::NodeId,
	units::NITS,
};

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
			intensity: 60.0 * NITS,
			unit: LampUnit::Candela,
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

/// The text of an `.obj` of boxes (the middle, the size). The numbers have to
/// be such that an `f32` holds them exactly.
fn obj_of(boxes: &[(DVec3, DVec3)]) -> String {
	let mut text = String::from("o boxes\n");
	for (middle, size) in boxes {
		for corner in 0..8 {
			let side = |bit: i32| if corner >> bit & 1 == 1 { 0.5 } else { -0.5 };
			let at = *middle + *size * DVec3::new(side(0), side(1), side(2));
			writeln!(text, "v {} {} {}", at.x, at.y, at.z).expect("a text");
		}
	}
	for first in (1..).step_by(8).take(boxes.len()) {
		for [a, b, c, d] in [
			[1, 3, 7, 5],
			[0, 4, 6, 2],
			[2, 6, 7, 3],
			[0, 1, 5, 4],
			[4, 5, 7, 6],
			[0, 2, 3, 1],
		] {
			writeln!(text, "f {} {} {} {}", first + a, first + b, first + c, first + d).expect("a text");
		}
	}
	text
}

/// A scene with the model of the `.obj` `text` at `position`.
fn model_scene(text: &str, position: DVec3) -> Option<Scene> {
	let mut mesh = None;
	let mut scene = Scene::with_own_assets(|project, registry, sources| {
		let file = sources.join("model.obj");
		std::fs::write(&file, text).expect("write the model");
		let folder = ZPath::new("Assets://").expect("a path");
		let made = ops::import_model(project, registry, &file, &folder).expect("import it");
		mesh = made.last().map(|model| model.id);
	})?;
	let material = scene.material;
	scene.world.world_mut().spawn((
		Model { mesh: mesh?, material },
		Transform {
			position,
			..Transform::default()
		},
	));
	Some(scene)
}

#[test]
fn a_part_of_a_model_far_from_its_origin_does_not_shake() {
	// The same two boxes: far from the origin of a large model, and around the
	// origin of a small one that stands there.
	let far = DVec3::new(1_000_000.0, 0.0, -500_000.0);
	let boxes = [
		(DVec3::ZERO, DVec3::ONE),
		(DVec3::new(1.5, -0.5, -1.0), DVec3::new(0.5, 2.0, 0.5)),
	];
	let small = obj_of(&boxes);
	let large = obj_of(&[
		(DVec3::ZERO, DVec3::ONE),
		(far + boxes[0].0, boxes[0].1),
		(far + boxes[1].0, boxes[1].1),
	]);
	let (Some(mut one), Some(mut other)) = (model_scene(&large, DVec3::ZERO), model_scene(&small, far)) else {
		return;
	};
	for scene in [&mut one, &mut other] {
		scene.look(far + EYE, 0.1, -0.2);
		scene.render_frames(30);
	}
	let first = other.image();
	for frame in 0..40 {
		// An `f32` has steps of 6 cm there.
		let eye = far + EYE + DVec3::new(f64::from(frame) * 0.001, 0.0, 0.0);
		one.look(eye, 0.1, -0.2);
		one.render_frames(1);
		let found = one.image();
		// An outline may go through the very middle of a pixel, and then the
		// last digit decides: the pixel has to be what it is from here, or from
		// a tenth of a millimeter to the side.
		let expected = [0.0, -0.0001, 0.0001].map(|aside| {
			other.look(eye + DVec3::new(aside, 0.0, 0.0), 0.1, -0.2);
			other.render_frames(1);
			other.image()
		});
		let off: Vec<usize> = (0..found.len())
			.filter(|&at| {
				expected
					.iter()
					.all(|image| difference(&found[at..=at], &image[at..=at]) > 1)
			})
			.collect();
		assert!(off.is_empty(), "frame {frame}: the pixels {off:?} are not the same");
	}
	assert!(difference(&first, &other.image()) > 1, "the camera did move");
}

#[test]
fn there_are_no_cracks_where_a_large_model_was_cut() {
	// A floor of two huge triangles, whose parts meet at 1024 m, and one that
	// is just small enough to stay whole.
	let floor = |side: f64| {
		let text = obj_of(&[(DVec3::new(0.0, -0.5, 0.0), DVec3::new(side, 1.0, side))]);
		let mut scene = model_scene(&text, DVec3::ZERO)?;
		scene.look(DVec3::new(1024.0, 2.0, 1024.0), 0.3, -1.0);
		scene.render_frames(30);
		Some(scene)
	};
	let (Some(mut cut), Some(mut whole)) = (floor(20_000.0), floor(8000.0)) else {
		return;
	};
	for turn in [0.0, 0.37] {
		for scene in [&mut cut, &mut whole] {
			let world = scene.world.world_mut();
			for mut transform in world.query::<&mut Transform>().iter_mut(world) {
				transform.orientation = glam::Quat::from_rotation_y(turn);
			}
		}
		same_floor(&mut cut, &mut whole, turn);
	}
}

/// Looks at the place where four parts of the floor `cut` meet, which is turned
/// by `turn`.
fn same_floor(cut: &mut Scene, whole: &mut Scene, turn: f32) {
	let turned = glam::DQuat::from_rotation_y(f64::from(turn));
	for step in 0..60 {
		let slide = f64::from(step) * 0.0371;
		let eye = turned * DVec3::new(1023.0 + slide, 1.5, slide.mul_add(-0.6, 1024.5));
		let [found, expected] = [&mut *cut, &mut *whole].map(|scene| {
			scene.look(eye, (step as f32).mul_add(0.05, 0.3), -0.9);
			scene.render_frames(1);
			scene.image()
		});
		// A hole would show the sky.
		let off = difference(&found, &expected);
		assert!(off <= 1, "turned by {turn}, step {step}: {off} levels apart");
	}
}

/// Hills of 24 by 24 km as one model.
fn hills() -> String {
	let mut text = String::from("o hills\n");
	let count = 240;
	for z in 0..=count {
		for x in 0..=count {
			let at = |i: i32| f64::from(i - count / 2) * 100.0;
			let (x, z) = (at(x), at(z));
			let height = (x / 900.0).sin().mul_add(130.0, (z / 700.0 + x / 2100.0).cos() * 170.0);
			writeln!(text, "v {x} {height:.3} {z}").expect("a text");
		}
	}
	for z in 0..count {
		for x in 0..count {
			let first = z * (count + 1) + x + 1;
			let below = first + count + 1;
			writeln!(text, "f {first} {below} {} {}", below + 1, first + 1).expect("a text");
		}
	}
	text
}

#[test]
#[ignore = "writes a picture of a large model to target/tmp"]
fn write_large_model_pictures() {
	let Some(mut scene) = model_scene(&hills(), DVec3::ZERO) else {
		return;
	};
	scene.resize((512, 384));
	scene.world.world_mut().spawn((
		DirectionalLight::default(),
		Transform {
			orientation: glam::Quat::from_euler(glam::EulerRot::YXZ, 1.2, -0.35, 0.0),
			..Transform::default()
		},
	));
	edit_graph(&mut scene, |desc| set_param(desc, NodeId(21), "diffuse", 0.5));
	let mut pictures = Vec::new();
	// From above, and up close 11 km from the origin, where two parts meet.
	for (eye, pitch) in [
		(DVec3::new(0.0, 5000.0, 11_000.0), -0.45),
		(DVec3::new(11_264.0, 330.0, 11_264.0), -0.12),
	] {
		scene.look(eye, 0.3, pitch);
		scene.render_frames(30);
		pictures.push(scene.image());
	}
	write_sheet("large_model", (512, 384), &pictures);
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
