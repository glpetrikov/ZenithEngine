//! The post-processing of the graph, on the pictures it makes.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::{Scene, edit_graph, set_param};
use glam::{DVec3, Quat};
use zenith_components::Transform;
use zenith_renderer::{
	components::{DirectionalLight, LampUnit},
	graph::{GraphDesc, NodeId, SlotRef},
	units::NITS,
};

/// The id of the node that tone maps in the built-in graph.
const TONEMAP: NodeId = NodeId(4);
const OPAQUE: NodeId = NodeId(3);
/// The sky.
const SKY: NodeId = NodeId(9);
/// The node that resolves the multisampled picture.
const RESOLVE: NodeId = NodeId(17);

/// The mean of the red, green and blue of a picture, 0 to 255.
#[allow(clippy::cast_precision_loss)]
fn mean(image: &[[u8; 4]]) -> f32 {
	let sum: u64 = image.iter().flat_map(|p| p[..3].iter()).map(|&v| u64::from(v)).sum();
	sum as f32 / (image.len() * 3) as f32
}

fn lit_scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(DVec3::ZERO);
	scene.spawn_box(DVec3::new(0.0, -1.5, 0.0), DVec3::new(8.0, 0.2, 8.0));
	scene.look_from_above(None);
	Some(scene)
}

#[test]
fn every_tone_mapper_makes_its_own_picture() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	let mut images = Vec::new();
	for operator in ["aces", "reinhard", "none", "agx", "neutral"] {
		edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", operator));
		scene.render_frames(4);
		let image = scene.image();
		assert!(mean(&image) > 1.0, "{operator}: the picture is black");
		images.push((operator, image));
	}
	for (i, (a, image_a)) in images.iter().enumerate() {
		for (b, image_b) in &images[i + 1..] {
			assert_ne!(image_a, image_b, "{a} and {b} make the same picture");
		}
	}
}

#[test]
fn the_vignette_darkens_the_corners_only() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	scene.render_frames(4);
	let before = scene.image();
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "vignette", 1.0));
	scene.render_frames(4);
	let after = scene.image();
	let size = common::SIZE as usize;
	let corner = |image: &[[u8; 4]]| u32::from(image[0][0]) + u32::from(image[0][1]) + u32::from(image[0][2]);
	let middle = |image: &[[u8; 4]]| {
		let p = image[size / 2 * size + size / 2];
		u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
	};
	assert!(corner(&after) < corner(&before), "the corner is darker");
	assert_eq!(middle(&after), middle(&before), "the middle stays");
}

/// Puts the automatic exposure between the resolve node and the tonemap.
fn with_auto_exposure(desc: &mut GraphDesc, compensation: f32) {
	let id = desc.add_node("zenith.auto_exposure", [1300.0, 300.0]);
	set_param(desc, id, "compensation", compensation);
	set_param(desc, id, "speed_up", 1000.0);
	set_param(desc, id, "speed_down", 1000.0);
	desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(id, "hdr"));
	desc.connect(SlotRef::new(id, "exposure"), SlotRef::new(TONEMAP, "exposure"));
}

#[test]
fn the_exposure_follows_the_brightness_of_the_picture() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	// A world without a light is not measured. This one is as dark as none.
	scene.world.world_mut().spawn((
		DirectionalLight {
			illuminance: 0.0,
			..DirectionalLight::default()
		},
		Transform::default(),
	));
	// A dark picture: the sky gives a hundredth of its light.
	let dark = |desc: &mut GraphDesc| {
		set_param(desc, TONEMAP, "operator", "none");
		set_param(desc, SKY, "intensity", 0.01);
	};
	edit_graph(&mut scene, dark);
	scene.render_frames(4);
	let plain = mean(&scene.image());

	edit_graph(&mut scene, |desc| {
		dark(desc);
		with_auto_exposure(desc, 0.0);
	});
	scene.render_frames(30);
	let adapted = mean(&scene.image());
	assert!(
		adapted > plain + 5.0,
		"a dark picture gets brighter: {plain} against {adapted}"
	);

	// Two stops brighter than the automatic exposure.
	edit_graph(&mut scene, |desc| {
		dark(desc);
		with_auto_exposure(desc, 2.0);
	});
	scene.render_frames(30);
	let brighter = mean(&scene.image());
	assert!(brighter > adapted, "compensation brightens: {adapted} then {brighter}");
}

/// Puts `pass` between the resolve node and the tonemap, and gives its
/// parameters.
fn insert_post(
	desc: &mut GraphDesc,
	pass: &str,
	input: &str,
	output: &str,
	params: &[(&str, serde_json::Value)],
) -> NodeId {
	let id = desc.add_node(pass, [1300.0, 300.0]);
	for (name, value) in params {
		set_param(desc, id, name, value.clone());
	}
	desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(id, input));
	desc.connect(SlotRef::new(id, output), SlotRef::new(TONEMAP, "hdr"));
	id
}

#[test]
fn bloom_makes_the_light_glow_out_of_the_bright_things() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	// A dim sky and a sun-bright box: it glows when the bloom is there.
	let dim = |desc: &mut GraphDesc| {
		set_param(desc, TONEMAP, "operator", "none");
		set_param(desc, SKY, "intensity", 0.05);
	};
	edit_graph(&mut scene, dim);
	scene.render_frames(4);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| {
		dim(desc);
		insert_post(
			desc,
			"zenith.bloom",
			"hdr",
			"hdr",
			&[
				("threshold", 0.0.into()),
				("intensity", 1.0.into()),
				("levels", 4.into()),
			],
		);
	});
	scene.render_frames(4);
	let glowing = scene.image();
	assert!(
		mean(&glowing) > mean(&plain) + 1.0,
		"the glow adds light: {} against {}",
		mean(&plain),
		mean(&glowing)
	);
	// With a threshold above everything there is nothing to glow.
	edit_graph(&mut scene, |desc| {
		dim(desc);
		insert_post(
			desc,
			"zenith.bloom",
			"hdr",
			"hdr",
			&[("threshold", 60.0.into()), ("intensity", 1.0.into())],
		);
	});
	scene.render_frames(4);
	let nothing = scene.image();
	assert!(
		(mean(&nothing) - mean(&plain)).abs() < 0.5,
		"nothing is above the threshold: {} against {}",
		mean(&plain),
		mean(&nothing)
	);
}

