//! The fog that is lit (`zenith.volumetric_fog`).

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]
#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // pixels

mod common;

use common::{Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, json::MaterialData},
	components::{DirectionalLight, LampUnit, PointLight, SpotLight},
	graph::{GraphDesc, NodeId, SlotRef},
	units::NITS,
};

const OPAQUE_MESHES: NodeId = NodeId(14);
const TONEMAP: NodeId = NodeId(4);
const SHADOW: NodeId = NodeId(8);
const SKY: NodeId = NodeId(9);
const GRID: NodeId = NodeId(15);
const RESOLVE: NodeId = NodeId(17);
const LAMP_SHADOWS: NodeId = NodeId(20);
const SKY_LIGHT: NodeId = NodeId(21);

/// The side of the pictures.
const SIDE: u32 = 256;
/// A material that gives no light back.
const BLACK: AssetId = AssetId::from_bytes([0xfa; 16]);

type Params = [(&'static str, f64)];

/// A world with a black sky, a black material and no tone mapping.
fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		let data = MaterialData {
			uuid: BLACK,
			base_color: [0.0, 0.0, 0.0, 1.0],
			roughness: 1.0,
			metallic: 0.0,
			specular: 0.0,
			..MaterialData::default()
		};
		let path = ZPath::new("Assets://Materials/black.zenithmaterial").expect("a path");
		let text = data.to_text().expect("the text");
		project.write(&path, text.as_bytes()).expect("write a material");
	})?;
	scene.resize((SIDE, SIDE));
	edit_graph(&mut scene, |desc| {
		set_param(desc, TONEMAP, "operator", "none");
		set_param(desc, SKY, "intensity", 0.0);
	});
	Some(scene)
}

/// Puts the fog between the resolve and the tone mapping, lit by the sun and
/// the lamps, but not by the sky.
fn with_fog(desc: &mut GraphDesc, params: &Params) -> NodeId {
	let fog = desc.add_node("zenith.volumetric_fog", [1400.0, 300.0]);
	let plain = [
		("height_falloff", 0.0),
		("anisotropy", 0.0),
		("sky_fog", 0.0),
		("ambient", 0.0),
	];
	for (name, value) in plain.iter().chain(params) {
		set_param(desc, fog, name, *value);
	}
	set_param(desc, fog, "cell_pixels", 4);
	for ((from, output), (to, input)) in [
		((RESOLVE, "resolved_color"), (fog, "hdr")),
		((RESOLVE, "resolved_depth"), (fog, "depth")),
		((SHADOW, "shadow_map"), (fog, "shadow_map")),
		((LAMP_SHADOWS, "light_shadows"), (fog, "light_shadows")),
		((GRID, "light_grid"), (fog, "light_grid")),
		((fog, "color"), (TONEMAP, "hdr")),
	] {
		desc.connect(SlotRef::new(from, output), SlotRef::new(to, input));
	}
	fog
}

/// A black box of `size` meters: the cube of the sample is 1.5 m wide.
fn put(scene: &mut Scene, position: [f64; 3], size: [f64; 3]) {
	scene.spawn_box_of(BLACK, DVec3::from(position), DVec3::from(size) / 1.5);
}

fn sun_down(scene: &mut Scene, volumetric: f32) {
	let light = DirectionalLight {
		illuminance: 3.0 * NITS,
		shadows: true,
		volumetric,
		..DirectionalLight::default()
	};
	let transform = Transform {
		orientation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y),
		..Transform::default()
	};
	scene.world.world_mut().spawn((light, transform));
}

/// A long roof with a gap 2 m wide over the middle of the picture.
fn roof_with_a_gap(scene: &mut Scene) {
	for side in [-1.0, 1.0] {
		put(scene, [side * 11.0, 3.0, -12.0], [20.0, 0.4, 60.0]);
	}
}

/// The mean of a square of 8 pixels around (`x`, `y`), in linear light.
fn light_at(image: &[[u8; 4]], x: u32, y: u32) -> f32 {
	let linear = |value: u8| {
		let value = f32::from(value) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	};
	let mut sum = 0.0;
	for row in y - 4..y + 4 {
		for column in x - 4..x + 4 {
			sum += linear(image[(row * SIDE + column) as usize][1]);
		}
	}
	sum / 64.0
}

/// A picture for the eye beside the numbers of the test.
fn keep(name: &str, pictures: &[Vec<[u8; 4]>]) {
	if std::env::var_os("ZENITH_PICTURES").is_some() {
		write_sheet(name, (SIDE, SIDE), pictures);
	}
}

const FRAMES: usize = 80;
const MIDDLE: u32 = SIDE / 2;

