//! What glossy things mirror: the pictures of the reflection probes and the
//! rays through the depth of the screen (`zenith.reflections`).

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic, clippy::cast_precision_loss)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{
		AssetId, builtin,
		json::{MaterialData, Transmission},
	},
	components::{Decal, DirectionalLight, Model, ReflectionProbe},
	graph::{NodeId, SlotRef, desc::LinkDesc},
	reflection::ReflectionProbes,
	units::NITS,
};

const OPAQUE: NodeId = NodeId(3);
const TONEMAP: NodeId = NodeId(4);
const PREPASS: NodeId = NodeId(16);
const RESOLVE: NodeId = NodeId(17);
const LAST_FRAME: NodeId = NodeId(101);
const REFLECTIONS: NodeId = NodeId(102);

const RED: u8 = 0;
const GREEN: u8 = 1;
const DARK: u8 = 2;
const MIRROR: u8 = 3;
/// A dark glass: what it shows is what it mirrors.
const GLASS: u8 = 4;
/// The light of the walls that glow.
const GLOW: f32 = 0.5;
/// Half of the default field of view.
const HALF_VIEW: f64 = std::f64::consts::FRAC_PI_4 / 1.5;

const fn material(at: u8) -> AssetId {
	let mut bytes = [0xcc; 16];
	bytes[0] = at;
	AssetId::from_bytes(bytes)
}

/// Walls that glow red and green, black ones, and a mirror of metal, under the
/// default sky.
fn scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		for (at, base, emissive, metallic, roughness) in [
			(RED, 0.0, [GLOW, 0.0, 0.0], 0.0, 1.0),
			(GREEN, 0.0, [0.0, GLOW, 0.0], 0.0, 1.0),
			(DARK, 0.0, [0.0; 3], 0.0, 1.0),
			(MIRROR, 1.0, [0.0; 3], 1.0, 0.05),
		] {
			let data = MaterialData {
				uuid: material(at),
				base_color: [base, base, base, 1.0],
				emissive,
				emissive_intensity: 1.0 * NITS,
				metallic,
				roughness,
				..MaterialData::default()
			};
			let path = ZPath::new(&format!("Assets://Materials/m{at}.zenithmaterial")).expect("a path");
			let text = data.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
		let glass = MaterialData {
			uuid: material(GLASS),
			base_color: [0.0, 0.0, 0.0, 1.0],
			ior: 2.4,
			roughness: 0.0,
			metallic: 0.0,
			transmission: Some(Transmission::default()),
			..MaterialData::default()
		};
		let path = ZPath::new("Assets://Materials/glass.zenithmaterial").expect("a path");
		let text = glass.to_text().expect("the text");
		project.write(&path, text.as_bytes()).expect("write a material");
	})?;
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	Some(scene)
}

/// A box of `size` meters: the cube of the sample is 1.5 m wide.
fn put(scene: &mut Scene, at: u8, position: [f64; 3], size: [f64; 3]) {
	scene.spawn_box_of(material(at), DVec3::from(position), DVec3::from(size) / 1.5);
}

/// Puts the node into the built-in graph: with rays through the screen, with
/// the probes, or both.
fn reflect(scene: &mut Scene, screen: bool, probes: bool) {
	edit_graph(scene, |desc| {
		for (id, pass) in [(LAST_FRAME, "zenith.last_frame"), (REFLECTIONS, "zenith.reflections")] {
			let mut node = desc.nodes[0].clone();
			node.id = id;
			node.pass = pass.into();
			node.params.clear();
			desc.nodes.push(node);
		}
		set_param(desc, REFLECTIONS, "intensity", if screen { 1.0 } else { 0.0 });
		set_param(desc, REFLECTIONS, "probes", probes);
		for (from, to) in [
			((LAST_FRAME, "last_frame"), (RESOLVE, "last_frame")),
			((LAST_FRAME, "last_frame"), (REFLECTIONS, "last_frame")),
			((PREPASS, "depth"), (REFLECTIONS, "depth")),
			((PREPASS, "gloss"), (REFLECTIONS, "gloss")),
			((PREPASS, "velocity"), (REFLECTIONS, "velocity")),
			((REFLECTIONS, "reflections"), (OPAQUE, "reflections")),
		] {
			desc.links.push(LinkDesc {
				from: SlotRef::new(from.0, from.1),
				to: SlotRef::new(to.0, to.1),
			});
		}
	});
}