#[test]
fn lens_flare_and_streaks_add_light() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	let base = |desc: &mut GraphDesc, extra: &[(&str, serde_json::Value)]| {
		set_param(desc, TONEMAP, "operator", "none");
		let mut params = vec![("threshold", 0.0.into()), ("intensity", 0.0.into())];
		params.extend(extra.iter().cloned());
		insert_post(desc, "zenith.bloom", "hdr", "hdr", &params);
	};
	edit_graph(&mut scene, |desc| base(desc, &[]));
	scene.render_frames(4);
	let off = mean(&scene.image());
	edit_graph(&mut scene, |desc| base(desc, &[("flare_intensity", 2.0.into())]));
	scene.render_frames(4);
	let flare = mean(&scene.image());
	assert!(flare > off, "ghosts add light: {off} then {flare}");
	edit_graph(&mut scene, |desc| base(desc, &[("streak_intensity", 2.0.into())]));
	scene.render_frames(4);
	let streak = mean(&scene.image());
	assert!(streak > off, "streaks add light: {off} then {streak}");
}

/// A small bright thing in the dark, 256 pixels square, with a star of `rays`
/// that is turned by `rotation` degrees.
fn star_picture(scene: &mut Scene, intensity: f64, rays: u32, rotation: f64, length: f64) -> Vec<[u8; 4]> {
	edit_graph(scene, |desc| {
		let old = desc
			.nodes
			.iter()
			.find(|node| node.pass == "zenith.bloom")
			.map(|node| node.id);
		if let Some(id) = old {
			desc.remove_node(id);
		}
		set_param(desc, SKY, "intensity", 0.0);
		set_param(desc, TONEMAP, "operator", "none");
		insert_post(
			desc,
			"zenith.bloom",
			"hdr",
			"hdr",
			&[
				("intensity", 0.0.into()),
				("star_intensity", intensity.into()),
				("star_rays", rays.into()),
				("star_rotation", rotation.into()),
				("star_length", length.into()),
			],
		);
	});
	scene.render_frames(4);
	scene.image()
}

#[test]
fn a_bright_point_has_a_star_with_the_rays_it_is_asked_for() {
	const SIDE: f32 = 256.0;
	let Some(mut scene) = far_light_scene() else {
		return;
	};
	scene.resize((256, 256));
	let plain = star_picture(&mut scene, 0.0, 6, 0.0, 0.5);
	// The brightness at `radius` pixels from the middle, `angle` degrees from
	// the top, counterclockwise.
	let at = |image: &[[u8; 4]], angle: f32, radius: f32| {
		let (left, up) = angle.to_radians().sin_cos();
		let x = SIDE.mul_add(0.5, -left * radius);
		let y = SIDE.mul_add(0.5, -up * radius);
		#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // inside of the picture
		let pixel = image[y as usize * SIDE as usize + x as usize];
		pixel[..3].iter().map(|&v| u32::from(v)).sum::<u32>()
	};
	assert!(at(&plain, 0.0, 40.0) < 6, "the picture is dark around the light");
	for (rays, rotation) in [(4_u16, 0.0_f32), (4, 45.0), (6, 0.0), (5, 0.0), (8, 10.0)] {
		let image = star_picture(&mut scene, 0.2, rays.into(), rotation.into(), 0.5);
		for ray in 0..rays {
			let angle = (360.0 / f32::from(rays)).mul_add(f32::from(ray), rotation);
			let on = at(&image, angle, 40.0);
			let between = at(&image, angle + 180.0 / f32::from(rays), 40.0);
			assert!(
				on > 40 && on > between * 3,
				"{rays} rays, {rotation} degrees: {on} on ray {ray}, {between} beside it"
			);
			let farther = at(&image, angle, 70.0);
			assert!(farther < on, "a ray fades: {on}, then {farther}");
		}
	}
	let short = star_picture(&mut scene, 0.2, 4, 0.0, 0.1);
	let long = star_picture(&mut scene, 0.2, 4, 0.0, 0.5);
	let (near, far) = (at(&short, 0.0, 60.0), at(&long, 0.0, 60.0));
	assert!(far > near + 20, "a longer star reaches farther: {near}, {far}");
}

#[test]
#[ignore = "writes pictures of stars around lights to target/tmp"]
fn write_star_pictures() {
	use zenith_components::Transform;
	use zenith_renderer::components::PointLight;
	let mut pictures = Vec::new();
	for (rays, rotation, intensity) in [(6, 0.0, 0.0), (6, 0.0, 3.0), (4, 45.0, 3.0), (8, 0.0, 3.0)] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		scene.resize((512, 384));
		scene.spawn_box(DVec3::new(0.0, -2.0, -10.0), DVec3::new(30.0, 0.2, 30.0));
		for (x, y, z, color) in [
			(-3.0, 0.6, -4.0, [1.0, 0.75, 0.5]),
			(0.6, 1.4, -8.0, [0.6, 0.8, 1.0]),
			(3.4, 0.2, -3.0, [1.0, 0.95, 0.85]),
			(2.2, 1.6, -14.0, [1.0, 0.4, 0.3]),
		] {
			let at = DVec3::new(x, y, z);
			scene.spawn_box(at, DVec3::splat(0.12));
			let light = PointLight {
				color,
				intensity: 60.0 * NITS,
				unit: LampUnit::Candela,
				range: 12.0,
				..PointLight::default()
			};
			let transform = Transform {
				position: at + DVec3::new(0.0, 0.0, 0.35),
				..Transform::default()
			};
			scene.world.world_mut().spawn((light, transform));
		}
		edit_graph(&mut scene, |desc| {
			set_param(desc, SKY, "intensity", 0.01);
			insert_post(
				desc,
				"zenith.bloom",
				"hdr",
				"hdr",
				&[
					("star_intensity", intensity.into()),
					("star_rays", rays.into()),
					("star_rotation", rotation.into()),
				],
			);
		});
		scene.render_frames(6);
		pictures.push(scene.image());
	}
	common::write_sheet("stars", (512, 384), &pictures);
}

/// Puts an anti-aliasing node in front of the tone mapper.
fn with_aa(desc: &mut GraphDesc, pass: &str) {
	insert_post(desc, pass, "hdr", "color", &[]);
}

