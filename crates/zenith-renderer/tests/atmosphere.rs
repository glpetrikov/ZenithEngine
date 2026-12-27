//! The sky that is made from the sun (`zenith.atmosphere`), its light, and the
//! air before what is far away (`zenith.aerial_perspective`).

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]

mod common;

use bevy_ecs::entity::Entity;
use common::{Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, json::MaterialData},
	components::DirectionalLight,
	graph::{GraphDesc, NodeId, SlotRef},
	units::NITS,
};

const TONEMAP: NodeId = NodeId(4);
const SHADOW: NodeId = NodeId(8);
const SKY: NodeId = NodeId(9);
const RESOLVE: NodeId = NodeId(17);
const SKY_LIGHT: NodeId = NodeId(21);

const SIDE: u32 = 256;
const WHITE: AssetId = AssetId::from_bytes([0xa1; 16]);
const BLACK: AssetId = AssetId::from_bytes([0xa2; 16]);

fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		for (uuid, name, color) in [(WHITE, "white", 0.8), (BLACK, "black", 0.0)] {
			let data = MaterialData {
				uuid,
				base_color: [color, color, color, 1.0],
				roughness: 1.0,
				metallic: 0.0,
				specular: 0.0,
				..MaterialData::default()
			};
			let path = ZPath::new(&format!("Assets://Materials/{name}.zenithmaterial")).expect("a path");
			let text = data.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	scene.resize((SIDE, SIDE));
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	Some(scene)
}

fn link(desc: &mut GraphDesc, from: (NodeId, &str), to: (NodeId, &str)) {
	desc.connect(SlotRef::new(from.0, from.1), SlotRef::new(to.0, to.1));
}

/// Puts the atmosphere into the built-in graph.
fn with_air(desc: &mut GraphDesc) -> NodeId {
	let air = desc.add_node("zenith.atmosphere", [-480.0, -500.0]);
	link(desc, (air, "atmosphere"), (SKY, "atmosphere"));
	link(desc, (air, "atmosphere"), (SKY_LIGHT, "atmosphere"));
	air
}

fn with_aerial(desc: &mut GraphDesc, air: NodeId) -> NodeId {
	let aerial = desc.add_node("zenith.aerial_perspective", [1400.0, 300.0]);
	link(desc, (RESOLVE, "resolved_color"), (aerial, "hdr"));
	link(desc, (RESOLVE, "resolved_depth"), (aerial, "depth"));
	link(desc, (air, "atmosphere"), (aerial, "atmosphere"));
	link(desc, (aerial, "color"), (TONEMAP, "hdr"));
	aerial
}

/// The sun `height` degrees over the horizon at -Z, where the camera looks.
fn sun_at(height: f32) -> Transform {
	let (up, along) = height.to_radians().sin_cos();
	Transform {
		orientation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(0.0, -up, along)),
		..Transform::default()
	}
}

fn sun(scene: &mut Scene, height: f32) -> Entity {
	let light = DirectionalLight {
		illuminance: 4.0 * NITS,
		shadows: true,
		..DirectionalLight::default()
	};
	scene.world.world_mut().spawn((light, sun_at(height))).id()
}

/// The mean of a square of 8 pixels around (`x`, `y`), in linear light.
fn light_at(image: &[[u8; 4]], x: u32, y: u32) -> Vec3 {
	let linear = |value: u8| {
		let value = f32::from(value) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	};
	let mut sum = Vec3::ZERO;
	for row in y - 4..y + 4 {
		for column in x - 4..x + 4 {
			let pixel = image[(row * SIDE + column) as usize];
			sum += Vec3::new(linear(pixel[0]), linear(pixel[1]), linear(pixel[2]));
		}
	}
	sum / 64.0
}

const MIDDLE: u32 = SIDE / 2;

/// The sky 90 degrees from the sun of `height`, overhead and at the horizon,
/// and a white floor seen from above.
fn day(height: f32) -> Option<[Vec3; 3]> {
	let mut scene = scene()?;
	sun(&mut scene, height);
	scene.spawn_box_of(WHITE, DVec3::new(0.0, -3.0, 0.0), DVec3::new(40.0, 0.2, 40.0));
	edit_graph(&mut scene, |desc| {
		with_air(desc);
	});
	let turn = std::f32::consts::FRAC_PI_2;
	scene.look(DVec3::new(0.0, 1.0, 0.0), turn, 1.3);
	scene.render_frames(8);
	let over = light_at(&scene.image(), MIDDLE, MIDDLE);
	scene.look(DVec3::new(0.0, 1.0, 0.0), turn, 0.0);
	scene.render_frames(2);
	let horizon = light_at(&scene.image(), MIDDLE, MIDDLE - 12);
	scene.look(DVec3::new(0.0, 1.0, 0.0), 0.0, -turn);
	scene.render_frames(2);
	let floor = light_at(&scene.image(), MIDDLE, MIDDLE);
	Some([over, horizon, floor])
}

#[test]
fn the_sky_is_blue_at_noon_and_pale_at_the_horizon() {
	let Some([over, horizon, floor]) = day(55.0) else {
		return;
	};
	assert!(over.z > 2.5 * over.x, "overhead it is blue: {over}");
	assert!((0.1..1.0).contains(&over.z), "and not dark: {over}");
	assert!(
		horizon.x / horizon.z > 1.5 * over.x / over.z,
		"the horizon is paler: {horizon} against {over}"
	);
	assert!(
		horizon.y > 1.5 * over.y,
		"the horizon is brighter: {horizon} against {over}"
	);
	// A floor of 0.8 under a sun of 4 at 55 degrees, of which the air leaves
	// 0.93 of the red and 0.72 of the blue; the light of the sky comes on top,
	// and it is blue.
	let direct = 0.8 / std::f32::consts::PI * 4.0 * 55.0_f32.to_radians().sin();
	let sky = floor - direct * Vec3::new(0.93, 0.84, 0.72);
	assert!(floor.max_element() < 0.99, "the picture is not clipped: {floor}");
	assert!(sky.min_element() > 0.01, "the sky gives light: {sky}");
	assert!(sky.max_element() < 0.3 * direct, "less than the sun: {sky}");
	assert!(sky.z > 1.3 * sky.x, "and it is blue: {sky}");
}

