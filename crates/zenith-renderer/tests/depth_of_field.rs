//! The depth of field: what is in focus stays, what is in front of it and
//! behind it is blurred.

// A test fails by panicking.
#![allow(clippy::expect_used)]

mod common;

use common::{Scene, corners_to_sides, edit_graph, set_param, write_sheet};
use glam::DVec3;
use zenith_components::{Name, Transform};
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, json::MaterialData},
	components::{BlurQuality, Camera, CameraTarget, DepthOfField, Focus, LampUnit, Lens, PointLight},
	extract::ExtraViews,
	graph::NodeId,
	targets::RenderTargets,
	timing::GpuTimings,
	units::NITS,
};

/// The nodes of the built-in graph.
const TONEMAP: NodeId = NodeId(4);
const DEPTH_OF_FIELD: NodeId = NodeId(23);
const SKY: NodeId = NodeId(9);

/// The side of the pictures.
const SIDE: usize = 256;

type Image = Vec<[u8; 4]>;

fn scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	#[allow(clippy::cast_possible_truncation)] // 256
	scene.resize((SIDE as u32, SIDE as u32));
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	Some(scene)
}

/// Turns the node on, focused `distance` away, with a strong lens.
fn focus_at(scene: &mut Scene, distance: f64) {
	edit_graph(scene, |desc| {
		set_param(desc, DEPTH_OF_FIELD, "enabled", true);
		set_param(desc, DEPTH_OF_FIELD, "focus_distance", distance);
		set_param(desc, DEPTH_OF_FIELD, "f_stop", 1.4);
		set_param(desc, DEPTH_OF_FIELD, "focal_length", 135.0);
		set_param(desc, DEPTH_OF_FIELD, "max_radius", 16.0);
	});
	scene.render_frames(4);
}

/// How much the picture changes from pixel to pixel in the columns.
fn detail(image: &Image, columns: std::ops::Range<usize>) -> u32 {
	image[SIDE * 2 / 5 * SIDE..SIDE * 3 / 5 * SIDE]
		.chunks(SIDE)
		.flat_map(|row| row[columns.clone()].windows(2))
		.map(|p| (0..3).map(|i| u32::from(p[0][i].abs_diff(p[1][i]))).sum::<u32>())
		.sum()
}

fn worst<'a>(a: impl Iterator<Item = &'a [u8; 4]>, b: impl Iterator<Item = &'a [u8; 4]>) -> u8 {
	a.zip(b)
		.flat_map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i])))
		.max()
		.expect("pixels")
}

/// Cubes 2, 5 and 16 meters away, from left to right.
fn spawn_row(scene: &mut Scene) {
	scene.spawn_box(DVec3::new(-0.7, 0.0, 2.0), DVec3::splat(0.3));
	scene.spawn_box(DVec3::new(0.0, 0.0, -1.0), DVec3::ONE);
	scene.spawn_box(DVec3::new(6.0, 0.0, -12.0), DVec3::splat(3.0));
}

/// The columns of the three cubes.
const CUBES: [std::ops::Range<usize>; 3] = [28..76, 100..156, 184..238];

#[test]
fn only_the_cube_in_focus_is_sharp() {
	let Some(mut scene) = scene() else {
		return;
	};
	spawn_row(&mut scene);
	scene.render_frames(5);
	let plain = scene.image();
	// The fronts of the cubes are nearer than their middles.
	for (sharp, distance) in [(0, 1.8), (1, 4.25), (2, 13.75)] {
		focus_at(&mut scene, distance);
		let image = scene.image();
		for (cube, columns) in CUBES.into_iter().enumerate() {
			let (before, after) = (detail(&plain, columns.clone()), detail(&image, columns));
			if cube == sharp {
				assert!(
					after * 100 > before * 90,
					"cube {cube} is in focus at {distance}: {before}, {after}"
				);
			} else {
				assert!(
					after * 100 < before * 70,
					"cube {cube} is blurred at {distance}: {before}, {after}"
				);
			}
		}
	}
}

