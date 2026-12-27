//! Area lights: what they give is compared with the sum over their surface.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, json::MaterialData},
	components::{AreaLight, AreaShape, AreaUnit},
	graph::NodeId,
	units::NITS,
};

const TONEMAP: NodeId = NodeId(4);
const LIGHT_SHADOWS: NodeId = NodeId(20);
const MATTE: AssetId = AssetId::from_bytes([0xa1; 16]);
const GLOSSY: AssetId = AssetId::from_bytes([0xa2; 16]);
const ALBEDO: f32 = 0.5;
/// The cube of the tests is that wide.
const CUBE: f64 = 1.5;
/// Where the pixel right and up of the middle sees the wall: the camera is 4 m
/// away and sees 60 degrees.
const SEEN: Vec3 = Vec3::new(0.036, -0.036, 0.0);

/// A wall that looks at the camera, its surface at z = 0. No tone mapping: the
/// picture is the light.
fn wall(material: AssetId) -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		let matte = MaterialData {
			uuid: MATTE,
			base_color: [ALBEDO, ALBEDO, ALBEDO, 1.0],
			roughness: 1.0,
			metallic: 0.0,
			specular: 0.0,
			..MaterialData::default()
		};
		let glossy = MaterialData {
			uuid: GLOSSY,
			base_color: [1.0; 4],
			roughness: 0.2,
			metallic: 1.0,
			..MaterialData::default()
		};
		for (name, material) in [("matte", matte), ("glossy", glossy)] {
			let path = ZPath::new(&format!("Assets://{name}.zenithmaterial")).expect("a path");
			let text = material.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.spawn_box_of(material, DVec3::new(0.0, 0.0, -0.1), DVec3::new(20.0, 20.0, 0.2) / CUBE);
	scene.render_frames(30);
	Some(scene)
}

fn linear(value: u8) -> f32 {
	let v = f32::from(value) / 255.0;
	if v <= 0.04045 {
		v / 12.92
	} else {
		((v + 0.055) / 1.055).powf(2.4)
	}
}

/// The light in the middle of the wall that `light` adds.
fn added(scene: &mut Scene, light: AreaLight, place: Transform) -> f32 {
	let middle = (SIZE / 2, SIZE / 2);
	let dark = linear(scene.pixel(middle.0, middle.1)[1]);
	let entity = scene.world.world_mut().spawn((light, place)).id();
	scene.render_frames(6);
	let lit = linear(scene.pixel(middle.0, middle.1)[1]);
	scene.world.world_mut().despawn(entity);
	scene.render_frames(1);
	lit - dark
}

fn at(position: DVec3, orientation: Quat) -> Transform {
	Transform {
		position,
		orientation,
		..Transform::default()
	}
}

/// What the wall gives back at [`SEEN`] of a rectangle or a disc that has a
/// luminance of 1: the sum over small pieces.
fn summed(shape: AreaShape, place: &Transform) -> f32 {
	const STEPS: u16 = 200;
	let (half, round) = match shape {
		AreaShape::Rectangle { width, height } => ((width / 2.0, height / 2.0), false),
		AreaShape::Disc { radius } => ((radius, radius), true),
		AreaShape::Tube { length, radius } => ((length / 2.0, radius), false),
	};
	let turn = place.orientation;
	let (right, up, shines) = (turn * Vec3::X, turn * Vec3::Y, turn * Vec3::NEG_Z);
	let piece = 4.0 * half.0 * half.1 / (f32::from(STEPS) * f32::from(STEPS));
	let mut sum = 0.0;
	for i in 0..STEPS {
		for j in 0..STEPS {
			let [x, y] = [i, j].map(|step| 2.0_f32.mul_add((f32::from(step) + 0.5) / f32::from(STEPS), -1.0));
			if round && x.hypot(y) > 1.0 {
				continue;
			}
			let point = place.position.as_vec3() + right * (x * half.0) + up * (y * half.1) - SEEN;
			let squared = point.length_squared();
			let way = point / squared.sqrt();
			sum += way.z.max(0.0) * shines.dot(-way).max(0.0) / squared;
		}
	}
	sum * piece * ALBEDO / std::f32::consts::PI
}

