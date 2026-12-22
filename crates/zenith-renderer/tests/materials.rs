//! How surfaces look: the standard material on spheres and on models with flat
//! faces.

// A test fails by panicking.
#![allow(
	clippy::expect_used,
	clippy::panic,
	clippy::cast_precision_loss,
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::suboptimal_flops,
	clippy::unnecessary_wraps,
	clippy::wrong_self_convention,
	clippy::tuple_array_conversions
)]

mod common;

use std::{collections::HashMap, fmt::Write, path::Path};

use bevy_ecs::change_detection::Mut;
use common::{SIZE, Scene, edit_graph, set_param, write_sheet};
use glam::{DVec3, Quat, Vec3};
use zenith_components::Transform;
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	assets::{
		AssetId, AssetRegistry,
		import::image::TextureUsage,
		json::MaterialData,
		ops::{import_model, import_texture},
	},
	components::{DirectionalLight, Model, PointLight, Projection},
	extract::{ExtraViews, ExtractedView},
	graph::{NodeId, SlotRef},
	timing::GpuTimings,
};

type Image = Vec<[u8; 4]>;

/// A sphere of radius 0.5 as an `.obj`: `around` by `down` squares, with the
/// normals of the sphere, or with those of the faces.
fn sphere(around: u32, down: u32, flat: bool) -> String {
	let mut text = String::from("o sphere\n");
	let at = |i: u32, j: u32| {
		let (a, b) = (
			f64::from(i) / f64::from(around) * std::f64::consts::TAU,
			f64::from(j) / f64::from(down) * std::f64::consts::PI,
		);
		DVec3::new(b.sin() * a.sin(), b.cos(), b.sin() * a.cos())
	};
	for j in 0..=down {
		for i in 0..=around {
			let n = at(i, j);
			let p = n * 0.5;
			writeln!(text, "v {} {} {}", p.x, p.y, p.z).expect("write");
			let (u, v) = (f64::from(i) / f64::from(around), 1.0 - f64::from(j) / f64::from(down));
			writeln!(text, "vt {u} {v}").expect("write");
			if !flat {
				writeln!(text, "vn {} {} {}", n.x, n.y, n.z).expect("write");
			}
		}
	}
	let mut faces = 0;
	for j in 0..down {
		for i in 0..around {
			let corner = |i: u32, j: u32| j * (around + 1) + i + 1;
			let square = [corner(i, j), corner(i, j + 1), corner(i + 1, j + 1), corner(i + 1, j)];
			if flat {
				let n = (at(i, j) + at(i, j + 1) + at(i + 1, j + 1) + at(i + 1, j)).normalize();
				writeln!(text, "vn {} {} {}", n.x, n.y, n.z).expect("write");
				faces += 1;
			}
			// The squares at the poles are triangles.
			let mut line = String::from("f");
			for (k, v) in square.into_iter().enumerate() {
				if (j == 0 && k == 3) || (j + 1 == down && k == 2) {
					continue;
				}
				let n = if flat { faces } else { v };
				write!(line, " {v}/{v}/{n}").expect("write");
			}
			writeln!(text, "{line}").expect("write");
		}
	}
	text
}

/// Imports the `.obj` `text` as the model `name`.
fn import_obj(project: &Project, registry: &mut AssetRegistry, sources: &Path, name: &str, text: &str) -> AssetId {
	let file = sources.join(format!("{name}.obj"));
	std::fs::write(&file, text).expect("write the source");
	let folder = ZPath::new("Assets://Models").expect("a folder");
	let made = import_model(project, registry, &file, &folder).expect("import it");
	made.last().expect("the model").id
}

/// The id of the material number `at` of a scene.
fn material_id(at: usize) -> AssetId {
	let mut bytes = [0xaa; 16];
	bytes[0] = u8::try_from(at).expect("a few materials");
	AssetId::from_bytes(bytes)
}

/// The assets of a scene being made.
struct Assets<'a> {
	project: &'a Project,
	registry: &'a mut AssetRegistry,
	sources: &'a Path,
}

