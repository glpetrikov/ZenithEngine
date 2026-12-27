//! `zenith.upscale` and `zenith.motion`: fewer pixels look like all of them,
//! and what is see-through leaves no trail.

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::cast_precision_loss)]

mod common;

use common::{Scene, edit_graph, set_param};
use glam::DVec3;
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	RenderSettings,
	assets::{
		AssetId,
		import::image::TextureUsage,
		json::{BlendMode, MaterialData},
		ops::import_texture,
	},
	components::Model,
	graph::{GraphDesc, NodeId, SlotRef},
};

const SIDE: u32 = 256;
const TONEMAP: NodeId = NodeId(4);
const TRANSPARENT_MESHES: NodeId = NodeId(10);
const PREPASS: NodeId = NodeId(16);
const RESOLVE: NodeId = NodeId(17);

/// Bricks, a floor that goes far away and thin bars in front of the sky.
fn fine_scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.resize((SIDE, SIDE));
	scene.spawn_cube(DVec3::new(-0.8, 0.0, 0.0));
	scene.spawn_box(DVec3::new(0.0, -1.0, -8.0), DVec3::new(20.0, 0.1, 20.0));
	for i in 0..8 {
		scene.spawn_box(
			DVec3::new(f64::from(i).mul_add(0.14, 0.3), 0.6, 0.0),
			DVec3::new(0.01, 1.0, 0.01),
		);
	}
	Some(scene)
}

/// Puts `pass` between the resolve node and the tone mapper.
fn insert(desc: &mut GraphDesc, pass: &str) -> NodeId {
	let id = desc.add_node(pass, [1300.0, 300.0]);
	desc.connect(SlotRef::new(RESOLVE, "resolved_color"), SlotRef::new(id, "hdr"));
	desc.connect(SlotRef::new(id, "color"), SlotRef::new(TONEMAP, "hdr"));
	id
}