#[test]
fn a_shaft_of_light_stands_under_a_gap_in_the_roof() {
	let Some(mut scene) = scene() else {
		return;
	};
	roof_with_a_gap(&mut scene);
	sun_down(&mut scene, 1.0);
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.1), ("distance", 16.0)]);
	});
	scene.render_frames(FRAMES);
	let image = scene.image();
	keep("fog-shaft", std::slice::from_ref(&image));

	// The look down the middle is in the light all the way: 16 m of a fog that
	// takes a tenth away each meter, lit by a sun of 3 that goes to all sides.
	let right = 3.0 / (4.0 * std::f32::consts::PI) * (1.0 - (-1.6_f32).exp());
	let shaft = light_at(&image, MIDDLE, MIDDLE);
	assert!((shaft / right - 1.0).abs() < 0.06, "the shaft is {shaft}, not {right}");
	// To the side the look leaves the light after 1 / (0.75 * tan(30)) = 2.3 m.
	let right = 3.0 / (4.0 * std::f32::consts::PI) * (1.0 - (-0.1_f32 * 2.31 * 1.09).exp());
	for x in [MIDDLE - 96, MIDDLE + 96] {
		let shade = light_at(&image, x, MIDDLE);
		assert!((shade / right - 1.0).abs() < 0.2, "beside it is {shade}, not {right}");
	}
}

#[test]
fn a_light_with_no_strength_in_the_fog_leaves_it_dark() {
	let Some(mut scene) = scene() else {
		return;
	};
	sun_down(&mut scene, 0.0);
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.1)]);
	});
	scene.render_frames(8);
	assert!(light_at(&scene.image(), MIDDLE, MIDDLE) < 0.002);
}

#[test]
fn fog_with_no_density_leaves_the_picture_as_it_is() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	sun_down(&mut scene, 1.0);
	edit_graph(&mut scene, |desc| set_param(desc, SKY, "intensity", 1.0));
	scene.render_frames(10);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.0)]);
	});
	scene.render_frames(10);
	assert!(plain == scene.image(), "the picture changed");
}

#[test]
fn the_cells_and_the_formula_past_them_give_one_fog() {
	let Some(mut scene) = scene() else {
		return;
	};
	// A wall 24 m away behind a box 6 m away; the cells end at 12.
	put(&mut scene, [0.0, 0.0, -21.0], [60.0, 60.0, 2.0]);
	put(&mut scene, [-3.0, 0.0, -3.0], [4.0, 4.0, 2.0]);
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.05), ("distance", 12.0), ("ambient", 1.0)]);
	});
	scene.render_frames(FRAMES);
	let image = scene.image();
	keep("fog-ambient", std::slice::from_ref(&image));
	// The flat light of the lights node, and a fog that swallows none of it.
	for (x, depth) in [(MIDDLE, 24.0_f32), (MIDDLE - 64, 6.0)] {
		let lean = (x as f32 - MIDDLE as f32) / MIDDLE as f32 * 30.0_f32.to_radians().tan();
		let way = depth * lean.hypot(1.0);
		let right = 0.25 * (1.0 - (-0.05 * way).exp());
		let light = light_at(&image, x, MIDDLE);
		assert!(
			(light / right - 1.0).abs() < 0.05,
			"at {depth} m the fog is {light}, not {right}"
		);
	}
}

#[test]
fn the_cone_of_a_lamp_is_seen_in_the_fog_and_ends_at_what_stands_in_it() {
	let Some(mut scene) = scene() else {
		return;
	};
	let lamp = SpotLight {
		intensity: 60.0 * NITS,
		unit: LampUnit::Candela,
		range: 12.0,
		inner_angle: 0.25,
		outer_angle: 0.35,
		shadows: true,
		..SpotLight::default()
	};
	let transform = Transform {
		position: DVec3::new(0.0, 2.2, 0.0),
		orientation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::NEG_Y),
		..Transform::default()
	};
	scene.world.world_mut().spawn((lamp, transform));
	put(&mut scene, [0.0, 0.0, 0.0], [3.0, 0.2, 3.0]);
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.05), ("distance", 16.0)]);
	});
	scene.render_frames(FRAMES);
	let image = scene.image();
	keep("fog-cone", std::slice::from_ref(&image));
	let cone = light_at(&image, MIDDLE, MIDDLE - 56);
	let beside = light_at(&image, MIDDLE + 72, MIDDLE - 56);
	let below = light_at(&image, MIDDLE, MIDDLE + 40);
	assert!(cone > 0.05, "the cone is seen: {cone}");
	assert!(beside < cone * 0.05, "beside it is dark: {beside} against {cone}");
	assert!(below < cone * 0.05, "under the board is dark: {below} against {cone}");
}