impl Assets<'_> {
	/// A texture of `size` by `size` pixels.
	fn texture(
		&mut self,
		name: &str,
		size: u32,
		usage: TextureUsage,
		pixel: impl Fn(u32, u32) -> [u8; 4],
	) -> Option<AssetId> {
		let file = self.sources.join(format!("{name}.png"));
		let picture = image::RgbaImage::from_fn(size, size, |x, y| image::Rgba(pixel(x, y)));
		picture.save(&file).expect("write the picture");
		let folder = ZPath::new("Assets://Textures").expect("a folder");
		let made = import_texture(self.project, self.registry, &file, &folder, Some(usage)).expect("import it");
		Some(made.id)
	}

	/// A texture of one color.
	fn color(&mut self, name: &str, usage: TextureUsage, color: [u8; 4]) -> Option<AssetId> {
		self.texture(name, 4, usage, |_, _| color)
	}
}

/// A scene with a round and a flat sphere and `materials`.
struct Spheres {
	scene: Scene,
	round: AssetId,
	flat: AssetId,
}

impl Spheres {
	fn new(materials: &[MaterialData]) -> Option<Self> {
		Self::with(|_| materials.to_vec())
	}

	/// The same with the materials that `make` returns: it can import textures
	/// for them.
	fn with(make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>) -> Option<Self> {
		let (mut round, mut flat) = (None, None);
		let scene = Scene::with_own_assets(|project, registry, sources| {
			let materials = make(&mut Assets {
				project,
				registry,
				sources,
			});
			round = Some(import_obj(project, registry, sources, "round", &sphere(64, 32, false)));
			flat = Some(import_obj(project, registry, sources, "flat", &sphere(9, 6, true)));
			for (at, material) in materials.iter().enumerate() {
				let material = MaterialData {
					uuid: material_id(at),
					..material.clone()
				};
				let path = ZPath::new(&format!("Assets://Materials/m{at}.zenithmaterial")).expect("a path");
				let text = material.to_text().expect("the text");
				project.write(&path, text.as_bytes()).expect("write a material");
			}
		})?;
		Some(Self {
			scene,
			round: round?,
			flat: flat?,
		})
	}

	fn spawn(&mut self, mesh: AssetId, material: usize, position: DVec3, scale: f64) {
		let model = Model {
			mesh,
			material: material_id(material),
		};
		let transform = Transform {
			position,
			scale: DVec3::splat(scale),
			..Transform::default()
		};
		self.scene.world.world_mut().spawn((model, transform));
	}

	/// The sun, shining along `direction`.
	fn sun(&mut self, direction: Vec3, illuminance: f32) {
		let light = DirectionalLight {
			illuminance,
			..DirectionalLight::default()
		};
		let transform = Transform {
			orientation: Quat::from_rotation_arc(Vec3::NEG_Z, direction.normalize()),
			..Transform::default()
		};
		self.scene.world.world_mut().spawn((light, transform));
	}

	/// The view from `distance` away on the z axis, through a long lens.
	fn through_a_long_lens(&mut self, distance: f64, fov_y: f32) {
		self.scene.look(DVec3::new(0.0, 0.0, distance), 0.0, 0.0);
		self.view().projection = Projection::Perspective {
			fov_y,
			near: 0.1,
			far: 1000.0,
		};
	}

	fn view(&mut self) -> Mut<'_, ExtractedView> {
		let extra = self.scene.world.world_mut().resource_mut::<ExtraViews>();
		extra.map_unchanged(|extra| &mut extra.0[0])
	}

	/// The picture as it is, without the curve that makes it look good.
	fn as_it_is(&mut self) {
		edit_graph(&mut self.scene, |desc| set_param(desc, TONEMAP, "operator", "none"));
	}

	fn image(&mut self, size: (u32, u32), frames: usize) -> Image {
		self.scene.resize(size);
		self.scene.render_frames(frames);
		self.scene.image()
	}
}

/// The name of a picture: `ZENITH_PICTURES=before` keeps those of an older
/// version beside the new ones.
fn picture_name(name: &str) -> String {
	let set = std::env::var("ZENITH_PICTURES").unwrap_or_else(|_| "after".into());
	format!("material_{name}_{set}")
}

