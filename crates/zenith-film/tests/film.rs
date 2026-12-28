//! Films small worlds and compares the frames.

#![allow(clippy::expect_used, clippy::panic, clippy::indexing_slicing)] // tests may panic

#[path = "../../zenith-renderer/tests/common/device.rs"]
mod device;
#[allow(dead_code)]
#[path = "../../zenith-renderer/tests/common/turn.rs"]
mod turn;

use std::sync::Arc;

use bevy_ecs::{
	component::Component,
	system::{Query, Res},
};
use device::device;
use glam::{DVec3, Quat, Vec3};
use turn::Turn;
use zenith_components::{IsActive, Name, Transform};
use zenith_filesystem::Project;
use zenith_film::{Files, Film, Format, Frame, Recorder, Shot};
use zenith_renderer::{
	RenderSettings, Renderer,
	assets::builtin,
	components::{Camera, DirectionalLight, Model, PointLight},
	graph::{GraphDesc, GraphId, SlotRef},
	wgpu,
};
use zenith_world::{Time, World};

const SIZE: u32 = 128;
/// The sample project: the built-in models are loaded through one as well.
const SAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/Test");

/// What turns around its Z axis, in turns a second.
#[derive(Component)]
struct Turns(f64);

#[allow(clippy::needless_pass_by_value)] // a system
fn turn_wheels(time: Res<Time>, mut wheels: Query<(&mut Transform, &Turns)>) {
	for (mut place, turns) in &mut wheels {
		place.orientation = Quat::from_rotation_z((time.elapsed * turns.0 * std::f64::consts::TAU) as f32);
	}
}

#[allow(clippy::needless_pass_by_value)] // a system
fn sleep_now_and_then(time: Res<Time>) {
	if time.frame % 2 == 1 {
		std::thread::sleep(std::time::Duration::from_millis(40));
	}
}

fn camera(world: &mut World, name: &str, position: DVec3, turn: f32) {
	world.world_mut().spawn((
		Name { name: name.into() },
		Transform {
			position,
			orientation: Quat::from_rotation_y(turn),
			..Transform::default()
		},
		Camera::default(),
		IsActive::new(true),
	));
}

/// A wheel with spokes under a sun, a lamp in front of a wall, and two
/// cameras. It is a world that can be saved, but for what turns the wheel.
fn world(turns: f64, edit: impl FnOnce(&mut GraphDesc)) -> Option<World> {
	let Some((device, queue)) = device() else {
		eprintln!("no adapter: skipped");
		return None;
	};
	let mut world = World::new("w");
	zenith_renderer::register_components(world.registry_mut());
	let mut renderer = Renderer::from_device(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
	let mut desc = renderer.graphs().get(GraphId::BUILTIN).expect("the graph").desc.clone();
	for node in &mut desc.nodes {
		if node.pass == "zenith.shadow" || node.pass == "zenith.light_shadows" {
			node.params.insert("size".into(), 1024.into());
		}
	}
	edit(&mut desc);
	renderer.set_graph(desc);
	zenith_renderer::install(&mut world, renderer, RenderSettings::default());
	let project = Project::open(SAMPLE).expect("open the sample");
	zenith_renderer::install_project(&mut world, Arc::new(project)).expect("its assets");
	let ecs = world.world_mut();
	let model = |mesh| Model {
		mesh,
		material: builtin::MATERIAL,
	};
	for spoke in 0..3_u8 {
		// They are of no parent: each turns by itself, with a start of its own.
		ecs.spawn((
			model(builtin::CUBE),
			Transform {
				position: DVec3::new(0.0, 0.0, f64::from(spoke) * 0.1),
				scale: DVec3::new(f64::from(spoke).mul_add(0.05, 0.12), 1.8, 0.1),
				..Transform::default()
			},
			Turns(turns * (1.0 + f64::from(spoke))),
		));
	}
	ecs.spawn((
		model(builtin::CUBE),
		Transform {
			position: DVec3::new(0.0, 0.0, -2.0),
			scale: DVec3::new(6.0, 6.0, 0.2),
			..Transform::default()
		},
	));
	ecs.spawn((
		DirectionalLight {
			illuminance: 100_000.0,
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(0.4, -0.6, -1.0).normalize()),
			..Transform::default()
		},
	));
	ecs.spawn((
		PointLight {
			intensity: 3_000_000.0,
			..PointLight::default()
		},
		Transform {
			position: DVec3::new(1.3, 1.0, -1.7),
			..Transform::default()
		},
	));
	world.schedule_mut().add_systems(turn_wheels);
	camera(&mut world, "Front", DVec3::new(0.0, 0.0, 3.0), 0.0);
	camera(&mut world, "Side", DVec3::new(2.4, 0.3, 2.0), 0.8);
	Some(world)
}