#[test]
fn anti_aliasing_changes_the_edges_and_leaves_the_rest() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	scene.render_frames(4);
	let plain = scene.image();
	for pass in ["zenith.fxaa", "zenith.smaa", "zenith.cmaa2"] {
		edit_graph(&mut scene, |desc| with_aa(desc, pass));
		scene.render_frames(4);
		let smooth = scene.image();
		let changed = plain.iter().zip(&smooth).filter(|(a, b)| a != b).count();
		assert!(changed > 5, "{pass} changes the edges: {changed} pixels");
		assert!(
			changed < plain.len() / 3,
			"{pass} leaves most of the picture alone: {changed} pixels"
		);
		assert!(
			(mean(&smooth) - mean(&plain)).abs() < 2.0,
			"{pass} keeps the brightness"
		);
		// The top rows are the plain sky: no edge, no change.
		assert_eq!(plain[..common::SIZE as usize], smooth[..common::SIZE as usize]);
	}
}

/// Beams at several slants before the sky, without multisampling, `size` pixels
/// square.
fn beams(size: u32) -> Option<Scene> {
	use zenith_components::Transform;
	use zenith_renderer::{RenderSettings, components::Model};
	let mut scene = Scene::new()?;
	scene.world.world_mut().resource_mut::<RenderSettings>().msaa = 1;
	scene.resize((size, size));
	for (i, turn) in (0..).zip([0.08_f32, 0.3, -0.15, 0.6, 1.45, 0.0]) {
		let model = Model {
			mesh: scene.cube,
			material: scene.material,
		};
		let transform = Transform {
			position: DVec3::new(0.0, f64::from(i).mul_add(0.7, -1.75), 0.0),
			scale: DVec3::new(2.4, 0.12, 0.1),
			orientation: glam::Quat::from_rotation_z(turn),
		};
		scene.world.world_mut().spawn((model, transform));
	}
	Some(scene)
}

#[test]
fn cmaa2_brings_slanted_edges_closer_to_the_true_picture() {
	const SMALL: u32 = 128;
	const TIMES: u32 = 8;
	let (Some(mut scene), Some(mut fine)) = (beams(SMALL), beams(SMALL * TIMES)) else {
		return;
	};
	for scene in [&mut scene, &mut fine] {
		edit_graph(scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
		scene.render_frames(6);
	}
	// The true picture: the mean of 64 samples a pixel.
	let fine = fine.image();
	let truth: Vec<[f32; 3]> = (0..SMALL * SMALL)
		.map(|i| {
			let (x, y) = (i % SMALL * TIMES, i / SMALL * TIMES);
			let mut sum = [0.0; 3];
			for at in 0..TIMES * TIMES {
				let p = fine[((y + at / TIMES) * SMALL * TIMES + x + at % TIMES) as usize];
				for channel in 0..3 {
					sum[channel] += f32::from(p[channel]);
				}
			}
			#[allow(clippy::cast_precision_loss)] // a small number
			sum.map(|sum| sum / (TIMES * TIMES) as f32)
		})
		.collect();
	let error = |image: &[[u8; 4]]| {
		image
			.iter()
			.zip(&truth)
			.flat_map(|(p, truth)| (0..3).map(|i| (f32::from(p[i]) - truth[i]).powi(2)))
			.sum::<f32>()
	};
	let plain = scene.image();
	edit_graph(&mut scene, |desc| with_aa(desc, "zenith.cmaa2"));
	scene.render_frames(4);
	let smooth = scene.image();
	assert!(
		error(&smooth) < error(&plain) * 0.6,
		"the error of the edges: {} without, {} with",
		error(&plain),
		error(&smooth)
	);
	// The last beam lies straight: there is no step in it, and none is made.
	// These columns are clear of the ones that cross it.
	let row = |y: u32| (y * SMALL + 76) as usize..(y * SMALL + 96) as usize;
	let mut rows = 0;
	for y in 0..22 {
		assert_eq!(plain[row(y)], smooth[row(y)], "row {y} of a straight beam");
		rows += usize::from(plain[row(y)][0][2] < 128);
	}
	assert!((4..10).contains(&rows), "the beam is there: {rows} rows");
}

#[test]
#[ignore = "writes pictures of slanted beams with every anti-aliasing to target/tmp"]
fn write_beam_pictures() {
	let mut pictures = Vec::new();
	for pass in [None, Some("zenith.fxaa"), Some("zenith.smaa"), Some("zenith.cmaa2")] {
		let Some(mut scene) = beams(128) else {
			return;
		};
		if let Some(pass) = pass {
			edit_graph(&mut scene, |desc| with_aa(desc, pass));
		}
		scene.render_frames(6);
		// Four times as large, to see the pixels.
		let image = scene.image();
		pictures.push(
			(0..512 * 512)
				.map(|i| image[i / 512 / 4 * 128 + i % 512 / 4])
				.collect::<Vec<_>>(),
		);
	}
	common::write_sheet("beams", (512, 512), &pictures);
}

#[test]
#[ignore = "writes the pictures of the anti-aliasing to target/tmp"]
fn write_aa_pictures() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp")).expect("folder");
	let size = common::SIZE;
	let zoom = 6;
	let mut sheet = image::RgbImage::new((size * zoom + 8) * 3, size * zoom);
	for (i, pass) in ["none", "zenith.fxaa", "zenith.smaa"].into_iter().enumerate() {
		edit_graph(&mut scene, |desc| {
			if pass != "none" {
				with_aa(desc, pass);
			}
		});
		scene.render_frames(4);
		let image = scene.image();
		for y in 0..size * zoom {
			for x in 0..size * zoom {
				let p = image[((y / zoom) * size + x / zoom) as usize];
				sheet.put_pixel(i as u32 * (size * zoom + 8) + x, y, image::Rgb([p[0], p[1], p[2]]));
			}
		}
	}
	sheet
		.save(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp/aa_all.png"))
		.expect("write");
}

/// The prepass node of the built-in graph.
const PREPASS: NodeId = NodeId(16);

/// Puts TAA in front of the tone mapper, with the motion vectors of the
/// G-buffer.
fn with_taa(desc: &mut GraphDesc, params: &[(&str, serde_json::Value)]) {
	let id = insert_post(desc, "zenith.taa", "hdr", "color", params);
	desc.connect(SlotRef::new(PREPASS, "velocity"), SlotRef::new(RESOLVE, "velocity"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_velocity"), SlotRef::new(id, "velocity"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
}

/// The mean difference between two pictures, 0 to 255.
#[allow(clippy::cast_precision_loss)]
fn difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> f32 {
	let sum: u64 = a
		.iter()
		.zip(b)
		.flat_map(|(p, q)| (0..3).map(move |i| u64::from(p[i].abs_diff(q[i]))))
		.sum();
	sum as f32 / (a.len() * 3) as f32
}

fn move_camera(scene: &mut Scene, x: f64) {
	use zenith_renderer::extract::ExtraViews;
	let mut extra = scene.world.world_mut().resource_mut::<ExtraViews>();
	extra.0[0].position.x = x;
}

#[test]
fn taa_settles_on_a_still_picture() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	scene.render_frames(4);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| with_taa(desc, &[]));
	scene.render_frames(24);
	let settled = scene.image();
	assert_ne!(plain, settled, "TAA changes the picture");
	assert!(
		difference(&plain, &settled) < 6.0,
		"it is the same picture: {}",
		difference(&plain, &settled)
	);
	// Two more frames change nothing much: it has settled.
	scene.render_frames(2);
	assert!(difference(&settled, &scene.image()) < 3.0, "the picture is stable");
}

/// The pixels that are neither the bright box nor the dark sky, but a mix.
fn mixed(image: &[[u8; 4]]) -> usize {
	let brightest = image.iter().map(|p| p[1]).max().unwrap_or(0);
	image
		.iter()
		.filter(|p| p[1] > brightest / 4 && p[1] < brightest / 4 * 3)
		.count()
}

#[test]
fn taa_smooths_the_edges() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	// A white box on black, turned a little: its edges are stairs.
	scene.spawn_box_of(
		zenith_renderer::assets::builtin::MATERIAL,
		DVec3::ZERO,
		DVec3::new(2.0, 2.0, 0.1),
	);
	scene.look(DVec3::new(0.35, 0.3, 4.0), 0.08, -0.08);
	edit_graph(&mut scene, |desc| {
		set_param(desc, TONEMAP, "operator", "none");
		set_param(desc, SKY, "intensity", 0.0);
	});
	scene.render_frames(6);
	let stairs = mixed(&scene.image());
	edit_graph(&mut scene, |desc| with_taa(desc, &[("sharpness", 0.0.into())]));
	scene.render_frames(32);
	let smooth = mixed(&scene.image());
	assert!(
		smooth > stairs + 60,
		"{smooth} mixed pixels at the edges, {stairs} without"
	);
}