#[test]
fn a_sharp_thing_does_not_bleed_into_the_background() {
	let Some(mut scene) = scene() else {
		return;
	};
	scene.render_frames(5);
	let sharp_sky = scene.image();
	focus_at(&mut scene, 4.25);
	let sky = scene.image();
	// Over the horizon, which is an edge and so gets softer.
	let above = SIDE * SIDE * 2 / 5;
	assert!(
		worst(sharp_sky[..above].iter(), sky[..above].iter()) <= 2,
		"a smooth sky looks the same out of focus"
	);
	scene.spawn_cube(DVec3::new(0.0, 0.0, -1.0));
	scene.render_frames(4);
	let image = scene.image();
	// The cube takes the columns from 89 to 166.
	for y in SIDE * 2 / 5..SIDE * 3 / 5 {
		for columns in [40..86, 169..216] {
			let columns = y * SIDE + columns.start..y * SIDE + columns.end;
			let off = worst(image[columns.clone()].iter(), sky[columns].iter());
			assert!(off <= 4, "row {y}: the cube glows by {off} levels");
		}
	}
}

#[test]
fn a_blurred_thing_in_front_goes_over_what_is_sharp_behind_it() {
	// The post and the wall have the same bricks: how far the blur goes is seen
	// in front of the sky.
	for wall in [false, true] {
		let Some(mut scene) = scene() else {
			return;
		};
		if wall {
			scene.spawn_box(DVec3::new(0.0, 0.0, -1.0), DVec3::new(8.0, 8.0, 0.1));
		}
		scene.render_frames(5);
		focus_at(&mut scene, if wall { 4.92 } else { 1000.0 });
		check_the_post(&mut scene, wall);
	}
}

/// Puts a blurred post in front of what is in the scene, which is in focus.
fn check_the_post(scene: &mut Scene, wall: bool) {
	let behind = scene.image();
	// A post, 1.2 m away.
	scene.spawn_box(DVec3::new(0.0, 0.0, 2.8), DVec3::new(0.1, 4.0, 0.1));
	scene.render_frames(4);
	let blurred = scene.image();
	// Farther away everything is as sharp as it was.
	for y in 0..SIDE {
		for columns in [0..80, 176..256] {
			let columns = y * SIDE + columns.start..y * SIDE + columns.end;
			assert_eq!(blurred[columns.clone()], behind[columns], "row {y}");
		}
	}
	if wall {
		return;
	}
	edit_graph(scene, |desc| set_param(desc, DEPTH_OF_FIELD, "enabled", false));
	scene.render_frames(4);
	let sharp = scene.image();
	// The columns that the post changes, over the middle rows.
	let changed = |image: &Image, by: u8| {
		(0..SIDE)
			.filter(|x| {
				let rows = (SIDE * 2 / 5..SIDE * 3 / 5).filter(|y| {
					let at = y * SIDE + x;
					(0..3).any(|i| image[at][i].abs_diff(behind[at][i]) > by)
				});
				rows.count() > SIDE / 20
			})
			.collect::<Vec<_>>()
	};
	let (narrow, wide) = (changed(&sharp, 12), changed(&blurred, 12));
	let ends = |columns: &[usize]| (*columns.first().expect("the post"), *columns.last().expect("the post"));
	let ((left, right), (blurred_left, blurred_right)) = (ends(&narrow), ends(&wide));
	assert!(
		blurred_left + 4 < left && blurred_right > right + 4,
		"the post is wider: {left}..{right} sharp, {blurred_left}..{blurred_right} blurred"
	);
	assert!(
		blurred_left + 20 > left && blurred_right < right + 20,
		"but not by more than the blur: {left}..{right}, {blurred_left}..{blurred_right}"
	);
}