/// A probe at `position` in the room of [`room`].
fn probe(scene: &mut Scene, position: DVec3) {
	let probe = ReflectionProbe {
		size: [6.0, 3.0, 6.0],
		offset: (DVec3::new(0.0, 1.5, 0.0) - position).as_vec3().to_array(),
		..ReflectionProbe::default()
	};
	let transform = Transform {
		position,
		..Transform::default()
	};
	scene.world.world_mut().spawn((probe, transform));
}

/// Frames until the probes have their pictures.
fn settle(scene: &mut Scene) {
	scene.render_frames(20);
	for _ in 0..40 {
		scene.render_frames(10);
		let probes = scene.world.world().resource::<ReflectionProbes>();
		if probes.is_settled() && !probes.ready().is_empty() {
			scene.render_frames(2);
			return;
		}
	}
	panic!("the probe has no picture");
}

/// A closed room of 6 by 6 by 3 meters: red on the left, green on the right.
fn room(scene: &mut Scene, floor: u8) {
	put(scene, floor, [0.0, -0.25, 0.0], [7.0, 0.5, 7.0]);
	put(scene, DARK, [0.0, 3.25, 0.0], [7.0, 0.5, 7.0]);
	put(scene, RED, [-3.25, 1.5, 0.0], [0.5, 3.0, 7.0]);
	put(scene, GREEN, [3.25, 1.5, 0.0], [0.5, 3.0, 7.0]);
	put(scene, DARK, [0.0, 1.5, -3.25], [6.0, 3.0, 0.5]);
	put(scene, DARK, [0.0, 1.5, 3.25], [6.0, 3.0, 0.5]);
}

/// The pixel that shows `point` to a camera at `eye` that looks along -z.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // pixels of the picture
fn pixel_of(eye: DVec3, point: DVec3) -> (u32, u32) {
	let to = point - eye;
	let half = f64::from(SIZE) * 0.5;
	let scale = half / HALF_VIEW.tan() / -to.z;
	(to.x.mul_add(scale, half) as u32, to.y.mul_add(-scale, half) as u32)
}

/// The mean of three by three pixels in linear light.
fn light_at(image: &[[u8; 4]], (column, row): (u32, u32)) -> Vec3 {
	let linear = |value: u8| {
		let value = f32::from(value) / 255.0;
		if value <= 0.04045 {
			value / 12.92
		} else {
			((value + 0.055) / 1.055).powf(2.4)
		}
	};
	let mut sum = Vec3::ZERO;
	for y in row - 1..=row + 1 {
		for x in column - 1..=column + 1 {
			let [red, green, blue, _] = image[(y * SIZE + x) as usize];
			sum += Vec3::new(linear(red), linear(green), linear(blue));
		}
	}
	sum / 9.0
}

/// A picture for the eye beside the numbers of the test.
fn keep(name: &str, pictures: &[Vec<[u8; 4]>]) {
	if std::env::var_os("ZENITH_PICTURES").is_some() {
		write_sheet(name, (SIZE, SIZE), pictures);
	}
}

/// Glows like the wall `color`, and has nothing of the sky.
fn assert_glows(light: Vec3, color: Vec3, what: &str) {
	let right = color * GLOW;
	assert!(
		(light - right).abs().max_element() < 0.15 * GLOW,
		"{what}: it has {light}, and should have {right}"
	);
}

#[test]
fn a_metal_ball_in_a_room_mirrors_the_room_and_not_the_sky() {
	let Some(mut scene) = scene() else {
		return;
	};
	room(&mut scene, DARK);
	let ball = Model {
		mesh: builtin::SPHERE,
		material: material(MIRROR),
	};
	let middle = DVec3::new(0.0, 1.5, -1.0);
	let transform = Transform {
		position: middle,
		scale: DVec3::splat(2.0),
		..Transform::default()
	};
	scene.world.world_mut().spawn((ball, transform));
	let eye = DVec3::new(0.0, 1.5, 1.5);
	scene.look(eye, 0.0, 0.0);
	scene.render_frames(20);
	let without = scene.image();
	reflect(&mut scene, true, true);
	probe(&mut scene, DVec3::new(0.0, 1.5, 1.0));
	settle(&mut scene);
	let with = scene.image();
	keep("reflections-ball", &[without.clone(), with.clone()]);

	// Where the ball (1 m) is turned half to the side it mirrors the side
	// walls.
	let side = |to: f64| pixel_of(eye, middle + DVec3::new(to, 0.0, 1.0).normalize());
	let sky = light_at(&without, side(-1.0));
	assert!(sky.z > 0.05, "without the probe it mirrors the sky: {sky}");
	assert_glows(light_at(&with, side(-1.0)), Vec3::X, "the left side");
	assert_glows(light_at(&with, side(1.0)), Vec3::Y, "the right side");
	// And in the middle the black wall behind the camera.
	let front = light_at(&with, pixel_of(eye, middle));
	assert!(front.max_element() < 0.03, "the front: {front}");
	// At its edge it mirrors what is behind it, where the picture of the probe
	// has the ball: that one mirrors the room as well.
	for (at, [_, _, blue, _]) in with.iter().enumerate() {
		assert!(*blue < 60, "the sky is at pixel {}, {}", at % 64, at / 64);
	}
}