/// `count` materials with a roughness from 0 to 1, dielectric or metal.
fn by_roughness(count: u8, base_color: [f32; 4], metallic: f32) -> impl Iterator<Item = MaterialData> {
	(0..count).map(move |i| MaterialData {
		base_color,
		metallic,
		roughness: f32::from(i) / f32::from(count - 1),
		..MaterialData::default()
	})
}

/// A node of the built-in graph.
const TONEMAP: NodeId = NodeId(4);

/// One sphere of each of `materials` side by side, lit by the sun and the sky,
/// each picture 64 pixels wide.
fn pictures_of(make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>, flat: bool) -> Option<Vec<Image>> {
	let mut count = 0;
	let mut spheres = Spheres::with(|assets| {
		let materials = make(assets);
		count = materials.len();
		materials
	})?;
	let mesh = if flat { spheres.flat } else { spheres.round };
	for at in 0..count {
		spheres.spawn(mesh, at, DVec3::new(at as f64 * 10.0, 0.0, 0.0), 1.0);
	}
	spheres.sun(Vec3::new(-0.5, -0.7, -0.6), 2.0);
	spheres.through_a_long_lens(6.0, 0.18);
	spheres.as_it_is();
	let pictures = (0..count).map(|at| {
		spheres.view().position.x = at as f64 * 10.0;
		spheres.image((SIZE, SIZE), if at == 0 { 12 } else { 3 })
	});
	Some(pictures.collect())
}

/// How many of the 256 steps the most different pixels are apart.
fn apart(a: &Image, b: &Image) -> u8 {
	let steps = a.iter().zip(b).flat_map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])));
	steps.max().unwrap_or(0)
}

fn matte() -> MaterialData {
	MaterialData {
		roughness: 1.0,
		specular: 0.0,
		..MaterialData::default()
	}
}

#[test]
fn a_flat_model_stays_flat() {
	let [flat, round] = [true, false].map(|flat| {
		let picture = pictures_of(|_| vec![matte()], flat)?.remove(0);
		// The colors of the middle of the sphere, the most frequent first.
		let mut colors: HashMap<[u8; 4], usize> = HashMap::new();
		for y in 12..52 {
			for x in 12..52 {
				*colors.entry(picture[y * SIZE as usize + x]).or_default() += 1;
			}
		}
		let mut counts: Vec<usize> = colors.into_values().collect();
		counts.sort_unstable_by(|a, b| b.cmp(a));
		Some(counts)
	});
	let (Some(flat), Some(round)) = (flat, round) else {
		return;
	};
	// A face has one color. The pixels of the edges between them are mixed.
	let most = |counts: &[usize]| counts.iter().take(20).sum::<usize>();
	assert!(most(&flat) > 1100, "{} of 1600 pixels: {flat:?}", most(&flat));
	assert!(most(&round) < 800, "and a round one has many: {round:?}");
}

#[test]
fn a_surface_gives_back_all_the_light_it_gets() {
	// In light that is the same from all sides, a white thing that swallows
	// nothing is not to be seen, whatever its roughness.
	let mut sky = None;
	let white = |metallic| by_roughness(5, [1.0; 4], metallic);
	let Some(mut spheres) = Spheres::with(|assets| {
		sky = assets.color("sky", TextureUsage::Hdr, [255; 4]);
		white(1.0).chain(white(0.0)).collect()
	}) else {
		return;
	};
	for at in 0..10_usize {
		spheres.spawn(spheres.round, at, DVec3::new(at as f64 * 10.0, 0.0, 0.0), 1.0);
	}
	spheres.through_a_long_lens(6.0, 0.18);
	spheres.as_it_is();
	spheres.view().environment = sky.map(|sky| (sky, 0.5));
	for at in 0..10_usize {
		spheres.view().position.x = at as f64 * 10.0;
		let picture = spheres.image((SIZE, SIZE), if at == 0 { 12 } else { 3 });
		let background = f32::from(picture[0][1]);
		for x in [32, 24, 14, 8] {
			let found = f32::from(picture[32 * SIZE as usize + x][1]) / background;
			assert!(
				(0.94..1.05).contains(&found),
				"material {at}, column {x}: {found} of the light"
			);
		}
	}
}

