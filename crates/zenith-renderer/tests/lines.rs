//! `DebugDraw` and the node `zenith.lines`: lines in the world for games and
//! tools. Skipped where there is no adapter.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use common::Scene;
use glam::{DQuat, DVec3, Quat};
use zenith_components::Time;
use zenith_renderer::{DebugDraw, GpuCache, Stroke, components::Projection};

const SIZE: u32 = 256;
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];

const fn is_green([r, g, b, _]: [u8; 4]) -> bool {
	g > 150 && r < 110 && b < 110
}

/// A cube of a meter at the origin, seen from 4 m away.
fn scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((SIZE, SIZE));
	scene.spawn_cube(DVec3::ZERO);
	scene.render_frames(1);
	while scene.world.world().resource::<GpuCache>().pending() > 0 {
		scene.render_frames(1);
	}
	Some(scene)
}

/// Draws a frame with the lines of `draw`.
fn picture(scene: &mut Scene, draw: impl FnOnce(&mut DebugDraw)) -> Vec<[u8; 4]> {
	draw(&mut scene.world.world_mut().resource_mut::<DebugDraw>());
	scene.render_frames(1);
	scene.image()
}

fn green(image: &[[u8; 4]]) -> usize {
	image.iter().filter(|pixel| is_green(**pixel)).count()
}

#[test]
fn a_line_is_hidden_by_what_is_in_front_of_it_unless_it_is_on_top() {
	let Some(mut scene) = scene() else {
		return;
	};
	let (from, to) = (DVec3::new(-1.5, 0.0, -1.0), DVec3::new(1.5, 0.0, -1.0));
	let hidden = picture(&mut scene, |draw| draw.line(from, to, Stroke::new(GREEN).width(3.0)));
	let on_top = picture(&mut scene, |draw| {
		draw.line(from, to, Stroke::new(GREEN).width(3.0).on_top());
	});
	let middle = (SIZE * SIZE / 2 + SIZE / 2) as usize;
	assert!(!is_green(hidden[middle]), "the cube is in front: {:?}", hidden[middle]);
	assert!(is_green(on_top[middle]), "it is seen through it: {:?}", on_top[middle]);
	assert!(green(&hidden) > 60, "beside the cube it is seen: {}", green(&hidden));
	assert!(green(&on_top) > green(&hidden) + 60);
}

#[test]
fn a_line_is_as_wide_as_asked_for_and_gone_after_its_frame() {
	let Some(mut scene) = scene() else {
		return;
	};
	let before = scene.image();
	for width in [2.0, 6.0, 12.0] {
		let image = picture(&mut scene, |draw| {
			let ends = [-1.0, 1.0].map(|x| DVec3::new(x, 1.2, 0.0));
			draw.line(ends[0], ends[1], Stroke::new(GREEN).width(width));
		});
		// Down the middle column.
		let column = image.iter().skip(SIZE as usize / 2).step_by(SIZE as usize);
		let seen = column.filter(|pixel| is_green(**pixel)).count() as f32;
		assert!((seen - width).abs() <= 1.0, "{width} pixels, {seen} are green");
	}
	scene.render_frames(1);
	assert_eq!(scene.image(), before, "nobody asked for it again");
}

#[test]
fn a_line_that_lasts_is_there_until_its_time_is_over() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.world.world_mut().insert_resource(Time::default());
	let mut image = picture(&mut scene, |draw| {
		let ends = [-1.0, 1.0].map(|x| DVec3::new(x, 1.2, 0.0));
		draw.line(ends[0], ends[1], Stroke::new(GREEN).width(4.0).lasting(1.0));
	});
	for (elapsed, there) in [(0.0, true), (0.9, true), (1.1, true), (1.2, false)] {
		assert_eq!(green(&image) > 100, there, "before {elapsed} s");
		scene.world.world_mut().resource_mut::<Time>().elapsed = elapsed;
		scene.render_frames(1);
		image = scene.image();
	}
}

#[test]
fn far_from_the_origin_the_lines_are_where_they_should_be() {
	let far = DVec3::new(2.0e7, 0.0, -1.0e7);
	let mut pictures = [DVec3::ZERO, far].into_iter().filter_map(|origin| {
		let mut scene = Scene::new()?;
		scene.resize((SIZE, SIZE));
		scene.look(origin + DVec3::new(0.0, 0.0, 4.0), 0.0, 0.0);
		scene.render_frames(2);
		Some(picture(&mut scene, |draw| {
			draw.sphere(origin, 1.0, Stroke::new(GREEN).width(2.0));
		}))
	});
	let (Some(near), Some(far)) = (pictures.next(), pictures.next()) else {
		return;
	};
	assert!(green(&near) > 300, "{}", green(&near));
	let differ = near
		.iter()
		.zip(&far)
		.filter(|(a, b)| is_green(**a) != is_green(**b))
		.count();
	assert!(differ <= 4, "{differ} pixels are elsewhere");
}

/// `cargo test -p zenith-renderer --test lines -- --ignored write_a_picture`
#[test]
#[ignore = "writes a picture to be looked at"]
fn write_a_picture() {
	let Some(mut scene) = scene() else {
		return;
	};
	let size = (1280, 720);
	scene.resize(size);
	scene.look(DVec3::new(2.5, 3.0, 7.0), 0.33, -0.3);
	scene.render_frames(2);
	let image = picture(&mut scene, |draw| {
		let gray = Stroke::new([0.4, 0.4, 0.4, 0.6]).width(1.0);
		draw.grid(DVec3::new(0.0, -0.75, 0.0), DVec3::X, DVec3::Z, 10, gray);
		draw.wire_box(DVec3::ZERO, DVec3::splat(1.7), DQuat::from_rotation_y(0.5), GREEN);
		draw.sphere(DVec3::new(-2.5, 0.3, 0.0), 1.0, [1.0, 0.2, 0.1, 1.0]);
		draw.circle(
			DVec3::new(0.0, -0.7, 0.0),
			DVec3::Y,
			2.0,
			Stroke::new([1.0, 0.8, 0.0, 1.0]).width(4.0),
		);
		draw.arrow(
			DVec3::ZERO,
			DVec3::new(0.0, 2.4, 0.0),
			Stroke::new([0.2, 0.5, 1.0, 1.0]).width(6.0).on_top(),
		);
		let zigzag = (0..7).map(|i| DVec3::new(f64::from(i).mul_add(0.4, 1.4), f64::from(i % 2) * 0.8, 1.0));
		draw.polyline(zigzag, false, Stroke::new([1.0, 0.1, 0.9, 1.0]).width(12.0));
		let lens = Projection::Perspective {
			fov_y: 0.7,
			near: 0.3,
			far: 2.0,
		};
		draw.frustum(
			DVec3::new(3.0, 1.6, -1.0),
			Quat::from_rotation_y(0.8),
			&lens,
			1.6,
			[1.0; 4],
		);
	});
	common::write_sheet("lines", size, &[image]);
}
