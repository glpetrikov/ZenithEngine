//! The shadows of the lights, on the pictures they make.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, EulerRot, Quat};
use zenith_components::Transform;
use zenith_renderer::{components::DirectionalLight, graph::NodeId};

/// The node of the shadow map of the sun in the built-in graph.
const SHADOW: NodeId = NodeId(8);

fn brightness(pixel: [u8; 4]) -> i32 {
	i32::from(pixel[0]) + i32::from(pixel[1]) + i32::from(pixel[2])
}

/// A sun that shines down and to the right (`yaw` and `pitch` in radians).
fn spawn_sun(scene: &mut Scene, yaw: f32, pitch: f32) {
	scene.world.world_mut().spawn((
		DirectionalLight {
			shadows: true,
			..DirectionalLight::default()
		},
		Transform {
			orientation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0),
			..Transform::default()
		},
	));
}

fn set_shadows(scene: &mut Scene, on: bool) {
	let mut lights = scene.world.world_mut().query::<&mut DirectionalLight>();
	for mut light in lights.iter_mut(scene.world.world_mut()) {
		light.shadows = on;
	}
}

/// A wall behind a box, `gap` in front of it; the sun shines from the left, so
/// the edge of the shadow is to the right of the box.
fn wall_scene(gap: f64) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_box(DVec3::new(0.0, 0.0, -1.1), DVec3::new(20.0, 20.0, 0.2));
	// Off to the left by as much as the shadow goes to the right.
	scene.spawn_box(DVec3::new(-gap, 0.0, -1.0 + gap), DVec3::new(0.8, 6.0, 0.02));
	spawn_sun(&mut scene, -std::f32::consts::FRAC_PI_4, 0.0);
	Some(scene)
}

/// How dark each pixel of the middle row is made by the shadow, 0 to 1 (1: the
/// darkest there is).
#[allow(clippy::cast_precision_loss)] // sums of three bytes
fn shade(scene: &mut Scene) -> Vec<f32> {
	let row = |scene: &mut Scene, on| {
		set_shadows(scene, on);
		scene.render_frames(3);
		let at = (SIZE / 2 * SIZE) as usize;
		scene.image()[at..at + SIZE as usize]
			.iter()
			.map(|p| brightness(*p))
			.collect::<Vec<_>>()
	};
	let lit = row(scene, false);
	let shaded = row(scene, true);
	let loss: Vec<f32> = lit
		.iter()
		.zip(&shaded)
		.map(|(lit, shaded)| (lit - shaded) as f32 / (*lit).max(1) as f32)
		.collect();
	let most = loss.iter().copied().fold(0.01, f32::max);
	loss.into_iter().map(|loss| loss / most).collect()
}

/// The pixels that are neither in the light nor in the full shadow.
fn soft_pixels(shade: &[f32]) -> usize {
	shade.iter().filter(|x| (0.1..0.9).contains(*x)).count()
}

#[test]
fn every_filter_and_number_of_cascades_puts_the_shadow_in_the_same_place() {
	let Some(mut scene) = wall_scene(1.0) else {
		return;
	};
	scene.render_frames(4);
	let whole = shade(&mut scene);
	let dark = whole.iter().filter(|x| **x > 0.5).count();
	assert!((8..32).contains(&dark), "a shadow of a part of the row: {whole:?}");
	for filter in ["hard", "soft", "contact_hardening"] {
		for cascades in 1..=4 {
			edit_graph(&mut scene, |desc| {
				set_param(desc, SHADOW, "filter", filter);
				set_param(desc, SHADOW, "cascades", cascades);
				set_param(desc, SHADOW, "distance", 30.0);
			});
			let other = shade(&mut scene);
			let differ = whole
				.iter()
				.zip(&other)
				.filter(|(a, b)| (**a > 0.5) != (**b > 0.5))
				.count();
			assert!(differ <= 2, "{filter}, {cascades} cascades: {differ} pixels differ");
		}
	}
}

#[test]
fn a_wide_filter_makes_a_soft_edge() {
	let Some(mut scene) = wall_scene(1.0) else {
		return;
	};
	scene.render_frames(4);
	let mut soft = |filter: &str, softness: f64| {
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "filter", filter);
			set_param(desc, SHADOW, "softness", softness);
			set_param(desc, SHADOW, "samples", 32);
		});
		soft_pixels(&shade(&mut scene))
	};
	let hard = soft("hard", 0.0);
	let wide = soft("soft", 0.3);
	assert!(hard <= 2, "a hard edge is a pixel wide: {hard}");
	assert!(wide >= hard + 4, "hard {hard}, soft {wide}");
}