#[test]
fn the_evening_is_red_and_the_night_is_dark() {
	let (Some(noon), Some(evening), Some(night)) = (day(55.0), day(3.0), day(-18.0)) else {
		return;
	};
	let red = |light: Vec3| light.x / light.z.max(1e-5);
	assert!(red(evening[2]) > 1.3 * red(noon[2]), "the floor: {evening:?} {noon:?}");
	assert!(evening[2].y < 0.3 * noon[2].y, "the sun is weak: {evening:?}");
	assert!(evening[0].z > evening[0].x, "overhead it stays blue: {evening:?}");
	for light in night {
		assert!(light.max_element() < 0.01, "the night is dark: {night:?}");
	}
}

#[test]
fn the_disc_of_the_sun_is_where_its_light_comes_from() {
	let Some(mut scene) = scene() else {
		return;
	};
	let sun = sun(&mut scene, 0.0);
	edit_graph(&mut scene, |desc| {
		let air = with_air(desc);
		set_param(desc, air, "sun_size", 4.0);
		set_param(desc, SKY, "intensity", 0.02);
	});
	for height in [10.0_f32, 25.0] {
		*scene
			.world
			.world_mut()
			.get_mut::<Transform>(sun)
			.expect("the sun has a place") = sun_at(height);
		scene.render_frames(4);
		let row = MIDDLE as f32 * (1.0 - height.to_radians().tan() / 30.0_f32.to_radians().tan());
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // in the picture
		let row = row as u32;
		let image = scene.image();
		let (disc, beside) = (light_at(&image, MIDDLE, row), light_at(&image, MIDDLE + 40, row));
		assert!(disc.x > 0.5, "the disc at {height}: {disc}");
		assert!(beside.x < 0.05, "beside it at {height}: {beside}");
	}
}

#[test]
fn far_things_get_the_color_of_the_air_and_near_ones_do_not() {
	let Some(mut scene) = scene() else {
		return;
	};
	sun(&mut scene, 55.0);
	// A black mountain 12 km away, and a black box 10 m away.
	scene.spawn_box_of(
		BLACK,
		DVec3::new(0.0, 0.0, -12_500.0),
		DVec3::new(20_000.0, 2000.0, 600.0),
	);
	scene.spawn_box_of(BLACK, DVec3::new(-4.0, 0.0, -7.0), DVec3::new(4.0, 4.0, 1.0));
	edit_graph(&mut scene, |desc| {
		let air = with_air(desc);
		with_aerial(desc, air);
		set_param(desc, SHADOW, "distance", 100.0);
	});
	scene.render_frames(10);
	let image = scene.image();
	let mountain = light_at(&image, MIDDLE + 60, MIDDLE - 6);
	let near = light_at(&image, MIDDLE - 80, MIDDLE - 6);
	assert!(mountain.z > 0.03, "the mountain is hazy: {mountain}");
	assert!(mountain.z > 1.4 * mountain.x, "and blue: {mountain}");
	assert!(near.max_element() < 0.002, "the box is black: {near}");
}

#[test]
fn a_world_with_no_sun_keeps_its_picture() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.render_frames(10);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| {
		let air = with_air(desc);
		with_aerial(desc, air);
	});
	scene.render_frames(10);
	assert!(plain == scene.image(), "the picture changed");
}

/// Writes `target/tmp/atmosphere.png`: the day from noon to the night, with
/// mountains.
#[test]
#[ignore = "writes a picture to look at"]
fn write_the_day() {
	const SIZE: (u32, u32) = (640, 360);
	let Some(mut scene) = scene() else {
		return;
	};
	scene.resize(SIZE);
	let sun = sun(&mut scene, 50.0);
	for i in 0..14_u8 {
		let i = f64::from(i);
		let away = 2100.0f64.mul_add(i, 2500.0);
		let side = (i * 2.4).sin() * away * 0.55;
		let high = 0.10f64.mul_add(away, 200.0 * (i * 1.7).cos().abs());
		scene.spawn_box_of(
			WHITE,
			DVec3::new(side, 0.0, -away),
			DVec3::new(away * 0.28, high, away * 0.1) / 0.75,
		);
	}
	scene.spawn_box_of(
		WHITE,
		DVec3::new(0.0, -20.0, -15_000.0),
		DVec3::new(60_000.0, 10.0, 30_000.0),
	);
	edit_graph(&mut scene, |desc| {
		set_param(desc, TONEMAP, "operator", "aces");
		let air = with_air(desc);
		with_aerial(desc, air);
	});
	scene.look(DVec3::new(0.0, 60.0, 4.0), 0.0, 0.12);
	let pictures: Vec<_> = [50.0, 14.0, 4.0, 0.0, -5.0]
		.map(|height| {
			*scene
				.world
				.world_mut()
				.get_mut::<Transform>(sun)
				.expect("the sun has a place") = sun_at(height);
			scene.render_frames(8);
			scene.image()
		})
		.into();
	write_sheet("atmosphere", SIZE, &pictures);
}