/// A host that draws into a texture has no window to hold it back: the renderer
/// must, or the frames pile up with all their textures.
#[test]
fn the_host_does_not_run_away_from_the_gpu() {
	use std::sync::{
		Arc,
		atomic::{AtomicU32, Ordering},
	};

	use zenith_renderer::{RenderSettings, Renderer};

	let Some(mut scene) = lit_scene() else {
		return;
	};
	scene.resize((1920, 1080));
	scene.render_frames(4);
	scene.wait_for_gpu();
	let done = Arc::new(AtomicU32::new(0));
	let mut behind = 0;
	for frame in 1..=20 {
		scene.render_frames(1);
		behind = behind.max(frame - 1 - done.load(Ordering::Relaxed));
		let done = Arc::clone(&done);
		scene
			.world
			.world()
			.resource::<Renderer>()
			.queue()
			.on_submitted_work_done(move || {
				done.fetch_add(1, Ordering::Relaxed);
			});
	}
	let allowed = RenderSettings::default().max_frame_latency;
	assert!(behind <= allowed, "{behind} frames wait, {allowed} may");
}

/// What draws over the picture of the TAA (the bloom does) must not get into
/// its history: it would be added again every frame.
#[test]
fn what_comes_after_the_taa_does_not_pile_up() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| {
		set_param(desc, TONEMAP, "operator", "none");
		with_taa(desc, &[]);
		let taa = desc
			.nodes
			.iter()
			.find(|node| node.pass == "zenith.taa")
			.map(|node| node.id)
			.expect("the TAA node");
		let bloom = desc.add_node("zenith.bloom", [1500.0, 300.0]);
		set_param(desc, bloom, "threshold", 0.0);
		set_param(desc, bloom, "intensity", 0.2);
		desc.connect(SlotRef::new(taa, "color"), SlotRef::new(bloom, "hdr"));
		desc.connect(SlotRef::new(bloom, "hdr"), SlotRef::new(TONEMAP, "hdr"));
	});
	scene.render_frames(6);
	let early = scene.image();
	scene.render_frames(40);
	let late = scene.image();
	let light = |image: &[[u8; 4]]| image.iter().map(|p| u32::from(p[1])).sum::<u32>() as f32;
	let grown = light(&late) / light(&early);
	assert!((grown - 1.0).abs() < 0.02, "the light grew {grown} times");
}

#[test]
fn taa_follows_the_motion_without_a_trail() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| with_taa(desc, &[]));
	scene.render_frames(8);
	let before = scene.image();
	for i in 1..=24 {
		move_camera(&mut scene, f64::from(i) * 0.03);
		scene.render_frames(1);
	}
	let moving = scene.image();
	// The same place, without TAA.
	edit_graph(&mut scene, |desc| {
		let taa = desc
			.nodes
			.iter()
			.find(|node| node.pass == "zenith.taa")
			.map(|node| node.id)
			.expect("the TAA node");
		desc.remove_node(taa);
		desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(TONEMAP, "hdr"));
	});
	scene.render_frames(3);
	let plain = scene.image();
	let trail = difference(&plain, &moving);
	let moved = difference(&plain, &before);
	assert!(moved > 4.0, "the camera did move: {moved}");
	assert!(
		trail < moved / 3.0,
		"no trail behind a moving camera: {trail} against {moved} for the move"
	);
}

/// A cube that rests on a floor, so there is a corner between them.
fn corner_scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.spawn_cube(DVec3::new(0.0, -0.9, 0.0));
	scene.spawn_box(DVec3::new(0.0, -1.5, 0.0), DVec3::new(10.0, 0.2, 10.0));
	scene.look_from_above(None);
	Some(scene)
}

