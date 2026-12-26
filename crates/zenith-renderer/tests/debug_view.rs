//! The debug views: a buffer of the graph, or a count, in place of the picture.
//! Skipped where there is no adapter.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]
#![allow(clippy::cast_sign_loss)] // shares and colors are not negative

mod common;

use common::Scene;
use glam::DVec3;
use zenith_components::Transform;
use zenith_renderer::{
	DebugShow, DebugViews, GpuCache, RenderSettings, Renderer,
	components::{DirectionalLight, PointLight},
	debug_view::DebugView,
	extract::ViewSource,
	graph::{GraphId, SlotRef},
};

const SIZE: u32 = 256;
const VIEW: ViewSource = ViewSource::Host(1);

/// A scene of cubes seen from 4 m in front of the origin, everything loaded.
fn scene(cubes: &[DVec3]) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((SIZE, SIZE));
	for cube in cubes {
		scene.spawn_cube(*cube);
	}
	load(&mut scene);
	Some(scene)
}

fn load(scene: &mut Scene) {
	scene.render_frames(1);
	while scene.world.world().resource::<GpuCache>().pending() > 0 {
		scene.render_frames(1);
	}
}

fn show(scene: &mut Scene, view: impl Into<DebugView>) -> Vec<[u8; 4]> {
	scene.world.world_mut().resource_mut::<DebugViews>().set(VIEW, view);
	scene.render_frames(3);
	scene.image()
}

/// The pixel at a share of the picture.
fn at(image: &[[u8; 4]], x: f32, y: f32) -> [u8; 4] {
	let place = |share: f32| (share * SIZE as f32) as usize;
	image[place(y) * SIZE as usize + place(x)]
}

/// Whether two colors are the same but for the steps of a byte.
fn close(a: [u8; 4], b: [u8; 4]) -> bool {
	a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
}

#[test]
fn the_depth_is_a_ramp_over_the_distance() {
	// The front of the cube is 0.75 m nearer than its middle: 2.25 and 6.25 m
	// away.
	let Some(mut scene) = scene(&[DVec3::new(-1.0, 0.0, 1.0), DVec3::new(2.0, 0.0, -3.0)]) else {
		return;
	};
	let before = scene.image();
	for samples in [1, 4] {
		scene.world.world_mut().resource_mut::<RenderSettings>().msaa = samples;
		for (scale, near, far) in [("linear", 0.225, 0.625), ("log", 0.352, 0.796)] {
			let view = DebugView::new(DebugShow::Depth)
				.with("palette", "gray")
				.with("scale", scale);
			let view = if scale == "log" {
				view.with("low", 1.0).with("high", 10.0)
			} else {
				view.with("high", 10.0)
			};
			let image = show(&mut scene, view);
			for (x, share) in [(0.17, near), (0.76, far)] {
				let seen = f32::from(at(&image, x, 0.5)[0]) / 255.0;
				assert!(
					(seen - share).abs() < 0.02,
					"{scale}, {samples} samples: {seen}, not {share}"
				);
			}
			assert_eq!(at(&image, 0.5, 0.05), [0, 0, 0, 255], "nothing is there");
		}
	}
	scene.world.world_mut().resource_mut::<RenderSettings>().msaa = 1;
	scene.world.world_mut().resource_mut::<DebugViews>().clear(VIEW);
	scene.render_frames(3);
	assert_eq!(scene.image(), before, "the picture is back");
}

#[test]
fn the_normals_are_those_of_the_world() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	// From the right: the camera turns, the colors of the sides do not. Red is
	// x.
	scene.look(DVec3::new(4.0, 0.0, 0.0), std::f32::consts::FRAC_PI_2, 0.0);
	let [r, g, b, _] = at(&show(&mut scene, DebugShow::Normal), 0.5, 0.5);
	assert!(
		r > 225 && g.abs_diff(128) < 60 && b.abs_diff(128) < 60,
		"the side at +X: {r} {g} {b}"
	);
	scene.look(DVec3::new(0.0, 0.0, 4.0), 0.0, 0.0);
	let [r, g, b, _] = at(&show(&mut scene, DebugShow::Normal), 0.5, 0.5);
	assert!(
		b > 225 && r.abs_diff(128) < 60 && g.abs_diff(128) < 60,
		"the side at +Z: {r} {g} {b}"
	);
}

#[test]
fn every_entity_has_a_color_of_its_own() {
	let cubes = [-1.2, 0.0, 1.2].map(|x| DVec3::new(x, 0.0, 0.0));
	let Some(mut scene) = scene(&cubes) else {
		return;
	};
	let image = show(&mut scene, DebugShow::EntityId);
	let colors = [0.23, 0.5, 0.77].map(|x| at(&image, x, 0.5));
	for (a, b) in [(0, 1), (1, 2), (0, 2)] {
		assert!(!close(colors[a], colors[b]), "{colors:?}");
	}
	assert!(colors.iter().all(|color| *color != [0, 0, 0, 255]));
	assert_eq!(at(&image, 0.5, 0.05), [0, 0, 0, 255]);
}

#[test]
fn the_overdraw_counts_the_surfaces_over_each_other() {
	// Three in a row, the first with nothing behind it on its left.
	let Some(mut scene) = scene(&[DVec3::new(-0.4, 0.0, 1.0)]) else {
		return;
	};
	scene.spawn_glass(DVec3::new(0.2, 0.0, 2.0), DVec3::splat(0.6));
	load(&mut scene);
	let image = show(
		&mut scene,
		DebugView::new(DebugShow::Overdraw)
			.with("palette", "gray")
			.with("high", 5.0),
	);
	let steps = |x: f32| (f32::from(at(&image, x, 0.5)[0]) / 51.0).round() as u32;
	assert_eq!(steps(0.02), 0, "nothing");
	assert_eq!(steps(0.3), 1, "the cube alone");
	assert!(steps(0.5) >= 2, "the glass in front of the cube: {}", steps(0.5));
}

