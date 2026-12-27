//! Pictures on top of the surfaces (`zenith.decals`).

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic)]

mod common;

use std::f32::consts::FRAC_PI_2;

use bevy_ecs::entity::Entity;
use common::{Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat};
use zenith_components::{Time, Transform};
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{
		AssetId,
		import::image::TextureUsage,
		json::{BlendMode, MaterialData},
		ops::import_texture,
	},
	components::{Decal, DirectionalLight, LampUnit, PointLight},
	graph::NodeId,
	settings::RenderSettings,
	units::NITS,
};

const SIDE: u32 = 128;
const MIDDLE: u32 = SIDE / 2;

const fn id(number: u8) -> AssetId {
	AssetId::from_bytes([number; 16])
}

const WHITE: AssetId = id(0xb1);
const RED: AssetId = id(0xb2);
const BLUE: AssetId = id(0xb3);
/// Red metal, and white with its gloss.
const METAL: AssetId = id(0xb4);
const WHITE_METAL: AssetId = id(0xb5);
/// Red with a normal map that leans away from the lights, and white with it.
const LEANING: AssetId = id(0xb6);
const WHITE_LEANING: AssetId = id(0xb7);
/// A picture with four colors.
const FOUR: AssetId = id(0xb8);
const HALF: AssetId = id(0xb9);
/// Between red and blue.
const PURPLE: AssetId = id(0xba);

fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, registry, folder| {
		let mut texture = |name: &str, usage, pixel: &dyn Fn(u32, u32) -> [u8; 4]| {
			let file = folder.join(name);
			image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba(pixel(x, y)))
				.save(&file)
				.expect("write the picture");
			let to = ZPath::new("Assets://Textures").expect("a folder");
			import_texture(project, registry, &file, &to, Some(usage))
				.expect("import it")
				.id
		};
		let leaning = texture("leaning.png", TextureUsage::Normal, &|_, _| [128, 190, 238, 255]);
		let four = texture("four.png", TextureUsage::Color, &|x, y| match (x < 32, y < 32) {
			(true, true) => [255, 0, 0, 255],
			(false, true) => [0, 255, 0, 255],
			(true, false) => [0, 0, 255, 255],
			(false, false) => [0, 0, 0, 0],
		});
		let (white, red) = ([0.7, 0.7, 0.7, 1.0], [0.7, 0.05, 0.05, 1.0]);
		let plain = |uuid, base_color| MaterialData {
			base_color,
			roughness: 0.8,
			metallic: 0.0,
			..MaterialData::new(uuid)
		};
		let metal = |uuid, base_color| MaterialData {
			roughness: 0.3,
			metallic: 1.0,
			..plain(uuid, base_color)
		};
		let bumpy = |uuid, base_color| MaterialData {
			normal_texture: Some(leaning),
			..plain(uuid, base_color)
		};
		let materials = [
			plain(WHITE, white),
			plain(RED, red),
			plain(BLUE, [0.05, 0.05, 0.7, 1.0]),
			plain(PURPLE, [0.375, 0.05, 0.375, 1.0]),
			metal(METAL, red),
			metal(WHITE_METAL, white),
			bumpy(LEANING, red),
			bumpy(WHITE_LEANING, white),
			MaterialData {
				base_color_texture: Some(four),
				blend: BlendMode::Blend,
				..plain(FOUR, [1.0; 4])
			},
			MaterialData {
				blend: BlendMode::Blend,
				..plain(HALF, [0.7, 0.05, 0.05, 0.5])
			},
		];
		for material in materials {
			let path = format!("Assets://Materials/{}.zenithmaterial", material.uuid);
			let text = material.to_text().expect("the text");
			project
				.write(&ZPath::new(&path).expect("a path"), text.as_bytes())
				.expect("write a material");
		}
	})?;
	scene.resize((SIDE, SIDE));
	// ACES does not treat red and blue alike.
	edit_graph(&mut scene, |desc| set_param(desc, NodeId(4), "operator", "none"));
	let sun = DirectionalLight {
		illuminance: 2.0 * NITS,
		shadows: true,
		..DirectionalLight::default()
	};
	let place = Transform {
		orientation: Quat::from_rotation_y(0.5) * Quat::from_rotation_x(-0.9),
		..Transform::default()
	};
	scene.world.world_mut().spawn((sun, place));
	let lamp = PointLight {
		intensity: 3.0 * NITS,
		unit: LampUnit::Candela,
		range: 8.0,
		..PointLight::default()
	};
	let place = Transform {
		position: DVec3::new(-1.0, 1.0, 1.0),
		..Transform::default()
	};
	scene.world.world_mut().spawn((lamp, place));
	Some(scene)
}