/// Puts the ambient occlusion in front of the tone mapper, with the depth and
/// the normal of the G-buffer.
fn with_ao(desc: &mut GraphDesc, params: &[(&str, serde_json::Value)]) {
	let id = insert_post(desc, "zenith.ao", "hdr", "color", params);
	desc.connect(SlotRef::new(PREPASS, "normal"), SlotRef::new(RESOLVE, "normal"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_normal"), SlotRef::new(id, "normal"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
}

#[test]
fn ambient_occlusion_darkens_corners_and_nothing_else() {
	let Some(mut scene) = corner_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.render_frames(4);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| with_ao(desc, &[("radius", 0.8.into())]));
	scene.render_frames(4);
	let occluded = scene.image();
	let size = common::SIZE as usize;
	let ratio = |i: usize| f32::from(occluded[i][1]) / f32::from(plain[i][1].max(1));
	let darkest = (0..occluded.len()).map(ratio).fold(f32::MAX, f32::min);
	assert!(darkest < 0.85, "a corner is darker: {darkest}");
	assert!(
		(0..occluded.len()).all(|i| ratio(i) < 1.02),
		"occlusion never brightens"
	);
	// The sky at the top is not touched.
	assert!(
		(0..size).all(|x| (ratio(x) - 1.0).abs() < 0.02),
		"the sky has no occlusion"
	);
	let dark = (0..occluded.len()).filter(|&i| ratio(i) < 0.97).count();
	assert!(dark < occluded.len() / 2, "most of the picture stays: {dark} darkened");
}

/// The same before the light: the opaque pass hides the sky with it.
#[test]
fn ambient_occlusion_before_the_light_hides_the_sky_and_not_the_sun() {
	for msaa in [1, 4] {
		let Some(mut scene) = corner_scene() else {
			return;
		};
		scene
			.world
			.world_mut()
			.resource_mut::<zenith_renderer::RenderSettings>()
			.msaa = msaa;
		edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
		let occlusion = |scene: &mut Scene| {
			let ao = |intensity: f64| {
				move |desc: &mut GraphDesc| {
					let id = desc
						.nodes
						.iter()
						.find(|node| node.pass == "zenith.ao")
						.map(|node| node.id);
					let id = id.unwrap_or_else(|| desc.add_node("zenith.ao", [0.0, 0.0]));
					set_param(desc, id, "radius", 0.8);
					set_param(desc, id, "intensity", intensity);
					desc.connect(SlotRef::new(PREPASS, "normal"), SlotRef::new(id, "normal"));
					desc.connect(SlotRef::new(PREPASS, "depth"), SlotRef::new(id, "depth"));
					desc.connect(SlotRef::new(id, "ao"), SlotRef::new(OPAQUE, "ao"));
				}
			};
			let [with, without] = [1.0, 0.0].map(|intensity| {
				edit_graph(scene, ao(intensity));
				scene.render_frames(4);
				scene.image()
			});
			with.iter()
				.zip(&without)
				.map(|(with, without)| f32::from(with[1]) / f32::from(without[1].max(1)))
				.collect::<Vec<f32>>()
		};
		let sky = occlusion(&mut scene);
		let darkest = |ratios: &[f32]| ratios.iter().copied().fold(f32::MAX, f32::min);
		assert!(darkest(&sky) < 0.85, "a corner is darker: {}", darkest(&sky));
		assert!(sky.iter().all(|ratio| *ratio < 1.02), "occlusion never brightens");
		assert!(
			sky.iter().filter(|ratio| **ratio < 0.97).count() < sky.len() / 2,
			"most of the picture stays"
		);
		// With a strong sun from above the same corners are nearly as bright.
		scene.world.world_mut().spawn((
			zenith_renderer::components::DirectionalLight {
				illuminance: 3.0 * NITS,
				..Default::default()
			},
			Transform {
				orientation: Quat::from_rotation_x(-0.8),
				..Transform::default()
			},
		));
		let sun = occlusion(&mut scene);
		assert!(
			darkest(&sun) > darkest(&sky) + 0.05,
			"{} in the sun, {} without",
			darkest(&sun),
			darkest(&sky)
		);
	}
}

#[test]
fn fog_thickens_with_the_distance() {
	let Some(mut scene) = corner_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.render_frames(4);
	let plain = scene.image();
	edit_graph(&mut scene, |desc| {
		let id = insert_post(
			desc,
			"zenith.fog",
			"hdr",
			"color",
			&[
				("color", serde_json::json!([1.0, 0.0, 1.0, 1.0])),
				("density", 0.08.into()),
				("height_falloff", 0.0.into()),
				("sky_fog", 0.0.into()),
			],
		);
		desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
	});
	scene.render_frames(4);
	let fogged = scene.image();
	let size = common::SIZE as usize;
	// Green is what the magenta fog takes away. The floor: near is the bottom
	// of the picture, far is under the horizon.
	let kept = |image: &[[u8; 4]], y: usize| f32::from(image[y * size + 4][1]);
	let near = kept(&fogged, size - 2) / kept(&plain, size - 2).max(1.0);
	let far = kept(&fogged, size * 3 / 5) / kept(&plain, size * 3 / 5).max(1.0);
	assert!(far < near, "the far floor is fogged more: {far} against {near}");
	assert!(far < 0.9, "the far floor is clearly fogged: {far}");
	// The sky is left alone with `sky_fog` 0.
	assert_eq!(plain[..size], fogged[..size]);
}

/// The sky of the view: a picture of the sample project, or the default one.
fn set_sky(scene: &mut Scene, picture: bool) {
	use zenith_renderer::{assets::AssetRegistry, extract::ExtraViews};
	let registry = scene.world.world().resource::<AssetRegistry>();
	let sky = picture.then(|| (common::id_of(registry, "Assets://Sky/pure-sky.zenithtexture"), 1.0));
	scene.world.world_mut().resource_mut::<ExtraViews>().0[0].environment = sky;
}

/// Puts a fog in front of the tone mapper, with the depth of the G-buffer.
fn with_fog(desc: &mut GraphDesc, params: &[(&str, serde_json::Value)]) {
	let id = insert_post(desc, "zenith.fog", "hdr", "color", params);
	feed(desc, id, false);
}

#[test]
fn things_in_a_thick_fog_of_the_color_of_the_sky_cannot_be_told_from_the_sky() {
	for (picture, yaw) in [(false, 0.0), (true, 0.0), (true, 2.0)] {
		let (Some(mut empty), Some(mut walled)) = (Scene::new(), Scene::new()) else {
			return;
		};
		// A room around the camera: every pixel is a wall.
		for (at, size) in [
			(DVec3::new(0.0, 0.0, -20.0), DVec3::new(80.0, 80.0, 1.0)),
			(DVec3::new(0.0, 0.0, 28.0), DVec3::new(80.0, 80.0, 1.0)),
			(DVec3::new(-24.0, 0.0, 4.0), DVec3::new(1.0, 80.0, 80.0)),
			(DVec3::new(24.0, 0.0, 4.0), DVec3::new(1.0, 80.0, 80.0)),
		] {
			walled.spawn_box(at, size);
		}
		let fog = |share: f64| {
			vec![
				("density", serde_json::json!(2.0)),
				("height_falloff", 0.0.into()),
				("sky_color", share.into()),
				("sky_blur", 0.0.into()),
			]
		};
		for scene in [&mut empty, &mut walled] {
			set_sky(scene, picture);
			scene.look(DVec3::new(0.0, 0.0, 4.0), yaw, 0.0);
			edit_graph(scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
			scene.render_frames(30);
		}
		let sky = empty.image();
		let bare = walled.image();
		edit_graph(&mut walled, |desc| with_fog(desc, &fog(1.0)));
		walled.render_frames(4);
		let foggy = walled.image();
		let size = common::SIZE as usize;
		// The upper half looks at the sky.
		let half = size / 2 * size;
		let worst = |a: &[[u8; 4]], b: &[[u8; 4]]| {
			a.iter()
				.zip(b)
				.flat_map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i])))
				.max()
				.expect("pixels")
		};
		assert!(
			worst(&bare[..half], &sky[..half]) > 40,
			"{picture}, {yaw}: there are walls"
		);
		let off = worst(&foggy[..half], &sky[..half]);
		assert!(off <= 3, "{picture}, {yaw}: the fog is {off} levels off the sky");
		// The lower half has the color at the horizon, not that of the ground.
		let horizon = &sky[half - size..half];
		let off = worst(&foggy[half + size..half + 2 * size], horizon);
		assert!(off <= 6, "{picture}, {yaw}: under the horizon it is {off} levels off");
		// With a share of 0 it is the color of the fog, whatever the sky is.
		edit_graph(&mut walled, |desc| {
			let old = desc
				.nodes
				.iter()
				.find(|node| node.pass == "zenith.fog")
				.map(|node| node.id);
			desc.remove_node(old.expect("the fog"));
			with_fog(desc, &fog(0.0));
		});
		walled.render_frames(4);
		let plain = walled.image();
		assert!(worst(&plain[..half], &[plain[0]].repeat(half)) <= 1, "one color");
	}
}