/// The same with a pass that goes on with the last frame.
fn insert_temporal(desc: &mut GraphDesc, pass: &str) -> NodeId {
	let id = insert(desc, pass);
	desc.connect(SlotRef::new(PREPASS, "velocity"), SlotRef::new(RESOLVE, "velocity"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_velocity"), SlotRef::new(id, "velocity"));
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(id, "depth"));
	id
}

fn insert_motion(desc: &mut GraphDesc, to: NodeId) {
	let motion = desc.add_node("zenith.motion", [1200.0, 500.0]);
	desc.connect(
		SlotRef::new(TRANSPARENT_MESHES, "meshes"),
		SlotRef::new(motion, "meshes"),
	);
	desc.connect(SlotRef::new(RESOLVE, "resolved_depth"), SlotRef::new(motion, "depth"));
	desc.connect(SlotRef::new(motion, "motion"), SlotRef::new(to, "motion"));
}

fn set_scale(scene: &mut Scene, percent: u32) {
	let mut settings = scene.world.world_mut().resource_mut::<RenderSettings>();
	settings.render_scale = percent;
	settings.msaa = 1;
}

/// The mean difference between two pictures, 0 to 255.
fn difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> f32 {
	let apart = |(p, q): (&[u8; 4], &[u8; 4])| (0..3).map(|i| u32::from(p[i].abs_diff(q[i]))).sum::<u32>();
	a.iter().zip(b).map(apart).sum::<u32>() as f32 / (a.len() * 3) as f32
}

#[test]
fn fewer_pixels_look_like_all_of_them() {
	let Some(mut scene) = fine_scene() else {
		return;
	};
	// Four times the pixels are what it should be.
	set_scale(&mut scene, 200);
	scene.render_frames(6);
	let wanted = scene.image();
	set_scale(&mut scene, 67);
	scene.render_frames(4);
	let plain = difference(&wanted, &scene.image());

	let mut found = Vec::new();
	let mut pictures = vec![wanted.clone()];
	edit_graph(&mut scene, |desc| {
		insert_temporal(desc, "zenith.upscale");
	});
	for percent in [100, 67, 50] {
		set_scale(&mut scene, percent);
		scene.render_frames(90);
		let image = scene.image();
		found.push(difference(&wanted, &image));
		pictures.push(image);
	}
	common::write_sheet("upscale", (SIDE, SIDE), &pictures);
	let [full, two_thirds, half] = found[..] else {
		return;
	};
	eprintln!("67 % as it is {plain}; put together: 100 % {full}, 67 % {two_thirds}, 50 % {half}");
	assert!(
		two_thirds - full < (plain - full) * 0.5,
		"{two_thirds} put together, {plain} not, {full} with all the pixels"
	);
	assert!(
		half < plain,
		"{half} at half the size, {plain} at two thirds not put together"
	);
	// The bars are thinner than a pixel: at two thirds of the size they are in
	// some of the frames only, and must not be taken for a trail.
	let bars = |image: &Vec<[u8; 4]>| {
		let row = |y: usize| &image[y * SIDE as usize + 140..y * SIDE as usize + 205];
		let contrast = |row: &[[u8; 4]]| {
			row.windows(2)
				.map(|p| u32::from(p[0][1].abs_diff(p[1][1])))
				.sum::<u32>()
		};
		(60..125).map(|y| contrast(row(y))).sum::<u32>() as f32
	};
	let [full, two_thirds] = [&pictures[1], &pictures[2]].map(bars);
	eprintln!("the bars: {full}, {two_thirds} at two thirds");
	assert!(two_thirds > full * 0.5, "the bars are gone: {two_thirds} of {full}");
}

#[test]
fn a_still_picture_stays_still() {
	let Some(mut scene) = fine_scene() else {
		return;
	};
	edit_graph(&mut scene, |desc| {
		insert_temporal(desc, "zenith.upscale");
	});
	set_scale(&mut scene, 67);
	scene.render_frames(90);
	let before = scene.image();
	for _ in 0..8 {
		scene.render_frames(1);
		let moved = difference(&before, &scene.image());
		assert!(moved < 0.6, "the picture trembles by {moved}");
	}
}

/// What comes after reads the depth pixel by pixel: it must be as large as the
/// picture, and at the same place.
#[test]
fn what_comes_after_gets_the_depth_at_the_full_size() {
	let Some(mut scene) = fine_scene() else {
		return;
	};
	set_scale(&mut scene, 100);
	edit_graph(&mut scene, |desc| {
		let upscale = insert_temporal(desc, "zenith.upscale");
		let fog = insert(desc, "zenith.fog");
		set_param(desc, fog, "density", 0.2);
		desc.connect(SlotRef::new(upscale, "color"), SlotRef::new(fog, "hdr"));
		desc.connect(SlotRef::new(upscale, "full_depth"), SlotRef::new(fog, "depth"));
	});
	scene.render_frames(60);
	let wanted = scene.image();
	set_scale(&mut scene, 50);
	scene.render_frames(90);
	let apart = difference(&wanted, &scene.image());
	eprintln!("the fog at 50 % is {apart} off");
	assert!(apart < 4.0, "{apart} off with the fog over it");
}

const SMOKE: AssetId = AssetId::from_bytes([0xc1; 16]);
const THIN_SMOKE: AssetId = AssetId::from_bytes([0xc2; 16]);

/// The scene with two materials that blend: a round cloud of light and dark
/// patches, thick and thin.
fn smoky_scene() -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, registry, folder| {
		let file = folder.join("smoke.png");
		image::RgbaImage::from_fn(64, 64, |x, y| {
			let patch = if (x / 5 + y / 7 * 3 + x * y / 200) % 3 == 0 {
				230
			} else {
				60
			};
			let off = (x as f32 - 31.5).hypot(y as f32 - 31.5) / 32.0;
			image::Rgba([patch, patch, patch, if off < 0.8 { 255 } else { 0 }])
		})
		.save(&file)
		.expect("write the picture");
		let to = ZPath::new("Assets://Textures").expect("a folder");
		let smoke = import_texture(project, registry, &file, &to, Some(TextureUsage::Color)).expect("import it");
		for (uuid, alpha) in [(SMOKE, 0.95), (THIN_SMOKE, 0.5)] {
			let material = MaterialData {
				base_color: [1.0, 1.0, 1.0, alpha],
				base_color_texture: Some(smoke.id),
				blend: BlendMode::Blend,
				roughness: 1.0,
				..MaterialData::new(uuid)
			};
			let path = ZPath::new(&format!("Assets://Materials/{uuid}.zenithmaterial")).expect("a path");
			let text = material.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	scene.resize((SIDE, SIDE));
	set_scale(&mut scene, 100);
	scene.spawn_box(DVec3::new(0.0, -1.0, -8.0), DVec3::new(20.0, 0.1, 20.0));
	Some(scene)
}

/// Smoke writes no velocity: without `zenith.motion` it is taken for what is
/// behind it, which stands still, and its patches run into each other.
#[test]
fn smoke_that_flies_past_leaves_no_trail() {
	for pass in ["zenith.taa", "zenith.upscale"] {
		for (material, name) in [(SMOKE, "thick"), (THIN_SMOKE, "thin")] {
			let mut trails = Vec::new();
			let mut pictures = Vec::new();
			for with_motion in [false, true] {
				let Some(mut scene) = smoky_scene() else {
					return;
				};
				let model = Model {
					mesh: scene.cube,
					material,
				};
				let smoke = scene.world.world_mut().spawn((model, Transform::default())).id();
				let place = |scene: &mut Scene, x: f64| {
					let mut place = scene.world.world_mut().get_mut::<Transform>(smoke).expect("it");
					place.position = DVec3::new(x, 0.1, 1.0);
					place.scale = DVec3::new(0.6, 0.6, 0.01);
				};
				edit_graph(&mut scene, |desc| {
					let id = insert_temporal(desc, pass);
					if with_motion {
						insert_motion(desc, id);
					}
				});
				place(&mut scene, 0.4);
				scene.render_frames(60);
				let still = scene.image();
				place(&mut scene, -1.4);
				scene.render_frames(12);
				for i in 1..=30 {
					place(&mut scene, f64::from(i).mul_add(0.06, -1.4));
					scene.render_frames(1);
				}
				let moving = scene.image();
				trails.push(difference(&still, &moving));
				pictures.extend([still, moving]);
			}
			eprintln!("{pass}, {name}: without and with the motion {trails:?}");
			common::write_sheet(&format!("smoke-{pass}-{name}"), (SIDE, SIDE), &pictures);
			let most = if material == SMOKE { 0.6 } else { 1.0 };
			assert!(trails[1] < trails[0] * most, "{pass}, {name}: {trails:?}");
		}
	}
}