/// A floor whose top is at 0, seen from 3 m above it.
fn floor(scene: &mut Scene, material: AssetId) {
	scene.spawn_box_of(material, DVec3::new(0.0, -0.1, 0.0), DVec3::new(20.0, 0.1, 20.0));
	scene.look(DVec3::new(0.0, 3.0, 0.0), 0.0, -FRAC_PI_2);
}

fn put(scene: &mut Scene, decal: Decal, position: DVec3, orientation: Quat) -> Entity {
	let place = Transform {
		position,
		orientation,
		..Transform::default()
	};
	scene.world.world_mut().spawn((decal, place)).id()
}

/// A decal of 1 by 1 by 0.5 m that is thrown down.
fn on_floor(scene: &mut Scene, mut decal: Decal) -> Entity {
	decal.size = [1.0, 1.0, 0.5];
	put(scene, decal, DVec3::ZERO, Quat::from_rotation_x(-FRAC_PI_2))
}

fn of(material: AssetId) -> Decal {
	Decal {
		material,
		..Decal::default()
	}
}

/// The picture of a floor, with a decal on it if there is one.
fn picture_of(material: AssetId, decal: Option<Decal>, msaa: u32) -> Option<Vec<[u8; 4]>> {
	let mut scene = scene()?;
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
	floor(&mut scene, material);
	if let Some(decal) = decal {
		on_floor(&mut scene, decal);
	}
	scene.render_frames(10);
	Some(scene.image())
}

const fn at(image: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
	image[(y * SIDE + x) as usize]
}

/// How far two colors are from each other at most.
fn gap(a: [u8; 4], b: [u8; 4]) -> u8 {
	(0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0)
}

/// The floor with a decal has in the decal the picture of `like`, and around it
/// that of the floor alone.
fn check_like(decal: Decal, like: AssetId, msaa: u32) {
	let (Some(with), Some(right), Some(without)) = (
		picture_of(WHITE, Some(decal), msaa),
		picture_of(like, None, msaa),
		picture_of(WHITE, None, msaa),
	) else {
		return;
	};
	let middle = (MIDDLE, MIDDLE);
	assert!(
		gap(at(&right, middle.0, middle.1), at(&without, middle.0, middle.1)) > 12,
		"the two floors do not look the same"
	);
	// A meter at 3 m, with 60 degrees from top to bottom: 37 of 128 pixels.
	for (y, x) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (y, x))) {
		let away = x.abs_diff(MIDDLE).max(y.abs_diff(MIDDLE));
		let (seen, name) = (at(&with, x, y), if away < 16 { "in" } else { "outside" });
		let right = match away {
			0..16 => at(&right, x, y),
			21.. => at(&without, x, y),
			_ => continue,
		};
		assert!(
			gap(seen, right) <= 3,
			"{name} the decal at {x}, {y}: {seen:?} instead of {right:?}"
		);
	}
}

#[test]
fn a_decal_is_lit_like_the_surface_it_makes() {
	check_like(of(RED), RED, 1);
}

#[test]
fn it_is_the_same_with_more_samples() {
	check_like(of(RED), RED, 4);
}