#[test]
fn the_lights_of_a_cell_are_counted() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	for i in 0..6 {
		scene.world.world_mut().spawn((
			PointLight {
				range: 3.0,
				..PointLight::default()
			},
			Transform {
				position: DVec3::new(f64::from(i) * 0.1, 0.0, 1.0),
				..Transform::default()
			},
		));
	}
	let view = DebugView::new(DebugShow::Lights)
		.with("palette", "gray")
		.with("high", 10.0);
	let image = show(&mut scene, view);
	let count = f32::from(at(&image, 0.5, 0.5)[0]) / 25.5;
	assert!((count - 6.0).abs() < 0.2, "{count} lights");
	assert_eq!(at(&image, 0.5, 0.05), [0, 0, 0, 255], "nothing is there");
}

#[test]
fn the_cascades_follow_the_distance() {
	let Some(mut scene) = scene(&[]) else {
		return;
	};
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: glam::Quat::from_rotation_x(-1.0),
			..Transform::default()
		},
	));
	scene.spawn_box(DVec3::new(0.0, -2.0, -100.0), DVec3::new(100.0, 1.0, 200.0));
	load(&mut scene);
	let image = show(&mut scene, DebugShow::Cascades);
	let mut colors: Vec<[u8; 4]> = Vec::new();
	for y in (130..256).rev() {
		let color = image[y * SIZE as usize + SIZE as usize / 2];
		if colors.last() != Some(&color) {
			colors.push(color);
		}
	}
	colors.retain(|color| *color != [0, 0, 0, 255]);
	assert!((3..=5).contains(&colors.len()), "a band for each: {colors:?}");
	let mut once = colors.clone();
	once.sort_unstable();
	once.dedup();
	assert_eq!(once.len(), colors.len(), "no color comes twice: {colors:?}");
}

#[test]
fn a_far_surface_shows_a_smaller_mip_level() {
	let Some(mut scene) = scene(&[DVec3::new(0.0, 0.0, 3.0)]) else {
		return;
	};
	let near = at(&show(&mut scene, DebugShow::MipLevel), 0.5, 0.5);
	scene.look(DVec3::new(0.0, 0.0, 60.0), 0.0, 0.0);
	let far = at(&show(&mut scene, DebugShow::MipLevel), 0.5, 0.5);
	assert!(near[0] > 200 && near[2] < 80, "near, the large ones: {near:?}");
	assert!(!close(near, far), "far, a small one: {far:?}");
}

#[test]
fn the_wireframe_has_the_edges_of_the_triangles() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	let image = show(&mut scene, DebugView::new(DebugShow::Wireframe).with("wire", 2.0));
	let lit = image.iter().filter(|pixel| pixel[1] > 150).count();
	let dark = image.iter().filter(|pixel| pixel[1] < 60 && pixel[2] > 5).count();
	assert!(lit > 200, "the edges: {lit} pixels");
	assert!(dark > lit, "the surfaces between them: {dark} pixels");
	// The two triangles of the front meet on a diagonal through its middle.
	let around = [-2.0, 0.0, 2.0].map(|by: f32| at(&image, by.mul_add(1.0 / SIZE as f32, 0.5), 0.5));
	assert!(around.iter().any(|pixel| pixel[1] > 150), "the diagonal: {around:?}");
}

#[test]
fn a_texture_of_the_graph_is_shown_as_it_is_at_its_place() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	// The color of the opaque pass, which the sky is drawn into later: there is
	// no sky in it yet, only what the pass was cleared to.
	let slot = {
		let renderer = scene.world.world().resource::<Renderer>();
		let desc = &renderer.graphs().get(GraphId::BUILTIN).expect("the graph").desc;
		let opaque = desc.nodes.iter().find(|node| node.pass == "zenith.opaque");
		SlotRef::new(opaque.expect("the opaque pass").id, "color")
	};
	let image = show(&mut scene, DebugShow::Slot(slot.clone()));
	let clear = [0.1_f32, 0.2, 0.5].map(|c| (1.055_f32.mul_add(c.powf(1.0 / 2.4), -0.055) * 255.0).round() as u8);
	let corner = at(&image, 0.02, 0.02);
	assert!(
		close(corner, [clear[0], clear[1], clear[2], 255]),
		"{corner:?} is {clear:?}"
	);

	let view = DebugView::new(DebugShow::Slot(slot)).with("channel", "b");
	let corner = at(&show(&mut scene, view), 0.02, 0.02);
	assert!(close(corner, [128, 128, 128, 255]), "one channel is gray: {corner:?}");
}

#[test]
fn a_velocity_is_seen_only_when_something_moves() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	let still = at(&show(&mut scene, DebugShow::Velocity), 0.5, 0.5);
	assert_eq!(still, [0, 0, 0, 255]);
	scene.look(DVec3::new(0.2, 0.0, 4.0), 0.0, 0.0);
	scene.render_frames(1);
	let moved = at(&scene.image(), 0.5, 0.5);
	assert!(moved[..3].iter().any(|c| *c > 60), "{moved:?}");
}

#[test]
fn a_view_the_graph_cannot_show_leaves_the_picture() {
	let Some(mut scene) = scene(&[DVec3::ZERO]) else {
		return;
	};
	let before = scene.image();
	let slot = SlotRef::new(zenith_renderer::graph::NodeId(999), "color");
	assert_eq!(show(&mut scene, DebugShow::Slot(slot)), before);
}