#[test]
fn a_bump_does_not_mirror_what_is_under_the_surface() {
	let square = "v -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 0 1\n\
	              f 1/1/1 2/2/1 3/3/1 4/4/1\n";
	let (mut mesh, mut sky) = (None, None);
	let Some(mut spheres) = Spheres::with(|assets| {
		mesh = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			square,
		));
		sky = assets.color("sky", TextureUsage::Hdr, [255; 4]);
		// Seen from the front, a normal turned by 25 degrees mirrors the sky at
		// 50, one turned by 60 what is behind the square.
		let turned = [25.0_f32, 60.0].map(|angle| {
			let (x, z) = angle.to_radians().sin_cos();
			let [x, z] = [x, z].map(|n| (n * 127.5 + 127.5).round() as u8);
			assets.color(&format!("normal{angle}"), TextureUsage::Normal, [x, 128, z, 255])
		});
		turned
			.map(|normal_texture| MaterialData {
				metallic: 1.0,
				roughness: 0.0,
				normal_texture,
				..MaterialData::default()
			})
			.to_vec()
	}) else {
		return;
	};
	for at in 0..2_usize {
		spheres.spawn(
			mesh.expect("the square"),
			at,
			DVec3::new(at as f64 * 10.0, 0.0, 0.0),
			1.0,
		);
	}
	spheres.as_it_is();
	spheres.view().environment = sky.map(|sky| (sky, 0.5));
	let mut seen = [0, 1].map(|at| {
		spheres.view().position.x = f64::from(at) * 10.0;
		linear(spheres.image((SIZE, SIZE), 12)[32 * SIZE as usize + 32][1])
	});
	seen = seen.map(|light| light / 0.5);
	assert!((seen[0] - 1.0).abs() < 0.05, "all of the sky: {seen:?}");
	// It goes 30 degrees under the surface: half of a half.
	assert!((seen[1] - 0.25).abs() < 0.05, "a quarter: {seen:?}");
}

/// The light of a channel of a pixel.
fn linear(value: u8) -> f32 {
	let value = f32::from(value) / 255.0;
	if value <= 0.04045 {
		value / 12.92
	} else {
		((value + 0.055) / 1.055).powf(2.4)
	}
}

#[test]
fn a_map_is_multiplied_with_the_number_of_the_material() {
	let Some(pictures) = pictures_of(
		|assets| {
			let half_and_metal = [0, 128, 255, 255];
			let orm = assets.color("orm", TextureUsage::Data, half_and_metal);
			// Imported as the wrong kind: the slot says how it is read.
			let wrong = assets.color("wrong", TextureUsage::Color, half_and_metal);
			let plain = MaterialData {
				roughness: 0.8 * 128.0 / 255.0,
				metallic: 0.9,
				..MaterialData::default()
			};
			let with = |orm_texture| MaterialData {
				roughness: 0.8,
				occlusion_strength: 0.0,
				orm_texture,
				..plain.clone()
			};
			let dark = MaterialData {
				occlusion_strength: 1.0,
				..with(orm)
			};
			vec![plain.clone(), with(orm), with(wrong), dark]
		},
		false,
	) else {
		return;
	};
	assert!(apart(&pictures[0], &pictures[1]) <= 1);
	assert!(apart(&pictures[0], &pictures[2]) <= 1);
	assert!(apart(&pictures[0], &pictures[3]) > 20, "the red hides the sky");
}

#[test]
fn a_surface_that_gives_off_light_is_seen_in_the_dark() {
	let Some(pictures) = pictures_of(
		|assets| {
			let half = assets.color("half", TextureUsage::Color, [188, 188, 188, 255]);
			let lamp = MaterialData {
				base_color: [0.0, 0.0, 0.0, 1.0],
				specular: 0.0,
				emissive: [0.25, 0.5, 0.0],
				..MaterialData::default()
			};
			let brighter = MaterialData {
				emissive_intensity: 2.0,
				emissive_texture: half,
				..lamp.clone()
			};
			vec![lamp, brighter]
		},
		false,
	) else {
		return;
	};
	let center = pictures[0][32 * SIZE as usize + 32];
	for (found, expected) in center.into_iter().zip([137_u8, 188, 0]) {
		assert!(found.abs_diff(expected) <= 2, "{center:?}");
	}
	assert!(
		apart(&pictures[0], &pictures[1]) <= 2,
		"twice as strong, half as bright a texture"
	);
}