#[test]
fn it_brings_its_metal_and_its_gloss() {
	check_like(of(METAL), METAL, 1);
	// Without the color.
	let gloss = Decal {
		color: 0.0,
		..of(METAL)
	};
	check_like(gloss, WHITE_METAL, 1);
}

#[test]
fn it_brings_its_bumps() {
	check_like(of(LEANING), LEANING, 1);
	let bumps = Decal {
		color: 0.0,
		gloss: 0.0,
		..of(LEANING)
	};
	check_like(bumps, WHITE_LEANING, 1);
}

#[test]
fn its_picture_stands_upright_and_has_holes() {
	let Some(mut scene) = scene() else {
		return;
	};
	// A wall that is looked at along -Z, the way the decal is thrown.
	scene.spawn_box_of(WHITE, DVec3::new(0.0, 0.0, -0.1), DVec3::new(20.0, 20.0, 0.1));
	scene.look(DVec3::new(0.0, 0.0, 3.0), 0.0, 0.0);
	put(&mut scene, of(FOUR), DVec3::ZERO, Quat::IDENTITY);
	scene.render_frames(10);
	let image = scene.image();
	let brightest = |x: u32, y: u32| {
		let color = at(&image, x, y);
		let most = color[..3].iter().max().copied().unwrap_or(0);
		let others = color[..3].iter().filter(|value| **value > most / 2).count();
		(color[..3].iter().position(|value| *value == most), others)
	};
	assert_eq!(brightest(MIDDLE - 9, MIDDLE - 9), (Some(0), 1), "top left is red");
	assert_eq!(brightest(MIDDLE + 9, MIDDLE - 9), (Some(1), 1), "top right is green");
	assert_eq!(brightest(MIDDLE - 9, MIDDLE + 9), (Some(2), 1), "below is blue");
	assert_eq!(brightest(MIDDLE + 9, MIDDLE + 9).1, 3, "and the last one is a hole");
	// Also at its edge, where a picture that repeats would show its other side.
	let wall = at(&image, MIDDLE + 12, MIDDLE + 26);
	for x in MIDDLE + 4..MIDDLE + 26 {
		let color = at(&image, x, MIDDLE + 9);
		assert!(gap(color, wall) < 12, "at {x}: {color:?} on a wall of {wall:?}");
	}
}

#[test]
fn the_higher_one_is_on_top_and_a_thin_one_lets_through() {
	let Some(mut scene) = scene() else {
		return;
	};
	floor(&mut scene, WHITE);
	let blue = on_floor(&mut scene, Decal { order: 1, ..of(BLUE) });
	on_floor(&mut scene, of(RED));
	scene.render_frames(10);
	let color = at(&scene.image(), MIDDLE, MIDDLE);
	assert!(color[2] / 2 > color[0], "blue is on top: {color:?}");
	let mut change = |order: i32, opacity: f32| {
		let mut decal = scene.world.world_mut().get_mut::<Decal>(blue).expect("the decal");
		(decal.order, decal.opacity) = (order, opacity);
		scene.render_frames(2);
		at(&scene.image(), MIDDLE, MIDDLE)
	};
	let color = change(-1, 1.0);
	assert!(color[0] / 2 > color[2], "red is on top: {color:?}");
	let color = change(1, 0.5);
	let Some(purple) = picture_of(PURPLE, None, 1) else {
		return;
	};
	let purple = at(&purple, MIDDLE, MIDDLE);
	assert!(gap(color, purple) <= 3, "as much of both: {color:?}, not {purple:?}");
	let color = change(1, 0.0);
	assert!(color[0] / 2 > color[2], "there is no blue: {color:?}");
}

#[test]
fn half_an_alpha_is_half_of_it() {
	let half = Decal {
		opacity: 0.5,
		..of(RED)
	};
	let (Some(a), Some(b)) = (picture_of(WHITE, Some(of(HALF)), 1), picture_of(WHITE, Some(half), 1)) else {
		return;
	};
	assert!(gap(at(&a, MIDDLE, MIDDLE), at(&b, MIDDLE, MIDDLE)) <= 1);
}