fn film(samples: u32, shots: &[(&str, f64, f64)]) -> Film {
	Film {
		size: [SIZE; 2],
		samples,
		warm_up: 24,
		shots: shots
			.iter()
			.map(|(camera, from, to)| Shot {
				camera: (*camera).into(),
				from: *from,
				to: *to,
			})
			.collect(),
		..Film::default()
	}
}

fn frames(world: World, film: &Film, range: std::ops::Range<usize>) -> Vec<Frame> {
	let mut frames = Vec::new();
	let mut recorder = Recorder::new(world, zenith_renderer::schedule(), film)
		.expect("a film")
		.with_light(true);
	recorder
		.record(range, |frame| {
			frames.push(frame);
			Ok(())
		})
		.expect("the frames");
	frames
}

/// The mean difference of two pictures, in steps of 255.
fn difference(a: &Frame, b: &Frame) -> f32 {
	let steps = a.picture.iter().zip(&b.picture);
	let sum: u32 = steps
		.flat_map(|(a, b)| (0..3).map(|i| u32::from(a[i].abs_diff(b[i]))))
		.sum();
	sum as f32 / (a.picture.len() * 3) as f32
}

/// Writes what was filmed to `FILM_PICTURES`, if that is set, to be looked at.
fn show(name: &str, frames: &[&Frame]) {
	if let Some(folder) = std::env::var_os("FILM_PICTURES") {
		let files = Files::new(folder, name, Format::Png).expect("a folder");
		for (number, frame) in frames.iter().enumerate() {
			let frame = Frame {
				number,
				..(*frame).clone()
			};
			files.write(&frame).expect("write it");
		}
	}
}

const TWO_FRAMES: f64 = 2.0 / 24.0;

#[test]
fn a_slow_frame_changes_nothing() {
	let _turn = Turn::wait();
	let film = film(4, &[("Front", 0.0, 2.0 * TWO_FRAMES)]);
	let Some(fast) = world(0.5, |_| {}) else {
		return;
	};
	let mut slow = world(0.5, |_| {}).expect("a second world");
	slow.schedule_mut().add_systems(sleep_now_and_then);
	let fast = frames(fast, &film, 0..4);
	let slow = frames(slow, &film, 0..4);
	show("wheel", &fast.iter().collect::<Vec<_>>());
	assert!(difference(&fast[0], &fast[3]) > 1.0, "the wheel turns");
	assert!(fast == slow, "every bit of the frames is the same");
}

#[test]
fn the_light_of_a_frame_is_more_than_what_is_seen() {
	let _turn = Turn::wait();
	let Some(world) = world(0.0, |_| {}) else {
		return;
	};
	let film = film(1, &[("Front", 0.0, TWO_FRAMES)]);
	let frames = frames(world, &film, 1..2);
	assert_eq!(frames[0].number, 1);
	let light = frames[0].light.as_ref().expect("the light");
	let brightest = light.iter().map(|p| p[1].to_f32()).fold(0.0, f32::max);
	assert!(
		brightest > 1.5,
		"the wall at the lamp is brighter than white: {brightest}"
	);
	let folder = tempfile::tempdir().expect("a folder");
	let files = Files::new(folder.path(), "film", Format::Both).expect("a folder");
	files.write(&frames[0]).expect("write it");
	assert!(files.path(1, "exr").exists() && files.path(1, "png").exists());
}

