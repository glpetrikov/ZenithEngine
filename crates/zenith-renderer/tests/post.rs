//! The post-processing of the graph, on the pictures it makes.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::Scene;
use glam::DVec3;
use zenith_renderer::{
	Renderer,
	graph::{GraphDesc, GraphId, NodeId, SlotRef},
};

/// The id of the node that tone maps in the built-in graph.
const TONEMAP: NodeId = NodeId(4);
/// The sky.
const SKY: NodeId = NodeId(9);
/// The node that resolves the multisampled picture.
const RESOLVE: NodeId = NodeId(17);

/// Changes the built-in graph.
fn edit_graph(scene: &mut Scene, change: impl FnOnce(&mut GraphDesc)) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	let mut desc = renderer
		.graphs()
		.get(GraphId::BUILTIN)
		.expect("the built-in graph")
		.desc
		.clone();
	change(&mut desc);
	renderer.set_graph(desc);
}

fn set_param(desc: &mut GraphDesc, node: NodeId, name: &str, value: impl Into<serde_json::Value>) {
	desc.node_mut(node)
		.expect("the node is in the graph")
		.params
		.insert(name.into(), value.into());
}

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

/// Puts an anti-aliasing node in front of the tone mapper.
fn with_aa(desc: &mut GraphDesc, pass: &str) {
	insert_post(desc, pass, "hdr", "color", &[]);
}

#[test]
fn fxaa_and_smaa_change_the_edges_and_leave_the_rest() {
	let Some(mut scene) = lit_scene() else {
		return;
	};
	scene.render_frames(4);
	let plain = scene.image();
	for pass in ["zenith.fxaa", "zenith.smaa"] {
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