#[test]
#[ignore = "writes the pictures of the fog with the color of the sky to target/tmp"]
fn write_sky_fog_pictures() {
	let mut pictures = Vec::new();
	for (picture, share) in [(false, 0.0), (false, 1.0), (true, 0.0), (true, 1.0)] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		scene.resize((512, 384));
		set_sky(&mut scene, picture);
		scene.spawn_box(DVec3::new(0.0, -1.0, -500.0), DVec3::new(2000.0, 1.0, 2000.0));
		// Rows of towers that go away to the horizon.
		for row in 0..12_i32 {
			for column in -6..=6_i32 {
				let height = f64::from((row * 14 + column * 10).rem_euclid(18) + 6);
				let at = DVec3::new(f64::from(column * 16), 0.0, f64::from(-14 - row * 22));
				scene.spawn_box(at, DVec3::new(4.0, height, 4.0));
			}
		}
		scene.look(DVec3::new(3.0, 5.0, 8.0), 0.3, -0.02);
		edit_graph(&mut scene, |desc| {
			with_fog(
				desc,
				&[
					("density", 0.02.into()),
					("height_falloff", 0.03.into()),
					("sky_color", share.into()),
				],
			);
		});
		scene.render_frames(30);
		pictures.push(scene.image());
	}
	common::write_sheet("sky_fog", (512, 384), &pictures);
}

#[test]
#[ignore = "writes the pictures of the ambient occlusion and the fog to target/tmp"]
fn write_ao_and_fog_pictures() {
	let Some(mut scene) = corner_scene() else {
		return;
	};
	std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp")).expect("folder");
	let size = common::SIZE;
	let zoom = 6;
	let mut sheet = image::RgbImage::new((size * zoom + 8) * 3, size * zoom);
	for i in 0..3 {
		edit_graph(&mut scene, |desc| match i {
			0 => {}
			1 => with_ao(desc, &[("radius", 0.8.into())]),
			_ => {
				let id = insert_post(
					desc,
					"zenith.fog",
					"hdr",
					"color",
					&[("density", 0.05.into()), ("height_falloff", 0.0.into())],
				);
				desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
			}
		});
		scene.render_frames(4);
		let image = scene.image();
		for y in 0..size * zoom {
			for x in 0..size * zoom {
				let p = image[((y / zoom) * size + x / zoom) as usize];
				sheet.put_pixel(i * (size * zoom + 8) + x, y, image::Rgb([p[0], p[1], p[2]]));
			}
		}
	}
	sheet
		.save(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp/ao_fog.png"))
		.expect("write");
}

fn grade(desc: &mut GraphDesc, params: &[(&str, serde_json::Value)]) {
	insert_post(desc, "zenith.color_grade", "hdr", "color", params);
}

/// The channels of the pixel in the middle of the picture.
fn middle(image: &[[u8; 4]]) -> [f32; 3] {
	let size = common::SIZE as usize;
	let p = image[size / 2 * size + size / 2];
	[f32::from(p[0]), f32::from(p[1]), f32::from(p[2])]
}

#[test]
fn grading_with_nothing_changed_changes_nothing_and_each_control_does_its_work() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.render_frames(4);
	let plain = scene.image();

	edit_graph(&mut scene, |desc| grade(desc, &[]));
	scene.render_frames(4);
	assert!(
		difference(&plain, &scene.image()) < 0.5,
		"the neutral grade leaves the picture as it is"
	);

	// No saturation: gray.
	edit_graph(&mut scene, |desc| grade(desc, &[("saturation", 0.0.into())]));
	scene.render_frames(4);
	let gray = scene.image();
	assert!(
		gray.iter()
			.all(|p| p[0].abs_diff(p[1]) <= 2 && p[1].abs_diff(p[2]) <= 2),
		"every pixel is gray"
	);

	// Warm: more red than blue than before.
	edit_graph(&mut scene, |desc| grade(desc, &[("temperature", 0.8.into())]));
	scene.render_frames(4);
	let warm = middle(&scene.image());
	let before = middle(&plain);
	assert!(
		warm[0] / warm[2].max(1.0) > before[0] / before[2].max(1.0),
		"warm: {warm:?} against {before:?}"
	);

	// Two stops up is brighter; more contrast spreads the picture.
	edit_graph(&mut scene, |desc| grade(desc, &[("exposure", 1.0.into())]));
	scene.render_frames(4);
	assert!(mean(&scene.image()) > mean(&plain) + 3.0, "brighter");
	edit_graph(&mut scene, |desc| grade(desc, &[("contrast", 1.8.into())]));
	scene.render_frames(4);
	assert_ne!(scene.image(), plain, "contrast changes the picture");
}

