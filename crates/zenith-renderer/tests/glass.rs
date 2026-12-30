//! What is seen through a glass, and what a glass mirrors of a lamp.

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param};
use glam::DVec3;
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{
		AssetId,
		json::{BlendMode, MaterialData, Transmission},
	},
	components::{LampUnit, PointLight, Projection},
	extract::ExtraViews,
	graph::NodeId,
	units::NITS,
};

const TONEMAP: NodeId = NodeId(4);
const SKY_LIGHT: NodeId = NodeId(21);

const DARK: u8 = 0;
const SHADE: u8 = 1;
const CLEAR: u8 = 2;
const RED: u8 = 3;
const WHITE: u8 = 4;

const fn material(at: u8) -> AssetId {
	let mut bytes = [0xad; 16];
	bytes[0] = at;
	AssetId::from_bytes(bytes)
}

/// A dark world with no tone mapping: a black wall, a shade that glows and
/// blends, a clear glass, a red one, and a wall that glows white.
fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		let black = MaterialData {
			base_color: [0.0, 0.0, 0.0, 1.0],
			roughness: 1.0,
			metallic: 0.0,
			..MaterialData::default()
		};
		let glows = |light: f32| MaterialData {
			emissive: [1.0; 3],
			emissive_intensity: light * NITS,
			..black.clone()
		};
		let glass = |base_color| MaterialData {
			base_color,
			roughness: 0.0,
			metallic: 0.0,
			transmission: Some(Transmission::default()),
			..MaterialData::default()
		};
		let shade = MaterialData {
			blend: BlendMode::Blend,
			..glows(0.5)
		};
		for (at, data) in [
			(DARK, black.clone()),
			(SHADE, shade),
			(CLEAR, glass([1.0; 4])),
			(RED, glass([1.0, 0.0, 0.0, 1.0])),
			(WHITE, glows(0.5)),
		] {
			let data = MaterialData {
				uuid: material(at),
				..data
			};
			let path = ZPath::new(&format!("Assets://Materials/m{at}.zenithmaterial")).expect("a path");
			let text = data.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	edit_graph(&mut scene, |desc| {
		set_param(desc, TONEMAP, "operator", "none");
		set_param(desc, SKY_LIGHT, "diffuse", 0.0);
		set_param(desc, SKY_LIGHT, "specular", 0.0);
	});
	Some(scene)
}

/// A plate of `side` meters that looks to the camera.
fn plate(scene: &mut Scene, at: u8, z: f64, side: f64) {
	scene.spawn_box_of(
		material(at),
		DVec3::new(0.0, 0.0, z),
		DVec3::new(side, side, 0.02) / 1.5,
	);
}

/// The light in the middle of the picture.
fn middle(scene: &Scene) -> [f32; 3] {
	let [red, green, blue, _] = scene.pixel(SIZE / 2, SIZE / 2);
	[red, green, blue].map(|value| {
		let value = f32::from(value) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	})
}

#[test]
fn what_blends_is_seen_through_a_glass() {
	let Some(mut scene) = scene() else {
		return;
	};
	plate(&mut scene, DARK, -3.0, 20.0);
	plate(&mut scene, SHADE, -1.0, 1.0);
	scene.render_frames(20);
	let [alone, ..] = middle(&scene);
	assert!((alone - 0.5).abs() < 0.02, "it glows: {alone}");
	plate(&mut scene, CLEAR, 1.0, 1.5);
	scene.render_frames(20);
	let [behind, ..] = middle(&scene);
	assert!(
		(0.44..0.5).contains(&behind),
		"a clear glass takes 4 to 8 percent of {alone}, and leaves {behind}"
	);
}

#[test]
fn a_glass_is_seen_through_a_glass() {
	let Some(mut scene) = scene() else {
		return;
	};
	plate(&mut scene, WHITE, -3.0, 20.0);
	plate(&mut scene, RED, -1.0, 1.0);
	plate(&mut scene, CLEAR, 1.0, 1.5);
	scene.render_frames(20);
	let [red, green, _] = middle(&scene);
	assert!(red > 0.4 && green < 0.03, "red through red: {red}, green: {green}");
}

#[test]
fn a_glass_mirrors_a_lamp_no_brighter_than_glass_does() {
	/// `BULB` of `standard.wesl`.
	const RADIUS: f32 = 0.03;
	/// What a glass mirrors at a right angle.
	const MIRRORED: f32 = 0.04;
	const WANTED: f32 = 0.5;
	let Some(mut scene) = scene() else {
		return;
	};
	plate(&mut scene, DARK, -3.0, 20.0);
	plate(&mut scene, CLEAR, 0.0, 2.0);
	// The surface of the lamp is as bright as its light, over the disc it is
	// seen as.
	let surface = WANTED / MIRRORED;
	let light = PointLight {
		intensity: surface * std::f32::consts::PI * RADIUS * RADIUS * NITS,
		unit: LampUnit::Candela,
		range: 10.0,
		..PointLight::default()
	};
	let place = Transform {
		position: DVec3::new(0.0, 0.0, 0.2),
		..Transform::default()
	};
	let world = scene.world.world_mut();
	world.spawn((light, place));
	// A long lens: the pixel in the middle is the middle of the highlight.
	world.resource_mut::<ExtraViews>().0[0].projection = Projection::Perspective {
		fov_y: 0.02,
		near: 0.1,
		far: 100.0,
	};
	scene.look(DVec3::new(0.0, 0.0, 5.0), 0.0, 0.0);
	scene.render_frames(20);
	let [found, ..] = middle(&scene);
	assert!(
		(WANTED * 0.6..WANTED * 1.1).contains(&found),
		"the lamp in the glass is {found}, and should be about {WANTED}"
	);
}
