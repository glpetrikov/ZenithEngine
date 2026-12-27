//! Units and exposure in the graphs as they come with the engine.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param};
use glam::DVec3;
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	Renderer,
	assets::{AssetId, json::MaterialData},
	components::{DirectionalLight, Sprite},
	graph::{BUILTIN_GRAPH, GraphDesc, NodeId},
};

const AUTO: NodeId = NodeId(27);
const LOCAL: NodeId = NodeId(28);
const BRIGHT: AssetId = AssetId::from_bytes([0xb1; 16]);
const DIM: AssetId = AssetId::from_bytes([0xb2; 16]);

/// The built-in graph as it is, only quick.
fn measure(scene: &mut Scene) {
	let desc = GraphDesc::parse(BUILTIN_GRAPH).expect("the graph");
	scene.world.world_mut().resource_mut::<Renderer>().set_graph(desc);
	edit_graph(scene, |desc| {
		set_param(desc, AUTO, "speed_up", 100.0);
		set_param(desc, AUTO, "speed_down", 100.0);
	});
}

#[test]
fn colors_that_are_no_light_stay_as_they_are() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	let sprite = Sprite {
		// It has no texture: the one of what is missing will do.
		texture: AssetId::from_bytes([0xb3; 16]),
		size: [1.5, 1.5],
		color: [0.2, 0.5, 0.1, 1.0],
		uv_rect: None,
		order: 0,
	};
	scene.world.world_mut().spawn((sprite, Transform::default()));
	scene.render_frames(20);
	let fixed = scene.image();
	measure(&mut scene);
	scene.render_frames(20);
	assert!(scene.image() == fixed, "a world without light is not measured");
}

#[test]
fn a_sunny_day_is_exposed_as_one() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_box(DVec3::ZERO, DVec3::new(20.0, 20.0, 1.0));
	scene
		.world
		.world_mut()
		.spawn((DirectionalLight::default(), Transform::default()));
	scene.render_frames(30);
	let by_hand = scene.pixel(SIZE / 2, SIZE / 2);
	// 100 000 lux at an EV100 of 15 are neither black nor white.
	assert!((60..240).contains(&by_hand[0]), "{by_hand:?}");
}

/// A wall that glows with 8000 nits on the left, as in the sun, and 20 on the
/// right, as by a lamp.
#[test]
fn the_sun_and_a_lamp_are_both_seen() {
	let glow = |uuid, nits| MaterialData {
		uuid,
		base_color: [0.0, 0.0, 0.0, 1.0],
		specular: 0.0,
		emissive: [1.0; 3],
		emissive_intensity: nits,
		..MaterialData::default()
	};
	let Some(mut scene) = Scene::with_own_assets(|project, _, _| {
		for (name, material) in [("bright", glow(BRIGHT, 8000.0)), ("dim", glow(DIM, 20.0))] {
			let path = ZPath::new(&format!("Assets://{name}.zenithmaterial")).expect("a path");
			let text = material.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	}) else {
		return;
	};
	// The cube of the tests is 1.5 wide: the two meet in the middle.
	scene.spawn_box_of(BRIGHT, DVec3::new(-5.0, 0.0, 0.0), DVec3::new(10.0, 20.0, 1.0) / 1.5);
	scene.spawn_box_of(DIM, DVec3::new(5.0, 0.0, 0.0), DVec3::new(10.0, 20.0, 1.0) / 1.5);
	// It lights nothing: these walls only glow. But the world has a light.
	scene.world.world_mut().spawn((
		DirectionalLight {
			illuminance: 0.0,
			..DirectionalLight::default()
		},
		Transform::default(),
	));
	measure(&mut scene);
	let mut sides = |highlights: f64, shadows: f64| {
		edit_graph(&mut scene, |desc| {
			set_param(desc, LOCAL, "highlights", highlights);
			set_param(desc, LOCAL, "shadows", shadows);
		});
		for _ in 0..30 {
			scene.render_frames(1);
			std::thread::sleep(std::time::Duration::from_millis(10));
		}
		[SIZE / 8, SIZE * 7 / 8].map(|x| scene.pixel(x, SIZE / 2)[1])
	};
	let plain = sides(1.0, 1.0);
	let local = sides(0.5, 0.5);
	// More than seven stops under middle gray the wall by the lamp is black.
	// Half as far it is dark and seen.
	assert!(plain[1] < 8, "one exposure loses one of them: {plain:?}");
	assert!(local[0] < 245 && local[1] >= 16, "{local:?} after {plain:?}");
	assert!(local[0] > local[1] + 40, "and the sun is still the brighter: {local:?}");
}