#[test]
fn a_matte_wall_gets_what_the_surface_of_the_light_sends() {
	let Some(mut scene) = wall(MATTE) else {
		return;
	};
	let straight = Quat::IDENTITY;
	let sideways = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
	let panel = AreaShape::Rectangle {
		width: 1.6,
		height: 0.6,
	};
	let disc = AreaShape::Disc { radius: 0.5 };
	let far = AreaShape::Tube {
		length: 0.4,
		radius: 0.05,
	};
	let mut wrong = Vec::new();
	for (name, shape, place, most_off) in [
		("a panel", panel, at(DVec3::new(0.0, 0.0, 1.0), straight), 0.02),
		("to the side", panel, at(DVec3::new(1.0, 0.3, 0.8), straight), 0.02),
		("a near one", panel, at(DVec3::new(0.0, 0.0, 0.2), straight), 0.02),
		("a disc", disc, at(DVec3::new(0.4, 0.0, 0.7), straight), 0.02),
		// Half of it is behind the wall and does not count.
		("half hidden", panel, at(DVec3::new(0.9, 0.0, 0.0), sideways), 0.02),
		("a tube", far, at(DVec3::new(0.0, 0.0, 1.5), straight), 0.02),
	] {
		let wanted = summed(shape, &place);
		// As bright as gives a good middle of the picture.
		let luminance = 0.4 / wanted;
		let light = AreaLight {
			shape,
			intensity: luminance * NITS,
			unit: AreaUnit::Nit,
			range: 1000.0,
			..AreaLight::default()
		};
		let found = added(&mut scene, light, place) / luminance;
		if (found / wanted - 1.0).abs() > most_off {
			wrong.push(format!("{name}: {found:.4}, not {wanted:.4}"));
		}
	}
	assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_light_with_one_side_leaves_what_is_behind_it() {
	let Some(mut scene) = wall(MATTE) else {
		return;
	};
	let away = at(DVec3::new(0.0, 0.0, 1.0), Quat::from_rotation_y(std::f32::consts::PI));
	let mut light = AreaLight {
		intensity: NITS,
		unit: AreaUnit::Nit,
		..AreaLight::default()
	};
	assert!(added(&mut scene, light.clone(), away.clone()).abs() < 0.01);
	light.two_sided = true;
	assert!(added(&mut scene, light, away) > 0.05);
}

#[test]
fn a_window_gives_a_long_highlight_and_a_disc_a_round_one() {
	let Some(mut scene) = wall(GLOSSY) else {
		return;
	};
	let dark: Vec<f32> = scene.image().iter().map(|pixel| linear(pixel[1])).collect();
	let mut size_of = |shape: AreaShape| {
		let light = AreaLight {
			shape,
			intensity: 0.5 * NITS,
			unit: AreaUnit::Nit,
			..AreaLight::default()
		};
		let place = at(DVec3::new(0.0, 0.0, 2.0), Quat::IDENTITY);
		let entity = scene.world.world_mut().spawn((light, place)).id();
		scene.render_frames(2);
		let lit: Vec<f32> = scene
			.image()
			.iter()
			.zip(&dark)
			.map(|(pixel, dark)| linear(pixel[1]) - dark)
			.collect();
		scene.world.world_mut().despawn(entity);
		let side = SIZE as usize;
		let middle = lit[side * side / 2 + side / 2];
		assert!(middle > 0.1, "there is a highlight: {middle}");
		let row = (0..side).filter(|x| lit[side * side / 2 + x] > middle / 2.0).count();
		let column = (0..side).filter(|y| lit[y * side + side / 2] > middle / 2.0).count();
		(row, column)
	};
	let (row, column) = size_of(AreaShape::Rectangle {
		width: 3.0,
		height: 0.4,
	});
	assert!(row > 20 && column < 12, "long: {row} by {column}");
	let (row, column) = size_of(AreaShape::Disc { radius: 0.6 });
	assert!(row.abs_diff(column) <= 1, "round: {row} by {column}");
}

#[test]
fn things_cast_shadows_from_an_area_light() {
	let Some(mut scene) = wall(MATTE) else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, LIGHT_SHADOWS, "point_size", 256));
	// Out of the way of the camera, in the way of the light.
	scene.spawn_box(DVec3::new(0.7, 0.0, 0.7), DVec3::new(0.3, 1.0, 0.5) / CUBE);
	scene.render_frames(10);
	let mut light = AreaLight {
		shape: AreaShape::Rectangle {
			width: 0.2,
			height: 0.2,
		},
		intensity: 200.0 * NITS,
		unit: AreaUnit::Nit,
		..AreaLight::default()
	};
	let place = at(
		DVec3::new(1.4, 0.0, 1.4),
		Quat::from_rotation_y(std::f32::consts::FRAC_PI_4),
	);
	let open = added(&mut scene, light.clone(), place.clone());
	light.shadows = true;
	let shaded = added(&mut scene, light, place);
	assert!(open > 0.05 && shaded < open * 0.2, "{shaded} of {open}");
}