#[test]
fn a_shadow_gets_softer_with_the_distance_to_its_caster() {
	let mut soft = [0; 2];
	for (soft, gap) in soft.iter_mut().zip([0.1, 1.5]) {
		let Some(mut scene) = wall_scene(gap) else {
			return;
		};
		scene.render_frames(4);
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "filter", "contact_hardening");
			set_param(desc, SHADOW, "softness", 0.5);
			set_param(desc, SHADOW, "sun_angle", 8.0);
			set_param(desc, SHADOW, "samples", 32);
		});
		*soft = soft_pixels(&shade(&mut scene));
	}
	assert!(soft[1] >= soft[0] + 3, "near and far caster: {soft:?}");
}

#[test]
fn a_surface_does_not_shade_itself() {
	for (yaw, pitch) in [(0.0, -0.2), (0.7, -0.6), (2.0, -1.3)] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		// A bare floor, seen up to the end of the shadows.
		scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(300.0, 1.0, 300.0));
		scene.look(DVec3::new(0.0, 2.0, 0.0), 0.0, -0.15);
		spawn_sun(&mut scene, yaw, pitch);
		scene.render_frames(4);
		for (filter, softness) in [("hard", 0.0), ("soft", 0.03), ("soft", 0.5), ("contact_hardening", 0.5)] {
			edit_graph(&mut scene, |desc| {
				set_param(desc, SHADOW, "filter", filter);
				set_param(desc, SHADOW, "softness", softness);
			});
			set_shadows(&mut scene, false);
			scene.render_frames(3);
			let lit = scene.image();
			set_shadows(&mut scene, true);
			scene.render_frames(3);
			let shaded = scene.image();
			let worst = lit
				.iter()
				.zip(&shaded)
				.map(|(a, b)| brightness(*a) - brightness(*b))
				.max()
				.expect("pixels");
			assert!(
				worst <= 6,
				"sun {yaw} {pitch}, {filter} {softness}: darker by {worst} of 765"
			);
		}
	}
}

#[test]
fn there_are_shadows_far_away_up_to_the_distance() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	// A large box on a floor 60 m away, and the sun from the left.
	scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(300.0, 1.0, 300.0));
	scene.spawn_box(DVec3::new(0.0, 5.0, -60.0), DVec3::new(10.0, 10.0, 10.0));
	scene.look(DVec3::new(0.0, 20.0, 0.0), 0.0, -0.3);
	spawn_sun(&mut scene, -1.4, -0.6);
	scene.render_frames(4);
	let darkened = |scene: &mut Scene, distance: f64| {
		edit_graph(scene, |desc| set_param(desc, SHADOW, "distance", distance));
		set_shadows(scene, false);
		scene.render_frames(3);
		let lit = scene.image();
		set_shadows(scene, true);
		scene.render_frames(3);
		lit.iter()
			.zip(&scene.image())
			.filter(|(a, b)| brightness(**a) - brightness(**b) > 20)
			.count()
	};
	assert!(darkened(&mut scene, 100.0) > 40);
	assert_eq!(darkened(&mut scene, 30.0), 0, "it is farther than the shadows go");
}

/// A floor with some boxes and a thin pole, seen from the side.
fn yard() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((512, 384));
	scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(200.0, 1.0, 200.0));
	for i in 0..6 {
		let i = f64::from(i);
		scene.spawn_box(
			DVec3::new(i.mul_add(1.5, -3.0), 1.0, i.mul_add(-5.0, -3.0)),
			DVec3::new(1.0, 2.0, 1.0),
		);
	}
	scene.spawn_box(DVec3::new(-2.0, 2.0, -1.0), DVec3::new(0.05, 4.0, 0.05));
	scene.look(DVec3::new(0.0, 2.0, 5.0), 0.0, -0.2);
	Some(scene)
}

#[test]
#[ignore = "writes pictures of the shadows of the sun to target/tmp"]
fn write_sun_shadow_pictures() {
	let Some(mut scene) = yard() else {
		return;
	};
	spawn_sun(&mut scene, -1.0, -0.6);
	scene.render_frames(4);
	let mut pictures = Vec::new();
	for (filter, softness) in [("hard", 0.0), ("soft", 0.03), ("contact_hardening", 0.4)] {
		edit_graph(&mut scene, |desc| {
			set_param(desc, SHADOW, "size", 4096);
			set_param(desc, SHADOW, "filter", filter);
			set_param(desc, SHADOW, "softness", softness);
			set_param(desc, SHADOW, "sun_angle", 3.0);
		});
		scene.render_frames(4);
		pictures.push(scene.image());
	}
	write_sheet("sun_shadows", (512, 384), &pictures);
}
