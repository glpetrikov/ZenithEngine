//! The frame around the selected entities (`zenith.outline`): outside the
//! object, close to it, and nowhere else.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::cast_possible_wrap, clippy::cast_sign_loss)]

mod common;

use bevy_ecs::entity::Entity;
use common::{SIZE, Scene};
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::{
	RenderSettings, assets::builtin, components::Model, graph::GraphId, passes::editor::GizmoLines, pick::Outlined,
	targets::DisplayScale, timing::GpuTimings,
};

type Image = Vec<[u8; 4]>;

/// `#ff8a00` as the target shows it.
const ORANGE: [u8; 3] = [255, 138, 0];

fn is_orange(pixel: [u8; 4]) -> bool {
	(0..3).all(|channel| pixel[channel].abs_diff(ORANGE[channel]) <= 6)
}

/// How many pixels the frame around `entity` changes, and how many of them are
/// orange at full strength.
fn frame_of(scene: &mut Scene, entity: Entity) -> (usize, usize) {
	scene.world.world_mut().insert_resource(Outlined::default());
	scene.render_frames(3);
	let before = scene.image();
	scene.world.world_mut().insert_resource(Outlined(vec![entity]));
	scene.render_frames(3);
	let after = scene.image();
	let frame = same(&after, &before);
	let full = frame.iter().filter(|&&pixel| is_orange(after[pixel])).count();
	(frame.len(), full)
}

/// The editor graph with a cube at the origin, or without it. The temporal
/// anti-aliasing does not move the camera, so that two pictures of the same
/// thing are the same; `the_frame_does_not_shake` is the test with it.
fn scene(cube: bool, msaa: u32) -> Option<Scene> {
	let mut scene = Scene::new()?;
	jitter(&mut scene, 0.0);
	if cube {
		scene.spawn_cube(DVec3::ZERO);
	}
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
	scene.render_frames(60);
	Some(scene)
}

