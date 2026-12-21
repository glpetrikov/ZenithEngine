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
