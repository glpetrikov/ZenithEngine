//! The light that goes from wall to wall (`zenith.light_probes` and
//! `zenith.bounced_light`).

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, json::MaterialData},
	components::DirectionalLight,
	graph::{GraphDesc, NodeId, SlotRef, desc::LinkDesc},
	units::NITS,
};

const TONEMAP: NodeId = NodeId(4);
const OPAQUE: NodeId = NodeId(3);
const MESHES: NodeId = NodeId(14);
const PREPASS: NodeId = NodeId(16);
const RESOLVE: NodeId = NodeId(17);
const LAMP_SHADOWS: NodeId = NodeId(20);
const SKY_LIGHT: NodeId = NodeId(21);
const LAST_FRAME: NodeId = NodeId(101);
const PROBES: NodeId = NodeId(102);
const BOUNCED: NodeId = NodeId(103);

const WHITE: u8 = 0;
const RED: u8 = 1;
const GLOWING: u8 = 2;
const WARM: u8 = 3;
const DARK: u8 = 4;

const fn material(at: u8) -> AssetId {
	let mut bytes = [0xbb; 16];
	bytes[0] = at;
	AssetId::from_bytes(bytes)
}

/// A dark-room scene with a white, a red and a glowing material and no tone
/// mapping.
fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		let plain = MaterialData {
			roughness: 1.0,
			metallic: 0.0,
			..MaterialData::default()
		};
		let materials = [
			(WHITE, [0.8, 0.8, 0.8, 1.0], 0.0),
			(RED, [0.8, 0.02, 0.02, 1.0], 0.0),
			(GLOWING, [0.0, 0.0, 0.0, 1.0], 4.0),
			(WARM, [0.8, 0.8, 0.8, 1.0], 0.05),
			(DARK, [0.0, 0.0, 0.0, 1.0], 0.05),
		];
		for (at, base_color, emissive_intensity) in materials {
			let data = MaterialData {
				uuid: material(at),
				base_color,
				emissive: [1.0, 1.0, 1.0],
				emissive_intensity: emissive_intensity * NITS,
				..plain.clone()
			};
			let path = ZPath::new(&format!("Assets://Materials/m{at}.zenithmaterial")).expect("a path");
			let text = data.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	Some(scene)
}

/// A box of `size` meters: the cube of the sample is 1.5 m wide.
fn put(scene: &mut Scene, material: AssetId, position: DVec3, size: DVec3) {
	scene.spawn_box_of(material, position, size / 1.5);
}

/// Puts the passes of the bounced light into the built-in graph. The probes are
/// all filled every frame, so a few frames are enough.
fn bounce(scene: &mut Scene) {
	edit_graph(scene, |desc| {
		for (id, pass) in [
			(LAST_FRAME, "zenith.last_frame"),
			(PROBES, "zenith.light_probes"),
			(BOUNCED, "zenith.bounced_light"),
		] {
			let mut node = desc.nodes[0].clone();
			node.id = id;
			node.pass = pass.into();
			node.params.clear();
			desc.nodes.push(node);
		}
		set_param(desc, PROBES, "probes_per_frame", 6144);
		set_param(desc, PROBES, "rays", 64);
		set_param(desc, PROBES, "memory", 8);
		for (from, to) in [
			((LAST_FRAME, "last_frame"), (RESOLVE, "last_frame")),
			((LAST_FRAME, "last_frame"), (BOUNCED, "last_frame")),
			((MESHES, "meshes"), (PROBES, "meshes")),
			((LAMP_SHADOWS, "light_shadows"), (PROBES, "light_shadows")),
			((SKY_LIGHT, "environment_light"), (PROBES, "environment_light")),
			((PROBES, "light_field"), (BOUNCED, "light_field")),
			((PREPASS, "depth"), (BOUNCED, "depth")),
			((PREPASS, "normal"), (BOUNCED, "normal")),
			((PREPASS, "velocity"), (BOUNCED, "velocity")),
			((BOUNCED, "bounced_light"), (OPAQUE, "bounced_light")),
		] {
			desc.links.push(LinkDesc {
				from: SlotRef::new(from.0, from.1),
				to: SlotRef::new(to.0, to.1),
			});
		}
	});
}

/// No light but that of the lamps and the sun.
fn no_sky(desc: &mut GraphDesc) {
	set_param(desc, SKY_LIGHT, "diffuse", 0.0);
	set_param(desc, SKY_LIGHT, "specular", 0.0);
}

fn sun(scene: &mut Scene, direction: Vec3, illuminance: f32) {
	let light = DirectionalLight {
		illuminance: illuminance * NITS,
		shadows: true,
		..DirectionalLight::default()
	};
	let transform = Transform {
		orientation: Quat::from_rotation_arc(Vec3::NEG_Z, direction.normalize()),
		..Transform::default()
	};
	scene.world.world_mut().spawn((light, transform));
}