/// The picture of a camera entity with `lens`, at the place of the view.
fn picture_of_a_camera(scene: &mut Scene, lens: Option<DepthOfField>) -> Image {
	const TEXTURE: AssetId = AssetId::from_bytes([77; 16]);
	let world = scene.world.world_mut();
	world.resource_mut::<ExtraViews>().0.clear();
	let mut cameras = world.query_filtered::<bevy_ecs::entity::Entity, bevy_ecs::query::With<Camera>>();
	let old: Vec<_> = cameras.iter(world).collect();
	for camera in old {
		world.despawn(camera);
	}
	let camera = Camera {
		#[allow(clippy::cast_possible_truncation)] // 256
		target: CameraTarget::Texture {
			id: TEXTURE,
			size: [SIDE as u32; 2],
		},
		..Camera::default()
	};
	let transform = Transform {
		position: DVec3::new(0.0, 0.0, 4.0),
		..Transform::default()
	};
	let entity = world.spawn((camera, transform)).id();
	if let Some(lens) = lens {
		world.entity_mut(entity).insert(lens);
	}
	scene.render_frames(5);
	let world = scene.world.world();
	let id = world.resource::<RenderTargets>().texture_target(TEXTURE);
	scene.target = id.expect("the texture of the camera");
	scene.image()
}

#[test]
fn a_camera_has_its_own_lens() {
	let Some(mut scene) = scene() else {
		return;
	};
	spawn_row(&mut scene);
	let hero = Transform {
		position: DVec3::new(0.3, 0.4, -0.25),
		..Transform::default()
	};
	scene.world.world_mut().spawn((Name { name: "Hero".into() }, hero));
	let plain = picture_of_a_camera(&mut scene, None);
	let lens = |focus| DepthOfField {
		focus,
		lens: Lens::Physical {
			f_stop: 1.4,
			focal_length: Some(135.0),
			sensor_width: 36.0,
		},
		max_radius: 16.0,
		quality: BlurQuality::High,
		blades: 0,
	};
	let given = picture_of_a_camera(&mut scene, Some(lens(Focus::Distance(4.25))));
	let middle = CUBES[1].clone();
	assert!(
		detail(&given, middle.clone()) * 100 > detail(&plain, middle) * 90,
		"the middle one is sharp"
	);
	for cube in [0, 2] {
		assert!(
			detail(&given, CUBES[cube].clone()) * 100 < detail(&plain, CUBES[cube].clone()) * 70,
			"cube {cube} is not"
		);
	}
	// The same distance, found in two other ways.
	for focus in [Focus::Center, Focus::Named("Hero".into())] {
		let found = picture_of_a_camera(&mut scene, Some(lens(focus.clone())));
		let off = worst(found.iter(), given.iter());
		assert!(off <= 3, "{focus:?} is {off} levels off");
	}
	let nobody = picture_of_a_camera(&mut scene, Some(lens(Focus::Named("Nobody".into()))));
	assert!(nobody == plain, "nothing to focus on, nothing is blurred");
	// The plain way: all of the cubes are within 20 m of the focus.
	let wide = DepthOfField {
		lens: Lens::Plain {
			sharp: 20.0,
			full: 40.0,
		},
		..lens(Focus::Distance(4.25))
	};
	let wide = picture_of_a_camera(&mut scene, Some(wide));
	for columns in CUBES {
		assert!(
			detail(&wide, columns.clone()) * 100 > detail(&plain, columns.clone()) * 95,
			"{columns:?}"
		);
	}
}

/// The id of the lamp material number `at`.
fn lamp(at: usize) -> AssetId {
	let mut bytes = [0xbb; 16];
	bytes[0] = u8::try_from(at).expect("a few lamps");
	AssetId::from_bytes(bytes)
}

/// A scene at night with materials that give off these colors of light.
fn night(lamps: &[[f32; 3]], intensity: f32) -> Option<Scene> {
	let mut scene = Scene::with_own_assets(|project, _, _| {
		for (at, &emissive) in lamps.iter().enumerate() {
			let material = MaterialData {
				uuid: lamp(at),
				base_color: [0.0, 0.0, 0.0, 1.0],
				emissive,
				emissive_intensity: intensity * NITS,
				..MaterialData::default()
			};
			let path = ZPath::new(&format!("Assets://Materials/lamp{at}.zenithmaterial")).expect("a path");
			let text = material.to_text().expect("the text");
			project.write(&path, text.as_bytes()).expect("write a material");
		}
	})?;
	edit_graph(&mut scene, |desc| set_param(desc, SKY, "intensity", 0.0));
	Some(scene)
}