#[test]
fn the_back_of_a_thin_thing_is_lit_from_its_own_side() {
	// A square that faces away from the camera, and a light behind the camera.
	let square = "v -1 -1 0\nv -1 1 0\nv 1 1 0\nv 1 -1 0\nvn 0 0 -1\nf 1//1 2//1 3//1 4//1\n";
	let mut mesh = None;
	let Some(mut spheres) = Spheres::with(|assets| {
		mesh = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			square,
		));
		vec![MaterialData {
			double_sided: true,
			..matte()
		}]
	}) else {
		return;
	};
	spheres.spawn(mesh.expect("the square"), 0, DVec3::ZERO, 1.0);
	spheres.as_it_is();
	let dark = spheres.image((SIZE, SIZE), 12)[32 * SIZE as usize + 32][0];
	spheres.sun(Vec3::NEG_Z, 2.0);
	let lit = spheres.image((SIZE, SIZE), 3)[32 * SIZE as usize + 32][0];
	assert!(lit > dark + 40, "{lit} with the light, {dark} without");
}

const GOLD: [f32; 4] = [1.0, 0.77, 0.34, 1.0];
const RED: [f32; 4] = [0.6, 0.05, 0.04, 1.0];

#[test]
#[ignore = "writes pictures of rows of spheres to target/tmp"]
fn write_sphere_pictures() {
	const COUNT: u8 = 7;
	let materials: Vec<_> = by_roughness(COUNT, RED, 0.0)
		.chain(by_roughness(COUNT, GOLD, 1.0))
		.collect();
	let mut pictures = Vec::new();
	for flat in [false, true] {
		let Some(mut spheres) = Spheres::new(&materials) else {
			return;
		};
		let mesh = if flat { spheres.flat } else { spheres.round };
		for i in 0..COUNT {
			for (row, y) in [(0, 0.55), (1, -0.55)] {
				let x = (f64::from(i) - f64::from(COUNT - 1) / 2.0) * 1.1;
				spheres.spawn(mesh, usize::from(row * COUNT + i), DVec3::new(x, y, 0.0), 1.0);
			}
		}
		spheres.sun(Vec3::new(-0.5, -0.7, -0.6), 3.0);
		spheres.through_a_long_lens(12.0, 0.24);
		pictures.push(spheres.image((1024, 384), 30));
	}
	write_sheet(&picture_name("spheres"), (1024, 384), &pictures);
}

#[test]
#[ignore = "writes a picture of a wall of bricks to target/tmp"]
fn write_brick_pictures() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	let size = (768, 512);
	scene.resize(size);
	scene.spawn_box(DVec3::new(0.0, -1.0, 0.0), DVec3::new(8.0, 1.0, 8.0));
	for x in -2..=2 {
		for y in 0..2 {
			scene.spawn_cube(DVec3::new(f64::from(x), f64::from(y), -1.0));
		}
	}
	scene.spawn_cube(DVec3::new(0.8, 0.0, 0.6));
	let sun = Transform {
		orientation: Quat::from_rotation_arc(Vec3::NEG_Z, Vec3::new(-0.8, -0.5, -0.35).normalize()),
		..Transform::default()
	};
	let light = DirectionalLight {
		shadows: true,
		..DirectionalLight::default()
	};
	scene.world.world_mut().spawn((light, sun));
	scene.look(DVec3::new(-1.0, 1.0, 3.2), -0.25, -0.2);
	scene.render_frames(30);
	write_sheet(&picture_name("bricks"), size, &[scene.image()]);
}