/// A strip of an identity table of `size` squares, with the blue and green
/// channels swapped when `swap` is set: a table that is easy to tell.
fn strip(size: u32, swap: bool) -> image::RgbaImage {
	let mut picture = image::RgbaImage::new(size * size, size);
	let scale = |v: u32| u8::try_from(v * 255 / (size - 1)).expect("a byte");
	for blue in 0..size {
		for green in 0..size {
			for red in 0..size {
				let (g, b) = if swap { (blue, green) } else { (green, blue) };
				picture.put_pixel(
					blue * size + red,
					green,
					image::Rgba([scale(red), scale(g), scale(b), 255]),
				);
			}
		}
	}
	picture
}

#[test]
fn a_lookup_table_of_the_project_regrades_the_picture() {
	use zenith_filesystem::{Project, ZPath};
	use zenith_renderer::{
		ProjectRes,
		assets::{AssetRegistry, ops::import_texture},
	};
	let Some(mut scene) = lit_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.render_frames(4);
	let plain = scene.image();

	// A project of its own with two tables in it.
	let dir = tempfile::tempdir().expect("a folder");
	let project = Project::create(dir.path().join("P")).expect("a project");
	let mut registry = AssetRegistry::scan(&project).expect("scan");
	let folder = ZPath::new("Assets://").expect("a path");
	for (name, swap) in [("identity", false), ("swapped", true)] {
		let file = dir.path().join(format!("{name}.png"));
		strip(16, swap).save(&file).expect("a picture");
		import_texture(
			&project,
			&mut registry,
			&file,
			&folder,
			Some(zenith_renderer::assets::import::image::TextureUsage::Data),
		)
		.expect("import");
	}
	scene
		.world
		.world_mut()
		.insert_resource(ProjectRes(std::sync::Arc::new(project)));
	scene.world.world_mut().insert_resource(registry);

	let with = |scene: &mut Scene, name: &str| {
		edit_graph(scene, |desc| {
			grade(
				desc,
				&[
					("lut", format!("Assets://{name}.zenithtexture").into()),
					("lut_size", 16.into()),
				],
			);
		});
		// A few frames for the texture to load.
		for _ in 0..20 {
			scene.render_frames(1);
			scene.wait_for_gpu();
		}
		scene.image()
	};
	let identity = with(&mut scene, "identity");
	assert!(
		difference(&plain, &identity) < 6.0,
		"an identity table keeps the picture: {}",
		difference(&plain, &identity)
	);
	let swapped = with(&mut scene, "swapped");
	assert!(
		difference(&plain, &swapped) > 8.0,
		"a table that swaps the channels changes it: {}",
		difference(&plain, &swapped)
	);
}

/// Links the depth of the G-buffer to `id`, and the velocity if it is wanted.
fn feed(desc: &mut GraphDesc, id: NodeId, velocity: bool) {
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
	if velocity {
		desc.connect(SlotRef::new(PREPASS, "velocity"), SlotRef::new(RESOLVE, "velocity"));
		desc.connect(SlotRef::new(RESOLVE, "resolved_velocity"), SlotRef::new(id, "velocity"));
	}
}

/// How much the picture changes from one pixel to the next along x.
fn detail_along_x(image: &[[u8; 4]]) -> u32 {
	image
		.chunks(common::SIZE as usize)
		.flat_map(|row| row.windows(2).map(|p| u32::from(p[0][0].abs_diff(p[1][0]))))
		.sum()
}

/// The frame after the camera went from `from` to `to` in one step, with a
/// motion blur of `shutter`.
fn panned(scene: &mut Scene, shutter: f64, from: f64, to: f64) -> Vec<[u8; 4]> {
	edit_graph(scene, |desc| {
		let old: Vec<NodeId> = desc
			.nodes
			.iter()
			.filter(|node| node.pass == "zenith.motion_blur")
			.map(|node| node.id)
			.collect();
		for id in old {
			desc.remove_node(id);
		}
		let id = insert_post(
			desc,
			"zenith.motion_blur",
			"hdr",
			"color",
			&[("shutter", shutter.into()), ("samples", 24.into())],
		);
		feed(desc, id, true);
	});
	move_camera(scene, from);
	scene.render_frames(4);
	move_camera(scene, to);
	scene.render_frames(1);
	scene.image()
}

#[test]
fn a_fast_pan_smears_and_a_still_picture_does_not() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	let still = panned(&mut scene, 1.0, 0.5, 0.5);
	// A closed shutter: the picture without any blur.
	let sharp = panned(&mut scene, 0.0, 0.5, 0.5);
	assert!(still == sharp, "nothing moves, nothing is smeared");
	assert!(mean(&sharp) > 1.0, "a closed shutter leaves the picture");

	let sharp = detail_along_x(&panned(&mut scene, 0.0, 0.0, 0.5));
	let half = detail_along_x(&panned(&mut scene, 0.5, 0.0, 0.5));
	let full = detail_along_x(&panned(&mut scene, 1.0, 0.0, 0.5));
	assert!(
		full < half && half < sharp * 9 / 10,
		"a longer shutter smears more: {sharp}, {half}, {full}"
	);
}

#[test]
fn a_moving_thing_smears_outside_of_its_outline() {
	use zenith_components::Transform;
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::new(-0.4, 0.0, 0.0));
	let picture = |scene: &mut Scene, shutter: f64| {
		let place = |scene: &mut Scene, x: f64| {
			let world = scene.world.world_mut();
			let mut query = world.query::<&mut Transform>();
			for mut transform in query.iter_mut(world) {
				transform.position.x = x;
			}
		};
		place(scene, -0.4);
		let _ = panned(scene, shutter, 0.0, 0.0);
		place(scene, 0.0);
		scene.render_frames(1);
		scene.image()
	};
	let sharp = picture(&mut scene, 0.0);
	let smeared = picture(&mut scene, 1.0);
	// Along the row through the middle: the first and the last pixel that the
	// blur changed, against the edges of the sharp cube.
	let size = common::SIZE as usize;
	let row = size / 2 * size..(size / 2 + 1) * size;
	let (sharp, smeared) = (&sharp[row.clone()], &smeared[row]);
	// The row looks along the horizon: the sky has one color there.
	let is_cube = |p: &[u8; 4]| (0..3).any(|i| p[i].abs_diff(sharp[0][i]) > 8);
	let first = sharp.iter().position(is_cube).expect("the cube");
	let last = sharp.iter().rposition(is_cube).expect("the cube");
	let changed = |x: usize| (0..3).any(|i| sharp[x][i].abs_diff(smeared[x][i]) > 2);
	assert!(changed(first - 2), "it smears to the left of the cube at {first}");
	assert!(changed(last + 2), "and to the right of it at {last}");
	assert!(!changed(1) && !changed(size - 2), "but not over the whole picture");
}