/// The cells are wide, and the light has no end at a lamp: its glow was a
/// square, with straight edges where the cells are.
#[test]
fn the_glow_around_a_lamp_is_round() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.world.world_mut().spawn((
		PointLight {
			intensity: 2.0 * NITS,
			unit: LampUnit::Candela,
			range: 12.0,
			..PointLight::default()
		},
		Transform::default(),
	));
	edit_graph(&mut scene, |desc| {
		let fog = with_fog(desc, &[("density", 0.05), ("distance", 16.0)]);
		set_param(desc, fog, "cell_pixels", 12);
	});
	scene.render_frames(FRAMES);
	let image = scene.image();
	keep("fog-glow", std::slice::from_ref(&image));
	let mut inner = f32::INFINITY;
	for radius in [10.0_f32, 18.0, 28.0, 40.0] {
		let ring: Vec<f32> = (0..32)
			.map(|step| {
				let angle = step as f32 * std::f32::consts::TAU / 32.0;
				let at = |way: f32| radius.mul_add(way, MIDDLE as f32).round() as u32;
				light_at(&image, at(angle.cos()), at(angle.sin()))
			})
			.collect();
		let (least, most) = ring
			.iter()
			.fold((f32::INFINITY, 0.0_f32), |(a, b), light| (a.min(*light), b.max(*light)));
		eprintln!("{radius} pixels from the lamp: {least} to {most}");
		assert!(least > 0.01, "there is a glow");
		assert!(most < least * 1.15, "{radius} pixels away it is {least} to {most}");
		assert!(most < inner, "it gets darker outward");
		inner = least;
	}
}

#[test]
fn the_fog_stays_in_its_place_when_the_camera_goes() {
	let Some(mut scene) = scene() else {
		return;
	};
	roof_with_a_gap(&mut scene);
	sun_down(&mut scene, 1.0);
	edit_graph(&mut scene, |desc| {
		with_fog(desc, &[("density", 0.1), ("distance", 16.0)]);
	});
	let steps = 30_u8;
	scene.render_frames(FRAMES);
	for step in 1..=steps {
		let share = f64::from(step) / f64::from(steps);
		scene.look(
			DVec3::new(share * 0.6, share * 0.3, f64::mul_add(share, -0.8, 4.0)),
			0.15 * f32::from(step) / f32::from(steps),
			0.0,
		);
		scene.render_frames(1);
	}
	let moving = scene.image();
	scene.render_frames(FRAMES);
	let still = scene.image();
	keep("fog-moving", &[moving.clone(), still.clone()]);
	let brightest = (16..SIDE - 16)
		.step_by(16)
		.map(|x| light_at(&still, x, MIDDLE))
		.fold(0.0, f32::max);
	assert!(brightest > 0.1, "the shaft is not in the picture: {brightest}");
	let mut worst = 0.0_f32;
	for y in (16..SIDE - 16).step_by(16) {
		for x in (16..SIDE - 16).step_by(16) {
			let (a, b) = (light_at(&moving, x, y), light_at(&still, x, y));
			worst = worst.max((a - b).abs());
		}
	}
	// The shaft has 0.19.
	assert!(worst < 0.02, "the fog is behind by {worst}");
}

#[test]
fn the_fog_of_a_closed_room_does_not_shine_with_the_sky() {
	let Some(mut scene) = scene() else {
		return;
	};
	for (position, size) in [
		([0.0, -0.25, 0.0], [7.0, 0.5, 7.0]),
		([0.0, 3.25, 0.0], [7.0, 0.5, 7.0]),
		([-3.25, 1.5, 0.0], [0.5, 3.0, 7.0]),
		([3.25, 1.5, 0.0], [0.5, 3.0, 7.0]),
		([0.0, 1.5, -3.25], [6.0, 3.0, 0.5]),
		([0.0, 1.5, 3.25], [6.0, 3.0, 0.5]),
	] {
		put(&mut scene, position, size);
	}
	scene.look(DVec3::new(0.0, 1.5, 2.5), 0.0, 0.0);
	let link = |desc: &mut GraphDesc, from: (NodeId, &str), to: (NodeId, &str)| {
		desc.connect(SlotRef::new(from.0, from.1), SlotRef::new(to.0, to.1));
	};
	let mut fog = NodeId(0);
	edit_graph(&mut scene, |desc| {
		fog = with_fog(desc, &[("density", 0.1), ("ambient", 1.0)]);
		link(desc, (SKY_LIGHT, "environment_light"), (fog, "environment_light"));
	});
	scene.render_frames(20);
	let sky = light_at(&scene.image(), MIDDLE, MIDDLE);
	edit_graph(&mut scene, |desc| {
		let probes = desc.add_node("zenith.light_probes", [0.0, -400.0]);
		set_param(desc, probes, "probes_per_frame", 6144);
		link(desc, (OPAQUE_MESHES, "meshes"), (probes, "meshes"));
		link(desc, (SKY_LIGHT, "environment_light"), (probes, "environment_light"));
		link(desc, (probes, "light_field"), (fog, "light_field"));
	});
	scene.render_frames(FRAMES);
	let room = light_at(&scene.image(), MIDDLE, MIDDLE);
	assert!(sky > 0.05, "without the probes the sky shines in it: {sky}");
	assert!(room < sky * 0.05, "with them it is dark: {room} against {sky}");
}
