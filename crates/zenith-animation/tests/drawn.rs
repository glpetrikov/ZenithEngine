//! From the clips of a model on disk to the picture: the animation and the
//! renderer in one world, as a game has them.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../zenith-renderer/tests/common/mod.rs"]
mod common;
#[path = "common/person.rs"]
mod person;
#[path = "../../zenith-renderer/tests/common/rigged.rs"]
mod rigged;

use std::time::Instant;

use bevy_ecs::entity::Entity;
use common::{Scene, id_of};
use glam::{DVec3, Quat};
use zenith_animation::{
	AnimationDebug, AnimationLod, Animator, Footing, Goal, GoalKind, Ground, GroundHit, Ik, Layer, RigCache, Show,
	Target,
};
use zenith_components::{Time, Transform};
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, ops},
	components::{DirectionalLight, Model},
	timing::GpuTimings,
};

/// The arm playing `clip` on a floor in the sun.
fn playing(clip: &str) -> Option<(Scene, Entity)> {
	let mut mesh = None;
	let mut scene = Scene::with_own_assets(|project, registry, sources| {
		let file = sources.join("Arm.glb");
		std::fs::write(&file, rigged::arm()).expect("write the model");
		let folder = ZPath::new("Assets://").expect("a path");
		ops::import_model(project, registry, &file, &folder).expect("import it");
		mesh = Some(id_of(registry, "Assets://Arm.zenithmodel"));
	})?;
	zenith_animation::install(&mut scene.world);
	zenith_animation::add_systems(&mut scene.render);
	scene.look(DVec3::new(0.0, 1.6, 5.0), 0.0, -0.1);
	scene.spawn_box(DVec3::new(0.0, -0.1, 0.0), DVec3::new(12.0, 0.2, 12.0));
	let model = Model {
		mesh: mesh?,
		material: scene.material,
	};
	let world = scene.world.world_mut();
	world.spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9),
			..Transform::default()
		},
	));
	let entity = world.spawn((model, Animator::new(clip), Transform::default())).id();
	// The assets load, and the clock stands still.
	scene.render_frames(30);
	Some((scene, entity))
}

/// Lets `frames` of 1/50 s go by.
fn go_on(scene: &mut Scene, frames: usize) {
	for _ in 0..frames {
		scene.world.world_mut().resource_mut::<Time>().advance(0.02);
		scene.render_frames(1);
	}
}

/// How many pixels differ by more than a little.
fn changed(a: &[[u8; 4]], b: &[[u8; 4]]) -> usize {
	a.iter()
		.zip(b)
		.filter(|(a, b)| (0..3).any(|at| a[at].abs_diff(b[at]) > 12))
		.count()
}

#[test]
fn a_clip_moves_the_picture_and_comes_back() {
	let Some((mut scene, _)) = playing("Bend") else {
		return;
	};
	let start = scene.image();
	scene.render_frames(4);
	assert_eq!(changed(&start, &scene.image()), 0, "the clock stands still");
	go_on(&mut scene, 50);
	let moved = changed(&start, &scene.image());
	assert!(moved > 150, "{moved}");
	// The clip is 2 s long, and it goes over and over.
	go_on(&mut scene, 50);
	let left = changed(&start, &scene.image());
	assert!(left < 10, "{left}");
}

#[test]
fn root_motion_takes_the_entity_along() {
	let Some((mut scene, entity)) = playing("Walk") else {
		return;
	};
	with_root_motion(&mut scene, entity);
	let start = scene.image();
	go_on(&mut scene, 25);
	let place = scene.world.world().get::<Transform>(entity).expect("a place").position;
	assert!((place - DVec3::X).length() < 0.05, "{place}");
	let moved = changed(&start, &scene.image());
	assert!(moved > 150, "{moved}");
}

fn with_root_motion(scene: &mut Scene, entity: Entity) {
	scene
		.world
		.world_mut()
		.get_mut::<Animator>(entity)
		.expect("the animator")
		.root_motion = true;
}

/// Writes `target/tmp/walk.png`: the arm as it walks past.
#[test]
#[ignore = "a picture to look at"]
fn write_walk_pictures() {
	let Some((mut scene, entity)) = playing("Walk") else {
		return;
	};
	with_root_motion(&mut scene, entity);
	scene.resize((320, 320));
	let mut pictures = Vec::new();
	for _ in 0..5 {
		go_on(&mut scene, 12);
		pictures.push(scene.image());
	}
	common::write_sheet("walk", (320, 320), &pictures);
}

/// The left hand of the body at `place` holds something in front of it.
fn reach(place: DVec3) -> Ik {
	Ik {
		goals: vec![Goal {
			joint: "LeftHand".into(),
			kind: GoalKind::Reach {
				pole: [0.0, 0.0, -1.0],
				soften: 1.0,
			},
			target: Target::Place(place + DVec3::new(0.45, 1.3, 0.35)),
			weight: 1.0,
			weight_track: None,
			fade: 0.0,
		}],
	}
}