/// A glass is not in the depth `zenith.reflections` works on: it had the sky on
/// it in a closed room.
#[test]
fn a_glass_ball_in_a_room_mirrors_the_room_and_not_the_sky() {
	let Some(mut scene) = scene() else {
		return;
	};
	room(&mut scene, DARK);
	let middle = DVec3::new(0.0, 1.5, -1.0);
	scene.world.world_mut().spawn((
		Model {
			mesh: builtin::SPHERE,
			material: material(GLASS),
		},
		Transform {
			position: middle,
			scale: DVec3::splat(2.0),
			..Transform::default()
		},
	));
	let eye = DVec3::new(0.0, 1.5, 1.5);
	scene.look(eye, 0.0, 0.0);
	reflect(&mut scene, true, true);
	scene.render_frames(20);
	let without = scene.image();
	probe(&mut scene, DVec3::new(0.0, 1.5, 1.0));
	settle(&mut scene);
	let with = scene.image();
	keep("reflections-glass", &[without.clone(), with.clone()]);

	let side = |to: f64| pixel_of(eye, middle + DVec3::new(to, 0.0, 1.0).normalize());
	let sky = light_at(&without, side(-1.0));
	assert!(sky.z > 0.01, "without the probe it mirrors the sky: {sky}");
	let (left, right) = (light_at(&with, side(-1.0)), light_at(&with, side(1.0)));
	// It gives back a sixth of the light that meets it straight on, a bit more
	// from the side.
	assert!(left.x > 0.14 * GLOW && left.x < 0.3 * GLOW, "the left side: {left}");
	assert!(right.y > 0.14 * GLOW && right.y < 0.3 * GLOW, "the right side: {right}");
	assert!(left.y.max(left.z) < 0.01, "the left side: {left}");
	assert!(right.x.max(right.z) < 0.01, "the right side: {right}");
}

#[test]
fn the_picture_of_a_probe_is_corrected_by_its_box() {
	let Some(mut scene) = scene() else {
		return;
	};
	room(&mut scene, MIRROR);
	// A stripe on the wall across, and the probe not in the middle of the room.
	put(&mut scene, RED, [1.0, 1.5, -2.95], [0.8, 3.0, 0.1]);
	probe(&mut scene, DVec3::new(-1.0, 1.0, 0.5));
	let eye = DVec3::new(0.0, 1.5, 2.9);
	scene.look(eye, 0.0, 0.0);
	reflect(&mut scene, false, true);
	settle(&mut scene);
	let image = scene.image();
	keep("reflections-box", std::slice::from_ref(&image));
	// A thing is seen in the floor as if it stood under it.
	let mirrored = |x: f64| light_at(&image, pixel_of(eye, DVec3::new(x, -0.7, -2.9)));
	assert_glows(mirrored(1.0), Vec3::X, "the stripe in the floor");
	for beside in [0.3, 1.7] {
		let light = mirrored(beside);
		assert!(light.max_element() < 0.1, "beside the stripe, at {beside}: {light}");
	}
}