/// The mean of the square of `side` pixels around (`x`, `y`), in linear light.
fn light_at(image: &[[u8; 4]], column: u32, row: u32, side: u32) -> Vec3 {
	let linear = |value: u8| {
		let value = f32::from(value) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	};
	let mut sum = Vec3::ZERO;
	for y in row - side / 2..row + side.div_ceil(2) {
		for x in column - side / 2..column + side.div_ceil(2) {
			let [red, green, blue, _] = image[(y * SIZE + x) as usize];
			sum += Vec3::new(linear(red), linear(green), linear(blue));
		}
	}
	sum / (side * side) as f32
}

/// A picture for the eye beside the numbers of the test.
fn keep(name: &str, pictures: &[Vec<[u8; 4]>]) {
	if std::env::var_os("ZENITH_PICTURES").is_some() {
		write_sheet(name, (SIZE, SIZE), pictures);
	}
}

const FRAMES: usize = 50;

#[test]
fn a_red_wall_colors_the_white_floor_beside_it() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(
		&mut scene,
		material(WHITE),
		DVec3::new(0.0, -0.25, 0.0),
		DVec3::new(12.0, 0.5, 12.0),
	);
	put(
		&mut scene,
		material(RED),
		DVec3::new(-2.25, 1.5, 0.0),
		DVec3::new(0.5, 3.0, 12.0),
	);
	// It shines on the wall, and on the floor.
	sun(&mut scene, Vec3::new(-1.0, -0.6, 0.0), 3.0);
	scene.look(DVec3::new(1.0, 7.0, 0.0), 0.0, -std::f32::consts::FRAC_PI_2);
	edit_graph(&mut scene, no_sky);
	scene.render_frames(8);
	let without = scene.image();
	bounce(&mut scene);
	scene.render_frames(FRAMES);
	let with = scene.image();
	keep("bounced-red-wall", &[without.clone(), with.clone()]);

	// The wall ends at x = -2, 3 m left of the middle: a pixel is about 0.13 m.
	let redness = |image: &[[u8; 4]], x: u32| {
		let light = light_at(image, x, 32, 4);
		light.x / light.y.max(1e-4)
	};
	let (near, far) = (12, 58);
	assert!(
		(redness(&without, near) - 1.0).abs() < 0.03,
		"without it the floor is white: {}",
		redness(&without, near)
	);
	assert!(redness(&with, near) > 1.1, "near the wall: {}", redness(&with, near));
	assert!(
		redness(&with, near) > redness(&with, far) + 0.05,
		"near {}, far {}",
		redness(&with, near),
		redness(&with, far)
	);
}

/// A white room of 6 by 6 by 3 meters with a window in the wall on the right;
/// the camera stands in a corner and looks at the one across.
fn room_of(scene: &mut Scene, walls: u8, window: bool) {
	let mut wall = |position: [f64; 3], size: [f64; 3]| {
		put(scene, material(walls), DVec3::from(position), DVec3::from(size));
	};
	wall([0.0, -0.25, 0.0], [7.0, 0.5, 7.0]);
	wall([0.0, 3.25, 0.0], [7.0, 0.5, 7.0]);
	wall([-3.25, 1.5, 0.0], [0.5, 3.0, 7.0]);
	wall([0.0, 1.5, -3.25], [6.0, 3.0, 0.5]);
	wall([0.0, 1.5, 3.25], [6.0, 3.0, 0.5]);
	if window {
		wall([3.25, 0.4, 0.0], [0.5, 0.8, 7.0]);
		wall([3.25, 2.7, 0.0], [0.5, 0.6, 7.0]);
		wall([3.25, 1.6, -2.25], [0.5, 1.6, 2.5]);
		wall([3.25, 1.6, 2.25], [0.5, 1.6, 2.5]);
	} else {
		wall([3.25, 1.5, 0.0], [0.5, 3.0, 7.0]);
	}
}

/// The light in the corner of a room without a sky, and the picture.
fn corner_of(walls: u8, window: bool) -> Option<(f32, Vec<[u8; 4]>)> {
	let mut scene = scene()?;
	room_of(&mut scene, walls, window);
	if walls == WHITE {
		sun(&mut scene, Vec3::new(-1.0, -0.7, 0.0), 5.0);
	}
	scene.look(DVec3::new(2.5, 1.6, 2.5), std::f32::consts::FRAC_PI_4, 0.0);
	bounce(&mut scene);
	edit_graph(&mut scene, no_sky);
	scene.render_frames(FRAMES * 2);
	let image = scene.image();
	// The corner is in the middle of the picture; the sun does not get there.
	Some((light_at(&image, 32, 32, 8).y, image))
}

#[test]
fn a_room_is_lit_through_its_window_and_dark_without_one() {
	let (Some((open, first)), Some((closed, second))) = (corner_of(WHITE, true), corner_of(WHITE, false)) else {
		return;
	};
	keep("bounced-room", &[first, second]);
	// What a path tracer finds there for a room of these sizes: walls that give
	// back 80 %, a sun of 5, and all the bounces.
	let right = 0.0576;
	assert!(
		(open / right - 1.0).abs() < 0.3,
		"the corner has {open}, and should have {right}"
	);
	assert!(closed < 0.0005, "no light comes through the walls: {closed}");
}