const PERSON: AssetId = AssetId::from_bytes([7; 16]);

/// The skeleton of the tests with all that can be shown of it: it has no skin.
fn person(animator: Animator, show: Show) -> Option<(Scene, Entity)> {
	let mut scene = Scene::new()?;
	zenith_animation::install(&mut scene.world);
	zenith_animation::add_systems(&mut scene.render);
	let model = Model {
		mesh: PERSON,
		material: PERSON,
	};
	let world = scene.world.world_mut();
	world.resource_mut::<Time>().advance(0.0);
	world
		.resource_mut::<RigCache>()
		.insert(PERSON, person::rig())
		.expect("a skeleton");
	world.insert_resource(AnimationDebug(show));
	let entity = world
		.spawn((
			model,
			animator,
			Transform::default(),
			Footing::default(),
			reach(DVec3::ZERO),
		))
		.id();
	world.insert_resource(Ground::new(|ray| {
		Some(GroundHit {
			position: DVec3::new(ray.from.x, 0.0, ray.from.z),
			normal: glam::Vec3::Y,
		})
	}));
	scene.look(DVec3::new(1.6, 1.4, 2.4), 0.55, -0.1);
	scene.render_frames(10);
	Some((scene, entity))
}

#[test]
fn a_skeleton_is_drawn_without_a_skin() {
	let Some((mut scene, _)) = person(Animator::new("Walk"), Show::default()) else {
		return;
	};
	go_on(&mut scene, 1);
	let nothing = scene.image();
	scene.world.world_mut().insert_resource(AnimationDebug(Show {
		skeleton: true,
		..Show::default()
	}));
	go_on(&mut scene, 2);
	let bones = changed(&nothing, &scene.image());
	assert!(bones > 100, "{bones}");
}

/// Writes `target/tmp/person.png`: the skeleton of the tests as it walks, and
/// what the lines tell of it.
#[test]
#[ignore = "a picture to look at"]
fn write_person_pictures() {
	let mut animator = Animator::new("Walk");
	animator.layers.push(Layer {
		mask: vec!["RightArm".into()],
		weight: 0.8,
		..Layer::new("Wave")
	});
	let size = (640, 640);
	let mut pictures = Vec::new();
	for show in [
		Show {
			skeleton: true,
			goals: true,
			states: true,
			..Show::default()
		},
		Show {
			axes: true,
			names: true,
			..Show::default()
		},
	] {
		let Some((mut scene, entity)) = person(animator.clone(), show) else {
			return;
		};
		scene.resize(size);
		scene.spawn_box(DVec3::new(0.0, -0.1, 0.0), DVec3::new(12.0, 0.2, 12.0));
		go_on(&mut scene, 20);
		let world = scene.world.world_mut();
		let mut animator = world.get_mut::<Animator>(entity).expect("the animator");
		animator.layers[0].fade = 0.4;
		animator.play("Run");
		go_on(&mut scene, 8);
		pictures.push(scene.image());
	}
	// The skin of sticks goes where the bones are.
	let Some((mut scene, _)) = crowd(1, 3000, &animator) else {
		return;
	};
	scene.resize(size);
	scene.world.world_mut().insert_resource(AnimationDebug(Show {
		skeleton: true,
		..Show::default()
	}));
	scene.look(DVec3::new(1.6, 1.4, 2.4), 0.55, -0.1);
	go_on(&mut scene, 20);
	pictures.push(scene.image());
	common::write_sheet("person", size, &pictures);
}

/// `count` figures of sticks with about `vertices` each, in rows of ten that go
/// away from the camera, on a floor in the sun. The systems of the animation
/// are in the schedule of the renderer.
fn crowd(count: usize, vertices: usize, animator: &Animator) -> Option<(Scene, Vec<Entity>)> {
	let rig = person::rig();
	let joints: Vec<_> = rig
		.joints
		.iter()
		.map(|joint| (joint.name.clone(), joint.parent, joint.rest.translation.to_array()))
		.collect();
	let mut mesh = None;
	let mut scene = Scene::with_own_assets(|project, registry, sources| {
		let file = sources.join("Figure.glb");
		std::fs::write(&file, rigged::figure(&joints, vertices)).expect("write the model");
		let folder = ZPath::new("Assets://").expect("a path");
		ops::import_model(project, registry, &file, &folder).expect("import it");
		mesh = Some(id_of(registry, "Assets://Figure.zenithmodel"));
	})?;
	zenith_animation::install(&mut scene.world);
	zenith_animation::add_systems(&mut scene.render);
	scene.spawn_box(DVec3::new(0.0, -0.1, -30.0), DVec3::new(80.0, 0.2, 90.0));
	let model = Model {
		mesh: mesh?,
		material: scene.material,
	};
	let world = scene.world.world_mut();
	world
		.resource_mut::<RigCache>()
		.insert(model.mesh, rig)
		.expect("a skeleton");
	world.insert_resource(Ground::new(|ray| {
		Some(GroundHit {
			position: DVec3::new(ray.from.x, 0.0, ray.from.z),
			normal: glam::Vec3::Y,
		})
	}));
	world.spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.9),
			..Transform::default()
		},
	));
	let bodies = (0..count)
		.map(|at| {
			#[allow(clippy::cast_precision_loss)] // a hundred
			let (column, row) = ((at % 10) as f64, (at / 10) as f64);
			let place = Transform {
				position: DVec3::new(if count == 1 { 0.0 } else { (column - 4.5) * 1.2 }, 0.0, -row * 5.0),
				..Transform::default()
			};
			world.spawn((model.clone(), animator.clone(), place)).id()
		})
		.collect();
	scene.look(DVec3::new(0.0, 1.7, 4.0), 0.0, -0.05);
	// The assets load, and the clock stands still.
	scene.render_frames(30);
	Some((scene, bodies))
}