#[test]
fn the_pictures_follow_the_sun_of_an_atmosphere() {
	let Some(mut scene) = scene() else {
		return;
	};
	room(&mut scene, DARK);
	let sun = |height: f32| Transform {
		orientation: Quat::from_rotation_x(-height.to_radians()),
		..Transform::default()
	};
	let light = DirectionalLight::default();
	let entity = scene.world.world_mut().spawn((light, sun(40.0))).id();
	reflect(&mut scene, true, true);
	edit_graph(&mut scene, |desc| {
		let air = desc.add_node("zenith.atmosphere", [0.0, 0.0]);
		for node in [NodeId(9), NodeId(21)] {
			desc.connect(SlotRef::new(air, "atmosphere"), SlotRef::new(node, "atmosphere"));
		}
	});
	probe(&mut scene, DVec3::new(0.0, 1.5, 1.0));
	settle(&mut scene);
	let is_settled = |scene: &Scene| scene.world.world().resource::<ReflectionProbes>().is_settled();
	scene.render_frames(30);
	assert!(is_settled(&scene), "the same sun: the pictures stay");
	*scene
		.world
		.world_mut()
		.get_mut::<Transform>(entity)
		.expect("the sun has a place") = sun(20.0);
	scene.render_frames(3);
	assert!(!is_settled(&scene), "another sun: they are taken again");
	settle(&mut scene);
	assert!(is_settled(&scene));
}

/// A black floor with a mirror for a decal is the mirror.
#[test]
fn a_decal_that_is_a_mirror_mirrors_the_room() {
	let eye = DVec3::new(0.0, 1.5, 2.9);
	let picture = |floor: u8, decal: bool| {
		let mut scene = scene()?;
		room(&mut scene, floor);
		put(&mut scene, RED, [0.0, 0.5, -2.0], [1.0, 1.0, 0.2]);
		scene.look(eye, 0.0, 0.0);
		reflect(&mut scene, true, true);
		edit_graph(&mut scene, |desc| {
			desc.connect(SlotRef::new(NodeId(25), "decals"), SlotRef::new(REFLECTIONS, "decals"));
		});
		if decal {
			let decal = Decal {
				material: material(MIRROR),
				size: [6.0, 6.0, 0.2],
				..Decal::default()
			};
			let place = Transform {
				orientation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
				..Transform::default()
			};
			scene.world.world_mut().spawn((decal, place));
		}
		probe(&mut scene, DVec3::new(0.0, 1.5, 1.0));
		settle(&mut scene);
		Some(scene.image())
	};
	let (Some(mirror), Some(decal), Some(black)) = (picture(MIRROR, false), picture(DARK, true), picture(DARK, false))
	else {
		return;
	};
	keep("reflections-decal", &[mirror.clone(), decal.clone(), black.clone()]);
	// In front of the red plate, and beside it, where the walls are mirrored.
	for (place, color) in [
		([0.0, 0.0, -1.5], Vec3::X),
		([-2.2, 0.0, -1.1], Vec3::X),
		([2.2, 0.0, -1.1], Vec3::Y),
	] {
		let at = pixel_of(eye, DVec3::from(place));
		let (right, seen, below) = (light_at(&mirror, at), light_at(&decal, at), light_at(&black, at));
		assert!(right.dot(color) > 0.3 * GLOW, "the floor mirrors at {place:?}: {right}");
		assert!(
			(seen - right).abs().max_element() < 0.06,
			"at {place:?}: {seen}, not {right}"
		);
		assert!(
			below.dot(color) < 0.5 * right.dot(color),
			"the black floor at {place:?}: {below}"
		);
	}
}

#[test]
fn a_wet_floor_mirrors_what_is_on_the_screen() {
	let Some(mut scene) = scene() else {
		return;
	};
	put(&mut scene, MIRROR, [0.0, -0.25, 0.0], [12.0, 0.5, 12.0]);
	put(&mut scene, RED, [-0.6, 0.5, -1.0], [0.6, 1.0, 0.6]);
	put(&mut scene, GREEN, [0.6, 0.5, -1.0], [0.6, 1.0, 0.6]);
	let eye = DVec3::new(0.0, 1.0, 3.0);
	scene.look(eye, 0.0, 0.0);
	scene.render_frames(20);
	let without = scene.image();
	reflect(&mut scene, true, false);
	scene.render_frames(40);
	let with = scene.image();
	keep("reflections-screen", &[without.clone(), with.clone()]);

	let at = |x: f64| pixel_of(eye, DVec3::new(x, -0.4, -0.7));
	assert!(light_at(&without, at(-0.6)).z > 0.05, "it was the sky");
	assert_glows(light_at(&with, at(-0.6)), Vec3::X, "under the red box");
	assert_glows(light_at(&with, at(0.6)), Vec3::Y, "under the green box");
	// Between them there is nothing on the screen: the sky stays.
	let (before, after) = (light_at(&without, at(0.0)), light_at(&with, at(0.0)));
	assert!(
		(before - after).abs().max_element() < 0.05,
		"between them: {before}, and then {after}"
	);
}
