//! The graph of the editor: the grid, the gizmos and the outline are drawn
//! over the scene, and the renderer can be moved from one world to another.
//! Skipped where there is no adapter.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use common::Scene;
use glam::DVec3;
use zenith_renderer::{
	cache::GpuCache,
	graph::GraphId,
	install_again,
	passes::editor::{EditorSelection, GizmoLines},
	uninstall,
};

fn different(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
	a.iter().zip(b).filter(|(a, b)| a != b).count()
}

/// A scene with a cube, seen from above by the built-in graph, and its image.
fn plain() -> Option<(Scene, Vec<[u8; 4]>)> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(DVec3::new(0.0, 0.5, 0.0));
	scene.look_from_above(None);
	scene.render_frames(30);
	let image = scene.image();
	Some((scene, image))
}

#[test]
fn the_editor_graph_draws_a_grid_under_the_scene() {
	let Some((mut scene, plain)) = plain() else {
		return;
	};
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.render_frames(2);
	let with_grid = scene.image();
	// The graph of the editor also has occlusion, a glow and temporal
	// smoothing, which change a pixel by a step or two: a line changes it by
	// far more.
	let farthest = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
	let lines = plain.iter().zip(&with_grid).filter(|(a, b)| farthest(**a, **b) > 8);
	assert!(lines.count() > 50, "the lines of the grid are there");
	// The cube hides the lines behind it.
	let middle = (common::SIZE * common::SIZE / 2 + common::SIZE / 2) as usize;
	assert!(
		farthest(plain[middle], with_grid[middle]) <= 3,
		"the cube is in front of the grid: {:?} and {:?}",
		plain[middle],
		with_grid[middle]
	);
}

#[test]
fn a_floor_at_the_height_of_the_grid_hides_it() {
	// The same frames with the whole grid, and with that of a meter around the
	// camera.
	let mut pictures = [20, 1].into_iter().filter_map(|extent| {
		let mut scene = Scene::new()?;
		// The cube is 1.5 m high: the top of the floor is at zero.
		scene.spawn_box(DVec3::new(0.0, -0.75, 0.0), DVec3::new(40.0, 1.0, 40.0));
		scene.look_from_above(Some(GraphId::EDITOR));
		scene.look(DVec3::new(0.3, 1.6, 4.3), 0.4, -0.35);
		scene.resize((256, 256));
		scene.render_frames(1);
		while scene.world.world().resource::<GpuCache>().pending() > 0 {
			scene.render_frames(1);
		}
		// Everything is loaded. A changed graph begins its history anew, so
		// both have the same frames from here on.
		common::edit_graph_of(&mut scene, GraphId::EDITOR, |desc| {
			let grid = desc.nodes.iter_mut().find(|node| node.pass == "editor.grid");
			grid.expect("the grid").params.insert("extent".into(), extent.into());
		});
		scene.render_frames(40);
		Some(scene.image())
	});
	let (Some(whole), Some(near)) = (pictures.next(), pictures.next()) else {
		return;
	};
	// The assets may be loaded a frame sooner in one of them, and then the
	// history of the temporal anti-aliasing is off by a step or two. A line is
	// far brighter.
	let farthest = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
	let through = whole.iter().zip(&near).filter(|(a, b)| farthest(**a, **b) > 8).count();
	assert_eq!(through, 0, "pixels of the grid come through the floor");
}

#[test]
fn a_selected_model_gets_a_box_of_its_own_color() {
	let Some((mut scene, _)) = plain() else {
		return;
	};
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.render_frames(2);
	let without = scene.image();

	let entity = {
		let world = scene.world.world_mut();
		let mut meshes = world.query::<(bevy_ecs::entity::Entity, &zenith_renderer::components::Model)>();
		meshes.iter(world).next().expect("the cube").0
	};
	scene.world.world_mut().resource_mut::<EditorSelection>().0.push(entity);
	scene.render_frames(2);
	let with = scene.image();
	assert!(different(&without, &with) > 10, "the edges of the box");
	assert!(
		with.iter().any(|[r, g, b, _]| *r > 150 && *r > *g && *g > *b),
		"orange pixels"
	);
}

#[test]
fn lines_of_the_editor_are_drawn_where_it_puts_them() {
	let Some((mut scene, _)) = plain() else {
		return;
	};
	scene.look_from_above(Some(GraphId::EDITOR));
	scene.render_frames(2);
	let without = scene.image();
	scene.world.world_mut().resource_mut::<GizmoLines>().line(
		DVec3::new(-3.0, 1.5, 1.0),
		DVec3::new(3.0, 1.5, 1.0),
		[0.0, 1.0, 0.0, 1.0],
	);
	scene.render_frames(2);
	let with = scene.image();
	assert!(different(&without, &with) >= 10, "a line across the picture");
	assert!(
		with.iter().any(|[r, g, b, _]| *g > 150 && *r < 100 && *b < 100),
		"green pixels"
	);
}

#[test]
fn a_gizmo_is_seen_through_what_is_in_front_of_it() {
	let Some((mut scene, _)) = plain() else {
		return;
	};
	scene.look_from_above(Some(GraphId::EDITOR));
	// Through the middle of the cube, where the camera looks.
	scene.world.world_mut().resource_mut::<GizmoLines>().line(
		DVec3::new(-0.3, 0.5, 0.0),
		DVec3::new(0.3, 0.5, 0.0),
		[0.0, 1.0, 0.0, 1.0],
	);
	scene.render_frames(3);
	let green = scene
		.image()
		.iter()
		.filter(|[r, g, b, _]| *g > 150 && *r < 100 && *b < 100)
		.count();
	assert!(green >= 5, "the line inside the cube: {green} pixels");
}

#[test]
fn the_renderer_moves_to_another_world_with_its_cache() {
	let Some((mut scene, before)) = plain() else {
		return;
	};
	let installed = uninstall(&mut scene.world).expect("it was installed");
	assert!(uninstall(&mut scene.world).is_none(), "taken out");
	install_again(&mut scene.world, installed);
	scene.render_frames(2);
	assert_eq!(scene.image(), before, "the same picture: the assets stayed loaded");
}