/// A lens that blurs what is far away by `radius` pixels, with an aperture of
/// `blades`.
fn open_wide(scene: &mut Scene, radius: f64, blades: i32) {
	edit_graph(scene, |desc| {
		set_param(desc, DEPTH_OF_FIELD, "enabled", true);
		set_param(desc, DEPTH_OF_FIELD, "focus_distance", 1.9);
		set_param(desc, DEPTH_OF_FIELD, "f_stop", 1.4);
		set_param(desc, DEPTH_OF_FIELD, "focal_length", 135.0);
		set_param(desc, DEPTH_OF_FIELD, "max_radius", radius);
		set_param(desc, DEPTH_OF_FIELD, "quality", "high");
		set_param(desc, DEPTH_OF_FIELD, "blades", blades);
	});
	scene.render_frames(6);
}

#[test]
fn a_lamp_as_small_as_a_pixel_stays_in_front_of_the_sky() {
	let Some(mut scene) = night(&[[1.0; 3]], 60.0) else {
		return;
	};
	#[allow(clippy::cast_possible_truncation)] // 256
	let side = SIDE as u32;
	scene.resize((side, side));
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.spawn_box_of(lamp(0), DVec3::new(0.0, 0.0, -16.0), DVec3::splat(0.15));
	// The lens blurs the lamp by 24 pixels and the sky behind it by 26: up to
	// 24 they are the same.
	let lit = [24.0, 40.0].map(|radius| {
		open_wide(&mut scene, radius, 0);
		scene.image().iter().filter(|p| p[0] > 3).count()
	});
	assert!(lit[0] > 1500, "the lamp is a disc: {lit:?}");
	assert!(lit[1] >= lit[0], "and it is with a wider blur of the sky: {lit:?}");
}