#[test]
fn it_goes_at_the_end_of_its_lifetime() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.world.world_mut().insert_resource(Time::default());
	floor(&mut scene, WHITE);
	let short = Decal {
		lifetime: 10.0,
		fade_out: 4.0,
		..of(RED)
	};
	on_floor(&mut scene, short);
	scene.render_frames(10);
	let mut after = |seconds: f32| {
		scene.world.world_mut().resource_mut::<Time>().advance(seconds);
		scene.render_frames(2);
		let color = at(&scene.image(), MIDDLE, MIDDLE);
		i32::from(color[0]) - i32::from(color[1])
	};
	let (young, old, gone) = (after(5.0), after(3.0), after(2.5));
	assert!(young > 60, "it is there: {young}");
	assert!((15..young - 15).contains(&old), "it fades: {old} of {young}");
	assert!(gone.abs() < 25 && gone < old, "it is gone: {gone}");
}

#[test]
fn it_stays_in_its_box_and_off_the_sides_of_a_step() {
	let Some(mut scene) = scene() else {
		return;
	};
	floor(&mut scene, WHITE);
	// A box on the floor whose top is over that of the decal, and one that is
	// as high as a step.
	scene.spawn_box_of(WHITE, DVec3::new(-0.25, 0.4, 0.0), DVec3::new(0.2, 0.4, 0.2));
	scene.spawn_box_of(WHITE, DVec3::new(0.25, 0.05, -0.4), DVec3::new(0.2, 0.05, 0.2));
	on_floor(&mut scene, of(RED));
	scene.look(DVec3::new(0.0, 1.5, 2.0), 0.0, -0.64);
	scene.render_frames(10);
	let image = scene.image();
	let is_red = |point: DVec3| {
		// The place of a point in the picture.
		let eye = Quat::from_rotation_x(0.64).as_dquat() * (point - DVec3::new(0.0, 1.5, 2.0));
		let scale = f64::from(MIDDLE) / 30.0_f64.to_radians().tan() / -eye.z;
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // in the picture
		let place = |value: f64| value.mul_add(scale, f64::from(MIDDLE)) as u32;
		let color = at(&image, place(eye.x), place(-eye.y));
		color[0] / 2 > color[2]
	};
	assert!(is_red(DVec3::new(0.0, 0.0, 0.4)), "the floor");
	assert!(is_red(DVec3::new(0.25, 0.1, -0.35)), "the top of the step");
	assert!(!is_red(DVec3::new(0.25, 0.05, -0.2)), "the side of the step");
	assert!(!is_red(DVec3::new(-0.25, 0.8, 0.0)), "what is over the box");
	assert!(!is_red(DVec3::new(0.0, 0.0, 0.9)), "the floor outside");
}

/// Writes `target/tmp/decals.png` to look at.
#[test]
#[ignore = "writes a picture to look at"]
fn write_the_decals() {
	const SIZE: (u32, u32) = (640, 400);
	let Some(mut scene) = scene() else {
		return;
	};
	floor(&mut scene, WHITE);
	scene.spawn_cube(DVec3::new(-0.7, 0.5, -0.6));
	on_floor(&mut scene, of(FOUR));
	let turn = Quat::from_rotation_y(0.4) * Quat::from_rotation_x(-0.8);
	let long = Decal {
		size: [0.6, 0.6, 3.0],
		..of(METAL)
	};
	put(&mut scene, long, DVec3::new(-0.6, 0.8, -0.2), turn);
	put(
		&mut scene,
		of(LEANING),
		DVec3::new(1.2, 0.0, -0.3),
		Quat::from_rotation_x(-FRAC_PI_2),
	);
	scene.resize(SIZE);
	scene.look(DVec3::new(0.0, 1.6, 2.6), 0.0, -0.5);
	scene.render_frames(10);
	write_sheet("decals", SIZE, &[scene.image()]);
}