/// The effects that look at more of the picture than one pixel.
fn effects_of_the_screen(desc: &mut GraphDesc) {
	let node = |desc: &GraphDesc, pass: &str| desc.nodes.iter().find(|node| node.pass == pass).map(|node| node.id);
	let tonemap = node(desc, "zenith.tonemap").expect("a tone mapping");
	let to = SlotRef::new(tonemap, "hdr");
	let from = desc
		.links
		.iter()
		.find(|link| link.to == to)
		.expect("its picture")
		.from
		.clone();
	let bloom = desc.add_node("zenith.bloom", [0.0, 0.0]);
	desc.connect(from, SlotRef::new(bloom, "hdr"));
	desc.connect(SlotRef::new(bloom, "hdr"), to);
	let params = &mut desc.node_mut(bloom).expect("the bloom").params;
	params.insert("intensity".into(), 0.2.into());
	params.insert("threshold".into(), 0.8.into());
	let params = &mut desc.node_mut(tonemap).expect("the tone mapping").params;
	params.insert("vignette".into(), 0.8.into());
}

#[test]
fn a_picture_of_tiles_is_that_of_one_piece() {
	let _turn = Turn::wait();
	let shot = [("Front", 0.0, 1.0 / 24.0)];
	let taken = |tiles| {
		let film = Film {
			// A tile of 32 pixels is no picture any more: the bloom has no
			// smaller ones to be made of.
			size: [2 * SIZE; 2],
			tiles,
			..film(16, &shot)
		};
		Some(frames(world(0.0, effects_of_the_screen)?, &film, 0..1).remove(0))
	};
	let Some(whole) = taken(1) else {
		return;
	};
	let without = Film {
		size: [2 * SIZE; 2],
		..film(16, &shot)
	};
	let plain = frames(world(0.0, |_| {}).expect("a world"), &without, 0..1).remove(0);
	let effects = difference(&whole, &plain);
	for tiles in [2, 4] {
		let tiled = taken(tiles).expect("a picture");
		show("tiles", &[&whole, &tiled, &plain]);
		assert_eq!(tiled.size, whole.size);
		let apart = difference(&whole, &tiled);
		// Two pixels next to each other come from two tiles: a tile with
		// another exposure would be seen as stripes.
		let step = |frame: &Frame| {
			let mut columns = [0_i64; 2];
			for (at, p) in frame.picture.iter().enumerate() {
				columns[at % 2] += i64::from(p[1]);
			}
			(columns[0] - columns[1]) as f32 / (frame.picture.len() / 2) as f32
		};
		let stripes = (step(&whole) - step(&tiled)).abs();
		eprintln!("{tiles} tiles a side: {apart} apart, stripes {stripes}, the effects {effects}");
		assert!(effects > 4.0, "the effects are seen: {effects}");
		assert!(apart < 1.0, "{apart}");
		assert!(stripes < 0.1, "{stripes}");
	}
}

#[test]
fn a_wheel_that_turns_is_blurred_smoothly() {
	let _turn = Turn::wait();
	let taken = |samples| {
		let film = film(samples, &[("Front", 0.0, 1.0 / 24.0)]);
		Some(frames(world(1.5, |_| {})?, &film, 0..1).remove(0))
	};
	let Some(best) = taken(1024) else {
		return;
	};
	let taken = [1, 8, 64].map(|samples| taken(samples).expect("a frame"));
	show("blur", &[&taken[0], &taken[1], &taken[2], &best]);
	let [one, few, many] = [0, 1, 2].map(|i| difference(&best, &taken[i]));
	eprintln!("away from 1024 samples: 1 {one}, 8 {few}, 64 {many}");
	// The wheel is a small part of the picture.
	assert!(one > 0.5, "without the blur it is another picture: {one}");
	assert!(many < few / 2.0 && many < 0.1, "8 samples {few}, 64 samples {many}");
}