#[test]
fn the_blades_of_the_aperture_are_seen_in_a_lamp() {
	let Some(mut scene) = night(&[[1.0; 3]], 60.0) else {
		return;
	};
	#[allow(clippy::cast_possible_truncation)] // 256
	let side = SIDE as u32;
	scene.resize((side, side));
	edit_graph(&mut scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	scene.spawn_box_of(lamp(0), DVec3::new(0.0, 0.0, -16.0), DVec3::splat(0.15));
	let [circle, hexagon] = [0, 6].map(|blades| {
		open_wide(&mut scene, 40.0, blades);
		corners_to_sides(&scene.image(), side, (127.5, 127.5))
	});
	println!("circle {circle}, hexagon {hexagon}");
	assert!((0.97..1.03).contains(&circle), "a circle has no corners: {circle}");
	assert!(hexagon > 1.07, "six blades have six corners: {hexagon}");
}

#[test]
#[ignore = "writes a street at night with a round aperture and one of six blades to target/tmp"]
fn write_aperture_pictures() {
	let colors = [
		[1.0, 0.55, 0.2],
		[1.0, 0.8, 0.5],
		[0.3, 0.6, 1.0],
		[1.0, 0.15, 0.1],
		[0.3, 1.0, 0.45],
	];
	let Some(mut scene) = night(&colors, 60.0) else {
		return;
	};
	let size = (960, 540);
	scene.resize(size);
	scene.spawn_box(DVec3::new(0.0, -0.75, -10.0), DVec3::new(30.0, 0.4, 30.0));
	// What is in focus, with a light of its own.
	scene.spawn_box(DVec3::new(-0.35, -0.15, 1.8), DVec3::splat(0.4));
	let light = PointLight {
		color: [1.0, 0.85, 0.7],
		intensity: 6.0 * NITS,
		unit: LampUnit::Candela,
		range: 6.0,
		..PointLight::default()
	};
	let transform = Transform {
		position: DVec3::new(0.9, 1.2, 3.4),
		..Transform::default()
	};
	scene.world.world_mut().spawn((light, transform));
	for i in 0..22_u32 {
		let along = f64::from(i);
		let at = DVec3::new(
			along.mul_add(1.05, -11.0),
			f64::from(i * 7 % 5).mul_add(0.9, 0.6),
			f64::from(i * 3 % 4).mul_add(-1.5, -12.0),
		);
		scene.spawn_box_of(lamp(i as usize % colors.len()), at, DVec3::splat(0.12));
	}
	let pictures = [0, 6].map(|blades| {
		open_wide(&mut scene, 36.0, blades);
		scene.image()
	});
	write_sheet("aperture", size, &pictures);
}

#[test]
#[ignore = "writes pictures of the depth of field to target/tmp"]
fn write_depth_of_field_pictures() {
	let mut pictures = Vec::new();
	for (distance, blades) in [(None, 0), (Some(1.9), 0), (Some(6.0), 0), (Some(1.9), 6)] {
		let Some(mut scene) = Scene::new() else {
			return;
		};
		scene.resize((512, 384));
		scene.spawn_box(DVec3::new(0.0, -0.6, -20.0), DVec3::new(60.0, 0.4, 60.0));
		for i in 0..7_i32 {
			let i = f64::from(i);
			let at = DVec3::new(i.mul_add(0.9, -1.1), 0.0, i.mul_add(-1.9, 2.0));
			scene.spawn_box(at, DVec3::splat(0.4));
		}
		// Small lamps far behind.
		for i in 0..9_i32 {
			let side = f64::from(i);
			let at = DVec3::new(side.mul_add(2.4, -11.0), 1.5 + f64::from(i * 5 % 4), -16.0);
			scene.spawn_box(at, DVec3::splat(0.1));
			let light = PointLight {
				color: [1.0, 0.03_f32.mul_add(f64_to_f32(side), 0.7), 0.4],
				intensity: 60.0 * NITS,
				unit: LampUnit::Candela,
				range: 3.0,
				..PointLight::default()
			};
			let transform = Transform {
				position: at + DVec3::new(0.0, 0.0, 0.3),
				..Transform::default()
			};
			scene.world.world_mut().spawn((light, transform));
		}
		scene.look(DVec3::new(-0.6, 0.7, 4.0), -0.2, -0.12);
		edit_graph(&mut scene, |desc| {
			set_param(desc, NodeId(9), "intensity", 0.15);
			if let Some(distance) = distance {
				set_param(desc, DEPTH_OF_FIELD, "enabled", true);
				set_param(desc, DEPTH_OF_FIELD, "focus_distance", distance);
				set_param(desc, DEPTH_OF_FIELD, "f_stop", 1.4);
				set_param(desc, DEPTH_OF_FIELD, "focal_length", 85.0);
				set_param(desc, DEPTH_OF_FIELD, "blades", blades);
				set_param(desc, DEPTH_OF_FIELD, "quality", "high");
			}
		});
		scene.render_frames(6);
		pictures.push(scene.image());
	}
	write_sheet("depth_of_field", (512, 384), &pictures);
}

#[allow(clippy::cast_possible_truncation)] // a small number
const fn f64_to_f32(value: f64) -> f32 {
	value as f32
}

#[test]
#[ignore = "measures the depth of field with a round aperture and one of six blades"]
fn how_long_the_blades_take() {
	let Some(mut scene) = night(&[[1.0; 3]], 60.0) else {
		return;
	};
	scene.resize((1920, 1080));
	scene.spawn_box(DVec3::new(0.0, -0.75, -10.0), DVec3::new(30.0, 0.4, 30.0));
	let timings = GpuTimings::default();
	scene.world.world_mut().insert_resource(timings.clone());
	for quality in ["medium", "high"] {
		for blades in [0, 6] {
			open_wide(&mut scene, 24.0, blades);
			edit_graph(&mut scene, |desc| set_param(desc, DEPTH_OF_FIELD, "quality", quality));
			scene.render_frames(4);
			// The best of a few rounds: other programs use the GPU too.
			let mut best = f64::MAX;
			for _ in 0..5 {
				scene.wait_for_gpu();
				timings.reset();
				for _ in 0..20 {
					scene.render_frames(1);
					scene.wait_for_gpu();
				}
				let nodes = timings.averages();
				let blur = nodes
					.iter()
					.filter(|(label, _)| label.to_lowercase().contains("depth of field"));
				best = best.min(blur.map(|(_, millis)| millis).sum());
			}
			println!("{quality}, {blades} blades: {best:.2} ms");
		}
	}
}