fn jitter(scene: &mut Scene, pixels: f32) {
	common::edit_graph_of(scene, GraphId::EDITOR, |desc| {
		for node in &mut desc.nodes {
			if node.pass == "zenith.taa" {
				node.params.insert("jitter_scale".into(), pixels.into());
			}
		}
	});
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

/// The places where two pictures differ, by more than the last steps of the
/// history of the temporal anti-aliasing.
fn same(a: &Image, b: &Image) -> Vec<usize> {
	a.iter()
		.zip(b)
		.enumerate()
		.filter(|(_, (a, b))| (0..3).any(|channel| a[channel].abs_diff(b[channel]) > 2))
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
		// The outer edge is soft: between the picture and orange.
		for channel in 0..3 {
			let (picture, orange) = (plain_image[pixel][channel], ORANGE[channel]);
			assert!(
				framed[pixel][channel] >= picture.min(orange).saturating_sub(6)
					&& framed[pixel][channel] <= picture.max(orange).saturating_add(6),
				"the frame is orange: {:?} over {:?}",
				framed[pixel],
				plain_image[pixel]
			);
		}
	}
	let full = frame.iter().filter(|&&pixel| is_orange(framed[pixel])).count();
	assert!(
		full * 2 > frame.len(),
		"most of it is full: {full} of {} pixels",
		frame.len()
	);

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

/// Writes `target/tmp/outline.png`: a cube with nothing in front of it, behind
/// half a wall and behind a whole one, all selected.
#[test]
#[ignore = "makes pictures to be looked at"]
fn write_outline_pictures() {
	let side = 384;
	let pictures = [&[][..], &[WALL_RIGHT][..], &[WALL_RIGHT, WALL_LEFT][..]].map(|walls| {
		let mut scene = scene(true, 4).expect("a GPU");
		let entity = cube(&mut scene);
		scene.resize((side, side));
		for wall in walls {
			scene.spawn_box(*wall, WALL);
		}
		scene.world.world_mut().insert_resource(Outlined(vec![entity]));
		scene
			.world
			.world_mut()
			.resource_mut::<GizmoLines>()
			.line(DVec3::ZERO, DVec3::X * 2.0, [1.0, 0.1, 0.1, 1.0]);
		scene.render_frames(5);
		scene.image()
	});
	common::write_sheet("outline", (side, side), &pictures);
}

/// Walls in front of the right and of the left half of the cube.
const WALL_RIGHT: DVec3 = DVec3::new(2.15, 1.0, 1.5);
const WALL_LEFT: DVec3 = DVec3::new(-2.0, 1.0, 1.5);
const WALL: DVec3 = DVec3::new(3.0, 4.0, 0.1);

fn the_frame_goes_through_what_is_in_front(msaa: u32) {
	let Some(mut scene) = scene(true, msaa) else {
		return;
	};
	let entity = cube(&mut scene);
	let (open, open_full) = frame_of(&mut scene, entity);

	// A wall in front of the right half.
	scene.spawn_box(WALL_RIGHT, WALL);
	scene.render_frames(60);
	let (half, half_full) = frame_of(&mut scene, entity);
	assert!(
		half.abs_diff(open) * 5 < open,
		"all of the cube has a frame: {half} pixels, {open} with nothing in front"
	);
	assert!(
		half_full * 4 > open_full && half_full * 4 < open_full * 3,
		"half of it is weaker: {half_full} full pixels of {open_full}"
	);

	// And one in front of the other half.
	scene.spawn_box(WALL_LEFT, WALL);
	scene.render_frames(60);
	let (hidden, hidden_full) = frame_of(&mut scene, entity);
	assert!(
		hidden.abs_diff(open) * 5 < open,
		"a hidden cube has a frame: {hidden} pixels, {open} with nothing in front"
	);
	assert_eq!(hidden_full, 0, "and it is weak everywhere");
}

#[test]
fn the_frame_goes_through_what_is_in_front_without_multisampling() {
	the_frame_goes_through_what_is_in_front(1);
}

#[test]
fn the_frame_goes_through_what_is_in_front_with_multisampling() {
	the_frame_goes_through_what_is_in_front(4);
}

#[test]
fn the_frame_is_wider_on_a_screen_with_a_scale() {
	let Some(mut scene) = scene(true, 1) else {
		return;
	};
	let entity = cube(&mut scene);
	let (normal, _) = frame_of(&mut scene, entity);
	scene.world.world_mut().insert_resource(DisplayScale(2.0));
	let (wide, _) = frame_of(&mut scene, entity);
	assert!(
		wide * 10 > normal * 17 && wide * 10 < normal * 25,
		"twice as wide at 200 percent: {normal} and {wide} pixels"
	);
}

#[test]
fn the_frame_does_not_shake() {
	let Some(mut scene) = scene(true, 4) else {
		return;
	};
	jitter(&mut scene, 1.0);
	let entity = cube(&mut scene);
	scene.world.world_mut().insert_resource(Outlined(vec![entity]));
	scene.render_frames(30);
	// The jitter comes back to where it was after eight frames.
	let pictures: Vec<Image> = (0..8)
		.map(|_| {
			scene.render_frames(1);
			scene.image()
		})
		.collect();
	let full = |image: &Image| image.iter().map(|&pixel| is_orange(pixel)).collect::<Vec<_>>();
	let first = full(&pictures[0]);
	let count = first.iter().filter(|&&full| full).count();
	assert!(count > 100, "{count} full pixels");
	for picture in &pictures[1..] {
		let moved = first.iter().zip(full(picture)).filter(|(a, b)| **a != *b).count();
		assert_eq!(moved, 0, "of {count} pixels of the frame");
	}
}

#[test]
fn the_edge_of_a_round_thing_is_not_seen_through_a_wall_near_it() {
	let Some(mut scene) = scene(false, 4) else {
		return;
	};
	let ball = Model {
		mesh: builtin::MESHES[1].0,
		material: builtin::MATERIAL,
	};
	let ball = scene.world.world_mut().spawn((ball, Transform::default())).id();
	scene.resize((768, 768));
	scene.render_frames(30);
	let (open, open_full) = frame_of(&mut scene, ball);
	assert!(open > 1000 && open_full * 2 > open, "{open_full} full pixels of {open}");
	// It touches the front of this cube from inside.
	scene.spawn_cube(DVec3::new(0.0, 0.5, 0.0));
	// It is loaded only now.
	scene.render_frames(60);
	let (hidden, hidden_full) = frame_of(&mut scene, ball);
	assert!(hidden > 1000, "{hidden}");
	assert_eq!(hidden_full, 0, "it is weak everywhere");
}

#[test]
fn a_thing_of_glass_gets_a_frame() {
	let Some(mut scene) = scene(false, 4) else {
		return;
	};
	scene.spawn_glass(DVec3::ZERO, DVec3::ONE);
	scene.render_frames(30);
	let entity = cube(&mut scene);
	let (frame, full) = frame_of(&mut scene, entity);
	assert!(frame > 20 && full * 2 > frame, "{full} full pixels of {frame}");
}

/// The time of the GPU of the nodes of the frame around a cube.
#[test]
#[ignore = "a measurement, not a check: the times depend on the machine"]
fn how_long_the_frame_takes() {
	let mut scene = scene(true, 4).expect("a GPU");
	let entity = cube(&mut scene);
	scene.world.world_mut().insert_resource(Outlined(vec![entity]));
	scene.resize((1920, 1080));
	scene.render_frames(30);
	let timings = GpuTimings::default();
	scene.world.world_mut().insert_resource(timings.clone());
	let mut best = f64::MAX;
	for _ in 0..8 {
		timings.reset();
		for _ in 0..25 {
			scene.render_frames(1);
			scene.wait_for_gpu();
		}
		let nodes = timings.averages();
		let frame = nodes.iter().filter(|(label, _)| label.starts_with("Outline #24"));
		best = best.min(frame.map(|(_, millis)| millis).sum());
	}
	eprintln!("the frame: {best:.3} ms (1920x1080)");
}