/// What goes by the frames before: the TAA, besides the exposure.
fn effects_that_remember(desc: &mut GraphDesc) {
	let node = |desc: &GraphDesc, pass: &str| desc.nodes.iter().find(|node| node.pass == pass).map(|node| node.id);
	let resolve = node(desc, "zenith.resolve").expect("the resolved textures");
	let from = SlotRef::new(resolve, "resolved_color");
	let taa = desc.add_node("zenith.taa", [0.0, 0.0]);
	for link in &mut desc.links {
		if link.from == from {
			link.from = SlotRef::new(taa, "color");
		}
	}
	desc.connect(from, SlotRef::new(taa, "hdr"));
	for (output, input) in [("resolved_velocity", "velocity"), ("resolved_depth", "depth")] {
		desc.connect(SlotRef::new(resolve, output), SlotRef::new(taa, input));
	}
	let velocity = SlotRef::new(resolve, "velocity");
	if !desc.links.iter().any(|link| link.to == velocity) {
		let prepass = node(desc, "zenith.depth_prepass").expect("the pre-pass");
		desc.connect(SlotRef::new(prepass, "velocity"), velocity);
	}
}

#[test]
fn after_a_cut_the_camera_was_always_there() {
	let _turn = Turn::wait();
	// Frame 24 is the first of the second shot; all before it are filmed too,
	// or there would be no cut; the second camera is warmed up for less than
	// that, so it was not there from the start.
	let cut = [("Front", 0.0, 1.0), ("Side", 1.0, 1.1)];
	let taken = |shots: &[(&str, f64, f64)], samples, warm_up| {
		let film = Film {
			warm_up,
			..film(samples, shots)
		};
		Some(frames(world(0.5, effects_that_remember)?, &film, 0..25).remove(24))
	};
	for samples in [1, 4] {
		let Some(after) = taken(&cut, samples, 16) else {
			return;
		};
		let always = taken(&[("Side", 0.0, 1.1)], samples, 16).expect("a frame");
		let other = taken(&[("Front", 0.0, 1.1)], samples, 16).expect("a frame");
		let cold = taken(&cut, samples, 1).expect("a frame");
		let [apart, another, cold] = [&after, &other, &cold].map(|frame| difference(frame, &always));
		eprintln!("{samples} samples: {apart} after the cut, without the warm-up {cold}, another camera {another}");
		assert!(another > 5.0, "it is another camera");
		assert!(apart < 0.3, "{apart}");
		if samples == 1 {
			assert!(cold > 2.0 * apart, "the warm-up does something: {cold}");
		}
	}
}

#[test]
fn a_shot_can_go_back_in_time() {
	let _turn = Turn::wait();
	let Some(world) = world(0.0, |_| {}) else {
		return;
	};
	// Two cameras see the same moment, one after the other.
	let film = film(1, &[("Front", 0.0, 0.25), ("Side", 0.0, 0.25), ("Front", 0.0, 0.25)]);
	let all = frames(world, &film, 0..18);
	assert!(difference(&all[3], &all[9]) > 5.0, "two cameras");
	assert!(
		difference(&all[3], &all[15]) < 0.3,
		"the same again: {}",
		difference(&all[3], &all[15])
	);
}

#[test]
fn what_is_missing_is_an_error() {
	let _turn = Turn::wait();
	let Some(there) = world(0.0, |_| {}) else {
		return;
	};
	let error = |world, film: &Film| {
		let recorder = Recorder::new(world, zenith_renderer::schedule(), film);
		recorder.err().expect("an error").to_string()
	};
	let nobody = film(1, &[("Nobody", 0.0, 1.0)]);
	assert!(error(there, &nobody).contains("Nobody"));

	let odd = Film {
		tiles: 3,
		..film(1, &[("Front", 0.0, 1.0)])
	};
	let there = world(0.0, |_| {}).expect("a world");
	assert!(error(there, &odd).contains("divided"));

	// A model that is in no project.
	let mut there = world(0.0, |_| {}).expect("a world");
	there.world_mut().spawn((
		Model {
			mesh: zenith_renderer::assets::AssetId::from_bytes([7; 16]),
			material: builtin::MATERIAL,
		},
		Transform::default(),
	));
	let film = film(1, &[("Front", 0.0, 1.0)]);
	let mut recorder = Recorder::new(there, zenith_renderer::schedule(), &film).expect("a film");
	let error = recorder.record(0..1, |_| Ok(())).expect_err("a model is missing");
	assert!(error.to_string().contains("cannot be loaded"), "{error}");
}
