//! The light of the sky on the scene (`zenith.environment_light`).

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::{SIZE, Scene, edit_graph, id_of, set_param, write_sheet};
use glam::DVec3;
use zenith_renderer::{assets::AssetRegistry, extract::ExtraViews, graph::NodeId};

/// The nodes of the built-in graph.
const TONEMAP: NodeId = NodeId(4);
const SKY_LIGHT: NodeId = NodeId(21);

/// A slab that fills the picture, seen from above or from below. All of its
/// texture is in the picture, so the bumps of the normal map cancel out.
fn slab(from_above: bool) -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_box(DVec3::ZERO, DVec3::new(6.0, 0.2, 6.0));
	let side = if from_above { 1.0 } else { -1.0 };
	scene.look(DVec3::new(0.0, 4.0 * side, 0.0), 0.0, -1.5 * side as f32);
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.render_frames(5);
	Some(scene)
}

fn linear(value: u8) -> f32 {
	let value = f32::from(value) / 255.0;
	if value <= 0.04045 {
		value / 12.92
	} else {
		((value + 0.055) / 1.055).powf(2.4)
	}
}

/// The mean color of the picture in linear light.
#[allow(clippy::cast_precision_loss)] // the number of pixels
fn mean(scene: &Scene) -> [f32; 3] {
	let image = scene.image();
	[0, 1, 2].map(|channel| {
		let sum: f32 = image.iter().map(|p| linear(p[channel])).sum();
		sum / image.len() as f32
	})
}

#[test]
fn the_top_of_a_thing_gets_the_sky_and_the_bottom_the_ground() {
	let (Some(top), Some(bottom)) = (slab(true), slab(false)) else {
		return;
	};
	let (top, bottom) = (mean(&top), mean(&bottom));
	// The default sky is blue above and grey below.
	let blue = |[r, _, b]: [f32; 3]| b / r;
	assert!(blue(top) > blue(bottom) * 1.3, "top {top:?}, bottom {bottom:?}");
	assert!(bottom[0] > 0.005, "the ground gives light too: {bottom:?}");
}

#[test]
fn a_matte_surface_gives_back_the_light_it_gets() {
	// The harmonics of the default sky against the sum of the sky itself, over
	// the half the slab sees: the ratio of two channels cancels the exposure,
	// and the flat ambient light of a known strength gives the color of the
	// slab.
	let Some(mut scene) = slab(true) else {
		return;
	};
	edit_graph(&mut scene, |desc| {
		set_param(desc, SKY_LIGHT, "specular", 0.0);
	});
	scene.render_frames(3);
	let sky = mean(&scene);
	edit_graph(&mut scene, |desc| {
		set_param(desc, SKY_LIGHT, "diffuse", 0.0);
		set_param(desc, SKY_LIGHT, "flat_ambient", true);
	});
	scene.render_frames(3);
	let flat = mean(&scene);
	// The same numbers as `default_sky`, weighted by the cosine.
	let light = [(0.03_f32, 0.45_f32), (0.20, 0.70), (1.10, 1.15)].map(|(zenith, horizon)| {
		let steps = 1000;
		(0..steps)
			.map(|i| {
				let up = (i as f32 + 0.5) / steps as f32;
				// The colors go evenly with the angle, not with the height.
				let angle = 1.0 - up.acos() / std::f32::consts::FRAC_PI_2;
				(zenith - horizon).mul_add(angle.sqrt(), horizon) * 2.0 * up / steps as f32
			})
			.sum::<f32>()
	});
	let grey = light[0].mul_add(0.2126, light[1].mul_add(0.7152, light[2] * 0.0722));
	for channel in 0..3 {
		// Half as colorful as the sky that is seen. The flat light is 0.25; a
		// few percent of the sky are mirrored.
		let expected = f32::midpoint(light[channel], grey) / 0.25;
		let found = sky[channel] / flat[channel];
		assert!(
			(0.85..1.05).contains(&(found / expected)),
			"channel {channel}: {found} times the flat light, not {expected}"
		);
	}
}

#[test]
fn the_parameters_of_the_sky_light_change_the_picture() {
	let Some(mut scene) = slab(true) else {
		return;
	};
	let mut with = |name: &str, value: serde_json::Value| {
		edit_graph(&mut scene, |desc| {
			for (name, default) in [
				("diffuse", 1.0.into()),
				("specular", 1.0.into()),
				("flat_ambient", serde_json::Value::Bool(false)),
			] {
				set_param(desc, SKY_LIGHT, name, default);
			}
			set_param(desc, SKY_LIGHT, name, value);
		});
		scene.render_frames(3);
		mean(&scene)[0]
	};
	let plain = with("diffuse", 1.0.into());
	assert!(with("diffuse", 2.0.into()) > plain * 1.3);
	assert!(with("specular", 0.0.into()) < plain);
	assert!(with("flat_ambient", true.into()) > plain * 1.1);
}

#[test]
fn the_light_is_made_once_and_stays_and_follows_the_picture_of_the_sky() {
	let Some(mut scene) = slab(true) else {
		return;
	};
	let first = scene.image();
	scene.render_frames(5);
	assert!(first == scene.image(), "nothing changes from frame to frame");
	let sky = id_of(
		scene.world.world().resource::<AssetRegistry>(),
		"Assets://Sky/pure-sky.zenithtexture",
	);
	scene.world.world_mut().resource_mut::<ExtraViews>().0[0].environment = Some((sky, 1.0));
	scene.render_frames(30);
	assert!(first != scene.image(), "another sky, another light");
}

#[test]
#[ignore = "writes pictures of the light of the sky to target/tmp"]
fn write_sky_light_pictures() {
	let mut pictures = Vec::new();
	for picture in [false, true] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		scene.resize((SIZE * 8, SIZE * 6));
		scene.spawn_box(DVec3::new(0.0, -0.5, 0.0), DVec3::new(60.0, 1.0, 60.0));
		scene.spawn_cube(DVec3::new(-1.0, 0.5, 0.0));
		scene.spawn_box(DVec3::new(1.0, 1.0, -1.0), DVec3::new(1.0, 2.0, 1.0));
		scene.spawn_glass(DVec3::new(0.3, 0.4, 1.0), DVec3::splat(0.6));
		scene.look(DVec3::new(0.5, 1.8, 4.5), 0.1, -0.25);
		if picture {
			let sky = id_of(
				scene.world.world().resource::<AssetRegistry>(),
				"Assets://Sky/pure-sky.zenithtexture",
			);
			scene.world.world_mut().resource_mut::<ExtraViews>().0[0].environment = Some((sky, 1.0));
		}
		scene.render_frames(30);
		pictures.push(scene.image());
	}
	write_sheet("sky_light", (SIZE * 8, SIZE * 6), &pictures);
}