#[test]
fn light_goes_from_wall_to_wall_until_it_is_used_up() {
	let (Some((all, _)), Some((alone, _))) = (corner_of(WARM, false), corner_of(DARK, false)) else {
		return;
	};
	assert!((alone - 0.05).abs() < 0.002, "black walls give back nothing: {alone}");
	// Of the light of a closed room 80 % comes back each time: 0.05 / (1 -
	// 0.8).
	assert!((all / 0.25 - 1.0).abs() < 0.12, "{all}, and should be 0.25");
}

#[test]
fn under_the_open_sky_little_changes() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(
		&mut scene,
		material(WHITE),
		DVec3::new(0.0, -0.25, 0.0),
		DVec3::new(40.0, 0.5, 40.0),
	);
	scene.look(DVec3::new(0.0, 5.0, 0.0), 0.0, -std::f32::consts::FRAC_PI_2);
	scene.render_frames(8);
	let without = light_at(&scene.image(), 32, 32, 32);
	bounce(&mut scene);
	scene.render_frames(FRAMES);
	let with = light_at(&scene.image(), 32, 32, 32);
	let change = (with / without - Vec3::ONE).abs().max_element();
	assert!(change < 0.1, "without {without}, with {with}");
}

#[test]
fn a_thing_that_glows_lights_the_floor() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(
		&mut scene,
		material(WHITE),
		DVec3::new(0.0, -0.25, 0.0),
		DVec3::new(12.0, 0.5, 12.0),
	);
	put(
		&mut scene,
		material(GLOWING),
		DVec3::new(0.0, 1.5, -2.0),
		DVec3::new(3.0, 1.0, 0.5),
	);
	scene.look(DVec3::new(0.0, 3.0, 1.0), 0.0, -std::f32::consts::FRAC_PI_2);
	edit_graph(&mut scene, no_sky);
	scene.render_frames(8);
	let without = light_at(&scene.image(), 32, 32, 8);
	bounce(&mut scene);
	scene.render_frames(FRAMES);
	let image = scene.image();
	keep("bounced-glow", std::slice::from_ref(&image));
	let with = light_at(&image, 32, 32, 8);
	assert!(without.max_element() < 0.001, "it is dark: {without}");
	// The number of a path tracer for the same boxes.
	let right = 0.125;
	assert!(
		(with.y / right - 1.0).abs() < 0.3,
		"it has {with}, and should have {right}"
	);
}

#[test]
fn what_moved_is_not_where_it_was() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(
		&mut scene,
		material(WHITE),
		DVec3::new(0.0, -0.25, 0.0),
		DVec3::new(12.0, 0.5, 12.0),
	);
	put(
		&mut scene,
		material(GLOWING),
		DVec3::new(0.0, 1.5, -2.0),
		DVec3::new(3.0, 1.0, 0.5),
	);
	scene.look(DVec3::new(0.0, 5.0, 1.0), 0.0, -std::f32::consts::FRAC_PI_2);
	edit_graph(&mut scene, no_sky);
	bounce(&mut scene);
	scene.render_frames(FRAMES);
	let lit = light_at(&scene.image(), 32, 32, 8);
	let world = scene.world.world_mut();
	let mut models = world.query::<(&zenith_renderer::components::Model, &mut Transform)>();
	for (model, mut transform) in models.iter_mut(world) {
		if model.material == material(GLOWING) {
			transform.position.y = -40.0;
		}
	}
	scene.render_frames(FRAMES);
	let gone = light_at(&scene.image(), 32, 32, 8);
	assert!(
		gone.max_element() < lit.max_element() * 0.1,
		"it was {lit}, and is {gone}"
	);
}

#[test]
fn a_light_a_thousand_times_as_bright_is_forgotten_at_once() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(
		&mut scene,
		material(WHITE),
		DVec3::new(0.0, -0.25, 0.0),
		DVec3::new(12.0, 0.5, 12.0),
	);
	put(
		&mut scene,
		material(RED),
		DVec3::new(-2.25, 1.5, 0.0),
		DVec3::new(0.5, 3.0, 12.0),
	);
	sun(&mut scene, Vec3::new(-1.0, -0.6, 0.0), 1000.0);
	scene.look(DVec3::new(1.0, 7.0, 0.0), 0.0, -std::f32::consts::FRAC_PI_2);
	edit_graph(&mut scene, no_sky);
	bounce(&mut scene);
	scene.render_frames(FRAMES);
	let world = scene.world.world_mut();
	for mut light in world.query::<&mut DirectionalLight>().iter_mut(world) {
		light.illuminance = NITS;
	}
	// The probes are all filled every frame: a few times is enough for what
	// bounces.
	scene.render_frames(12);
	let soon = light_at(&scene.image(), 14, 32, 6);
	scene.render_frames(100);
	let later = light_at(&scene.image(), 14, 32, 6);
	assert!(
		(soon - later).abs().max_element() < later.max_element() * 0.1,
		"{soon} soon after the change, {later} much later"
	);
}