/// Without and with `zenith.ao` before the light.
#[test]
#[ignore = "writes a picture of the ambient occlusion to target/tmp"]
fn write_occlusion_pictures() {
	let size = (640, 448);
	let metal = MaterialData {
		roughness: 0.35,
		metallic: 1.0,
		base_color: [0.9, 0.9, 0.9, 1.0],
		..MaterialData::default()
	};
	let Some(mut spheres) = Spheres::new(&[matte(), metal]) else {
		return;
	};
	let cube = spheres.scene.cube;
	let floor = Model {
		mesh: cube,
		material: material_id(0),
	};
	let place = Transform {
		position: DVec3::new(0.0, -0.5, 0.0),
		scale: DVec3::new(40.0, 1.0, 40.0),
		..Transform::default()
	};
	spheres.scene.world.world_mut().spawn((floor, place));
	for x in 0..5_i32 {
		for z in 0..2_i32 {
			let place = DVec3::new(f64::from(x) - 2.0, 0.5, f64::from(-z));
			let mesh = if (x + z) % 2 == 0 { cube } else { spheres.round };
			spheres.spawn(mesh, ((x + z) % 2) as usize, place, 1.0);
		}
	}
	spheres.scene.look(DVec3::new(0.6, 1.5, 3.2), 0.12, -0.3);
	let mut pictures = vec![spheres.image(size, 20)];
	edit_graph(&mut spheres.scene, |desc| {
		let ao = desc.add_node("zenith.ao", [0.0, 0.0]);
		for slot in ["normal", "depth"] {
			desc.connect(SlotRef::new(NodeId(16), slot), SlotRef::new(ao, slot));
		}
		desc.connect(SlotRef::new(ao, "ao"), SlotRef::new(NodeId(3), "ao"));
	});
	pictures.push(spheres.image(size, 6));
	write_sheet(&picture_name("occlusion"), size, &pictures);
}

/// `cargo test --release -p zenith-renderer --test materials -- --ignored
/// --nocapture how_long`
#[test]
#[ignore = "a measurement, not a check: the times depend on the machine"]
fn how_long_the_materials_take() {
	let materials: Vec<_> = by_roughness(8, RED, 0.0).chain(by_roughness(8, GOLD, 1.0)).collect();
	measure("sun and sky", &materials, 0);
	measure("sun, sky, lamps", &materials, 24);
}

/// The time of the GPU of a view full of spheres of `materials`, under a sun
/// and `lamps`.
fn measure(title: &str, materials: &[MaterialData], lamps: i32) {
	let Some(mut spheres) = Spheres::new(materials) else {
		return;
	};
	let mesh = spheres.round;
	let mut at = 0;
	for y in -5..=5_i32 {
		for x in -9..=9_i32 {
			let place = DVec3::new(f64::from(x) * 0.6, f64::from(y) * 0.6, 0.0);
			spheres.spawn(mesh, at % materials.len(), place, 0.9);
			at += 1;
		}
	}
	for i in 0..lamps {
		let light = PointLight {
			intensity: 4.0,
			range: 4.0,
			..PointLight::default()
		};
		let transform = Transform {
			position: DVec3::new(f64::from(i % 6) * 2.0 - 5.0, f64::from(i / 6) * 1.8 - 2.7, 1.2),
			..Transform::default()
		};
		spheres.scene.world.world_mut().spawn((light, transform));
	}
	spheres.sun(Vec3::new(-0.5, -0.7, -0.6), 3.0);
	spheres.scene.resize((1920, 1080));
	spheres.scene.render_frames(60);
	let timings = GpuTimings::default();
	spheres.scene.world.world_mut().insert_resource(timings.clone());
	// The best of a few rounds: other programs use the GPU too.
	let mut best: Option<(f64, f64)> = None;
	for _ in 0..8 {
		spheres.scene.wait_for_gpu();
		timings.reset();
		for _ in 0..25 {
			spheres.scene.render_frames(1);
			spheres.scene.wait_for_gpu();
		}
		let nodes = timings.averages();
		if nodes.is_empty() {
			eprintln!("{title}: the adapter has no timestamp queries");
			return;
		}
		if std::env::var_os("ZENITH_NODES").is_some() {
			eprintln!("{nodes:?}");
		}
		let total: f64 = nodes.iter().map(|(_, millis)| millis).sum();
		let opaque: f64 = nodes
			.iter()
			.filter(|(label, _)| label.starts_with("Opaque"))
			.map(|(_, millis)| millis)
			.sum();
		best = Some(best.map_or((opaque, total), |best| (opaque.min(best.0), total.min(best.1))));
	}
	if let Some((opaque, total)) = best {
		eprintln!("{title:>16}: opaque {opaque:.3} ms, frame {total:.3} ms (1920x1080)");
	}
}