/// A dark picture with one small, very bright box far behind the focus.
fn far_light_scene() -> Option<Scene> {
	use zenith_components::Transform;
	use zenith_renderer::components::PointLight;
	let mut scene = Scene::new()?;
	scene.spawn_box(DVec3::new(0.0, 0.0, -10.0), DVec3::new(0.7, 0.7, 0.7));
	scene.world.world_mut().spawn((
		PointLight {
			color: [1.0; 3],
			intensity: 4000.0 * NITS,
			unit: LampUnit::Candela,
			range: 20.0,
			..PointLight::default()
		},
		Transform {
			position: DVec3::new(0.0, 0.0, -7.0),
			..Transform::default()
		},
	));
	Some(scene)
}

fn with_bokeh(desc: &mut GraphDesc, params: &[(&str, serde_json::Value)]) {
	set_param(desc, SKY, "intensity", 0.0);
	let id = insert_post(desc, "zenith.bokeh", "hdr", "color", params);
	feed(desc, id, false);
}

#[test]
fn a_light_out_of_focus_is_a_disc_and_one_in_focus_is_not() {
	let Some(mut scene) = far_light_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| set_param(desc, SKY, "intensity", 0.0));
	scene.render_frames(4);
	let plain = scene.image();
	// The box is 14 m away; a tiny aperture focused on it blurs nothing.
	let sharp_lens = [("focus_distance", 13.5.into()), ("f_stop", 22.0.into())];
	edit_graph(&mut scene, |desc| with_bokeh(desc, &sharp_lens));
	scene.render_frames(4);
	assert!(plain == scene.image(), "in focus: the picture is as it was");

	let open_lens = [
		("focus_distance", 1.0.into()),
		("f_stop", 1.4.into()),
		("focal_length", 135.0.into()),
		("max_radius", 10.0.into()),
	];
	edit_graph(&mut scene, |desc| with_bokeh(desc, &open_lens));
	scene.render_frames(4);
	let blurred = scene.image();
	let lit = |image: &[[u8; 4]], x: i32, y: i32| {
		let middle = common::SIZE.cast_signed() / 2;
		let at = usize::try_from((middle + y) * common::SIZE.cast_signed() + middle + x).expect("inside");
		image[at][0] > 40
	};
	assert!(!lit(&plain, 7, 0), "the light is small when it is sharp");
	// Filled and round: every pixel within 6 of the middle, none past 16.
	for y in -20_i32..=20 {
		for x in -20_i32..=20 {
			let far = x * x + y * y;
			if far <= 36 {
				assert!(lit(&blurred, x, y), "a hole in the disc at {x}, {y}");
			} else if far > 256 {
				assert!(!lit(&blurred, x, y), "light outside of the disc at {x}, {y}");
			}
		}
	}
}

#[test]
fn the_blades_of_the_bokeh_are_seen_in_a_light() {
	use zenith_renderer::components::PointLight;
	let [circle, hexagon] = [0, 6].map(|blades| {
		let mut scene = far_light_scene()?;
		scene.resize((256, 256));
		// Not so bright that the disc is white, edge and all.
		let world = scene.world.world_mut();
		for mut light in world.query::<&mut PointLight>().iter_mut(world) {
			light.intensity = 30.0 * NITS;
		}
		let lens = [
			("focus_distance", 1.0.into()),
			("f_stop", 1.4.into()),
			("focal_length", 135.0.into()),
			("max_radius", 40.0.into()),
			("blades", blades.into()),
		];
		edit_graph(&mut scene, |desc| {
			set_param(desc, TONEMAP, "operator", "none");
			with_bokeh(desc, &lens);
		});
		scene.render_frames(4);
		Some(common::corners_to_sides(&scene.image(), 256, (127.5, 127.5)))
	});
	// `None`: there is no adapter.
	let Some((circle, hexagon)) = circle.zip(hexagon) else {
		return;
	};
	println!("circle {circle}, hexagon {hexagon}");
	assert!((0.97..1.03).contains(&circle), "a circle has no corners: {circle}");
	assert!(hexagon > 1.07, "six blades have six corners: {hexagon}");
}

#[test]
#[ignore = "writes the pictures of the motion blur and the bokeh to target/tmp"]
fn write_motion_blur_and_bokeh_pictures() {
	let (Some(mut scene), Some(mut light)) = (lit_scene(), far_light_scene()) else {
		return;
	};
	let mut pictures = vec![panned(&mut scene, 0.0, 0.0, 0.5), panned(&mut scene, 1.0, 0.0, 0.5)];
	for blades in [0, 6] {
		edit_graph(&mut light, |desc| {
			let old = desc
				.nodes
				.iter()
				.find(|node| node.pass == "zenith.bokeh")
				.map(|node| node.id);
			if let Some(id) = old {
				desc.remove_node(id);
			}
			with_bokeh(
				desc,
				&[
					("focus_distance", 1.0.into()),
					("f_stop", 1.4.into()),
					("focal_length", 85.0.into()),
					("max_radius", 16.0.into()),
					("blades", blades.into()),
				],
			);
		});
		light.render_frames(4);
		pictures.push(light.image());
	}
	std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp")).expect("folder");
	let (size, zoom) = (common::SIZE, 5);
	let mut sheet = image::RgbImage::new((size * zoom + 8) * 4, size * zoom);
	for (i, image) in (0..).zip(&pictures) {
		for y in 0..size * zoom {
			for x in 0..size * zoom {
				let p = image[((y / zoom) * size + x / zoom) as usize];
				sheet.put_pixel(i * (size * zoom + 8) + x, y, image::Rgb([p[0], p[1], p[2]]));
			}
		}
	}
	sheet
		.save(concat!(
			env!("CARGO_MANIFEST_DIR"),
			"/../../target/tmp/motion_bokeh.png"
		))
		.expect("write");
}
