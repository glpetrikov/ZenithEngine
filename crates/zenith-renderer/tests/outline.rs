//! The frame around the selected entities (`zenith.outline`): outside the
//! object, close to it, and nowhere else.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::cast_possible_wrap, clippy::cast_sign_loss)]

mod common;

use bevy_ecs::entity::Entity;
use common::{SIZE, Scene};
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::{RenderSettings, graph::GraphId, pick::Outlined};

type Image = Vec<[u8; 4]>;

/// The editor graph with a cube at the origin, or without it.
fn scene(cube: bool, msaa: u32) -> Option<Scene> {
	let mut scene = Scene::new()?;
	if cube {
		scene.spawn_cube(DVec3::ZERO);
	}
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
	scene.render_frames(30);
	Some(scene)
}

fn cube(scene: &mut Scene) -> Entity {
	let world = scene.world.world_mut();
	world
		.query::<(Entity, &Transform)>()
		.iter(world)
		.map(|(entity, _)| entity)
		.next()
		.expect("the cube")
}

/// The places where two pictures differ.
fn same(a: &Image, b: &Image) -> Vec<usize> {
	a.iter()
		.zip(b)
		.enumerate()
		.filter(|(_, (a, b))| a != b)
		.map(|(i, _)| i)
		.collect()
}

/// The pixels that are the cube: those that change when it is taken away,
/// and whose eight neighbours do too, so the blended edge of a multisampled
/// picture is not counted.
fn core(with: &Image, without: &Image) -> Vec<bool> {
	let size = SIZE as usize;
	let differs = |x: usize, y: usize| with[y * size + x] != without[y * size + x];
	(0..size * size)
		.map(|i| {
			let (x, y) = (i % size, i / size);
			x > 0
				&& y > 0
				&& x + 1 < size
				&& y + 1 < size
				&& (y - 1..=y + 1).all(|y| (x - 1..=x + 1).all(|x| differs(x, y)))
		})
		.collect()
}

fn the_frame_is_outside_the_cube_and_near_it(msaa: u32) {
	let (Some(without), Some(mut plain)) = (scene(false, msaa), scene(true, msaa)) else {
		return;
	};
	let (without, plain_image) = (without.image(), plain.image());
	let cube_pixels = core(&plain_image, &without);
	assert!(
		cube_pixels.iter().filter(|inside| **inside).count() > 100,
		"the cube is seen"
	);

	let entity = cube(&mut plain);
	plain.world.world_mut().insert_resource(Outlined(vec![entity]));
	plain.render_frames(3);
	let framed = plain.image();
	let frame = same(&framed, &plain_image);
	assert!(frame.len() > 20, "there is a frame: {} pixels", frame.len());

	let size = SIZE as usize;
	let near_cube = |i: usize| {
		let (x, y) = ((i % size) as i64, (i / size) as i64);
		(-4..=4).any(|dy| {
			(-4..=4).any(|dx| {
				let (nx, ny) = (x + dx, y + dy);
				(0..size as i64).contains(&nx)
					&& (0..size as i64).contains(&ny)
					&& cube_pixels[ny as usize * size + nx as usize]
			})
		})
	};
	for &pixel in &frame {
		assert!(!cube_pixels[pixel], "the pixel {pixel} is inside the cube");
		assert!(near_cube(pixel), "the pixel {pixel} is far from the cube");
		// Orange: #ff8a00 as the target shows it.
		let [r, g, b, _] = framed[pixel];
		assert!(
			r >= 250 && (i32::from(g) - 138).abs() <= 6 && b <= 6,
			"the frame is orange: {:?}",
			framed[pixel]
		);
	}

	// Nothing selected: the picture is the one without a frame.
	plain.world.world_mut().insert_resource(Outlined::default());
	plain.render_frames(3);
	assert_eq!(
		same(&plain.image(), &plain_image).len(),
		0,
		"no frame without a selection"
	);
}

#[test]
fn the_frame_is_outside_the_cube_and_near_it_without_multisampling() {
	the_frame_is_outside_the_cube_and_near_it(1);
}

#[test]
fn the_frame_is_outside_the_cube_and_near_it_with_multisampling() {
	the_frame_is_outside_the_cube_and_near_it(4);
}

#[test]
fn the_frame_is_as_wide_at_another_render_scale() {
	let (Some(mut normal), Some(mut big)) = (scene(true, 1), scene(true, 1)) else {
		return;
	};
	big.world.world_mut().insert_resource(RenderSettings {
		render_scale: 200,
		..RenderSettings::default()
	});
	big.render_frames(3);
	let count = |scene: &mut Scene| {
		let before = scene.image();
		let entity = cube(scene);
		scene.world.world_mut().insert_resource(Outlined(vec![entity]));
		scene.render_frames(3);
		same(&scene.image(), &before).len()
	};
	let (a, b) = (count(&mut normal), count(&mut big));
	// The width is in pixels of the target, so the frame is as wide at another
	// scale of the picture (within a pixel of rounding).
	assert!(a.abs_diff(b) * 5 < a, "the same width at another scale: {a} and {b}");
}