#[test]
fn a_skin_of_sticks_covers_its_bones() {
	let Some((mut scene, bodies)) = crowd(1, 1000, &Animator::new("Walk")) else {
		return;
	};
	go_on(&mut scene, 10);
	let with = scene.image();
	scene.world.world_mut().despawn(bodies[0]);
	go_on(&mut scene, 1);
	let body = changed(&with, &scene.image());
	assert!(body > 60, "{body}");
}

/// Tells what 1 and 100 animated bodies cost:
///
/// ```text
/// cargo test -p zenith-animation --test drawn -- --ignored --nocapture measure
/// ```
///
/// With `WGPU_POWER_PREF=high` on the fast GPU of a laptop.
#[test]
#[ignore = "a measurement"]
fn measure_one_and_a_hundred_bodies() {
	const FRAMES: u32 = 150;
	let plain = Animator::new("Walk");
	let mut full = plain.clone();
	full.layers.push(Layer {
		mask: vec!["RightArm".into()],
		weight: 0.8,
		..Layer::new("Wave")
	});
	for (title, count, animator, whole, lod) in [
		("no body", 0, &plain, false, false),
		("1, a clip", 1, &plain, false, false),
		("1, layers, feet, a goal", 1, &full, true, false),
		("100, a clip", 100, &plain, false, false),
		("100, layers, feet, a goal", 100, &full, true, false),
		("100, layers, feet, a goal, less far away", 100, &full, true, true),
		("1000 small ones, layers, feet, a goal", 1000, &full, true, false),
		(
			"1000 small ones, layers, feet, a goal, less far away",
			1000,
			&full,
			true,
			true,
		),
	] {
		let Some((mut scene, bodies)) = crowd(count, if count > 100 { 1000 } else { 20_000 }, animator) else {
			return;
		};
		scene.resize((1280, 720));
		let world = scene.world.world_mut();
		if !lod {
			world.insert_resource(AnimationLod::off());
		}
		for body in bodies.iter().filter(|_| whole) {
			let place = world.get::<Transform>(*body).expect("a place").position;
			world.entity_mut(*body).insert((Footing::default(), reach(place)));
		}
		let timings = GpuTimings::default();
		world.insert_resource(timings.clone());
		// The systems of the animation alone, by a schedule of their own.
		let mut animation = bevy_ecs::schedule::Schedule::default();
		zenith_animation::add_systems(&mut animation);
		scene.render = zenith_renderer::schedule();
		let mut frame = |scene: &mut Scene| {
			let world = scene.world.world_mut();
			world.resource_mut::<Time>().advance(1.0 / 60.0);
			let start = Instant::now();
			animation.run(world);
			let animated = start.elapsed();
			scene.render_frames(1);
			(animated, start.elapsed())
		};
		for _ in 0..60 {
			frame(&mut scene);
		}
		scene.wait_for_gpu();
		timings.reset();
		let (mut cpu, mut all) = (Vec::new(), Vec::new());
		for _ in 0..FRAMES {
			let (animated, whole) = frame(&mut scene);
			cpu.push(animated.as_secs_f64() * 1e3);
			all.push(whole.as_secs_f64() * 1e3);
		}
		scene.wait_for_gpu();
		let middle = |times: &mut Vec<f64>| {
			times.sort_by(f64::total_cmp);
			times[times.len() / 2]
		};
		let mut nodes = timings.averages();
		nodes.sort_by(|a, b| b.1.total_cmp(&a.1));
		let gpu: f64 = nodes.iter().map(|(_, ms)| ms).sum();
		let skinning = nodes.iter().find(|(node, _)| node == "zenith.skinning");
		eprintln!(
			"{title}: animation {:.3} ms, a frame {:.2} ms; the GPU {gpu:.2} ms, of it skinning {:.3}",
			middle(&mut cpu),
			middle(&mut all),
			skinning.map_or(0.0, |(_, ms)| *ms),
		);
		for (node, ms) in nodes.iter().take(5) {
			eprintln!("    {ms:6.2} ms  {node}");
		}
	}
}
