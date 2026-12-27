//! How surfaces look: the standard material on spheres and on models with flat
//! faces.

// A test fails by panicking.
#![allow(
	clippy::expect_used,
	clippy::panic,
	clippy::cast_precision_loss,
	clippy::many_single_char_names,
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
	RenderSettings,
	assets::{
		AssetId, AssetRegistry,
		import::image::{Filter, TextureUsage},
		json::{
			Anisotropy, BlendMode, ClearCoat, Cloth, Detail, Layer, MaterialData, Parallax, PlanarSpace, Transmission,
			Triplanar, UvTransform, VertexColors,
		},
		ops::{import_model, import_texture, set_texture_settings, texture_settings},
	},
	components::{DirectionalLight, LampUnit, Model, PointLight, Projection},
	extract::{ExtraViews, ExtractedView},
	graph::{GraphDesc, NodeId, SlotRef},
	timing::GpuTimings,
	units::NITS,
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
			illuminance: illuminance * NITS,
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

/// The pictures are the same but for `most` of 255. If not, it says where and
/// in how many pixels: a few pixels, a whole thing and the whole picture have
/// other causes.
fn assert_alike(a: &Image, b: &Image, most: u8, what: &str) {
	let off = |a: &[u8; 4], b: &[u8; 4]| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
	let (mut count, mut worst) = (0, (0, 0));
	for (at, (a, b)) in a.iter().zip(b).enumerate() {
		let off = off(a, b);
		count += usize::from(off > most);
		worst = worst.max((off, at));
	}
	let (off, at) = worst;
	assert!(
		off <= most,
		"{what}: {off} apart, not {most}, in {count} pixels of {}; the most at {at}: {:?} and {:?}",
		a.len(),
		a[at],
		b[at]
	);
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
	let varnished = white(0.0).map(|data| MaterialData {
		clear_coat: Some(ClearCoat {
			roughness: 1.0 - data.roughness,
			..ClearCoat::default()
		}),
		..data
	});
	let woolly = white(0.0).map(|data| MaterialData {
		cloth: Some(Cloth {
			color: [1.0; 3],
			roughness: data.roughness,
		}),
		..data
	});
	let glazed = white(0.0).map(|data| MaterialData {
		clear_coat: Some(ClearCoat {
			strength: 0.5,
			..ClearCoat::default()
		}),
		transmission: Some(Transmission {
			strength: 0.8,
			thickness: 0.3,
			..Transmission::default()
		}),
		..data
	});
	let everything = white(1.0).map(|data| MaterialData {
		clear_coat: Some(ClearCoat::default()),
		anisotropy: Some(Anisotropy::default()),
		cloth: Some(Cloth::default()),
		..data
	});
	let Some(mut spheres) = Spheres::with(|assets| {
		sky = assets.color("sky", TextureUsage::Hdr, [255; 4]);
		white(1.0)
			.chain(white(0.0))
			.chain(varnished)
			.chain(woolly)
			.chain(everything)
			.chain(glazed)
			.collect()
	}) else {
		return;
	};
	for at in 0..30_usize {
		spheres.spawn(spheres.round, at, DVec3::new(at as f64 * 10.0, 0.0, 0.0), 1.0);
	}
	spheres.through_a_long_lens(6.0, 0.18);
	spheres.as_it_is();
	spheres.view().environment = sky.map(|sky| (sky, 0.5));
	for at in 0..30_usize {
		spheres.view().position.x = at as f64 * 10.0;
		let picture = spheres.image((SIZE, SIZE), if at == 0 { 50 } else { 3 });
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

/// Pictures of a sphere of each of the materials in the dark, with a lamp of
/// this strength behind the camera.
fn lit_from_the_camera(
	illuminance: f32,
	make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>,
) -> Option<Vec<Image>> {
	let (mut sky, mut count) = (None, 0);
	let mut spheres = Spheres::with(|assets| {
		sky = assets.color("sky", TextureUsage::Hdr, [255; 4]);
		let materials = make(assets);
		count = materials.len();
		materials
	})?;
	for at in 0..count {
		spheres.spawn(spheres.round, at, DVec3::new(at as f64 * 10.0, 0.0, 0.0), 1.0);
	}
	spheres.sun(Vec3::NEG_Z, illuminance);
	spheres.through_a_long_lens(6.0, 0.18);
	spheres.as_it_is();
	spheres.view().environment = sky.map(|sky| (sky, 0.0));
	let pictures = (0..count).map(|at| {
		spheres.view().position.x = at as f64 * 10.0;
		spheres.image((SIZE, SIZE), if at == 0 { 12 } else { 3 })
	});
	Some(pictures.collect())
}

#[test]
fn a_long_highlight_lies_the_way_it_is_told() {
	let brushed = |strength, rotation, triplanar: Option<PlanarSpace>| MaterialData {
		metallic: 1.0,
		roughness: 0.35,
		anisotropy: Some(Anisotropy { strength, rotation }),
		triplanar: triplanar.map(|space| Triplanar {
			space,
			..Triplanar::default()
		}),
		..MaterialData::default()
	};
	let Some(pictures) = lit_from_the_camera(0.5, |_| {
		vec![
			brushed(0.0, 0.0, None),
			brushed(0.7, 0.0, None),
			brushed(0.7, 90.0, None),
			brushed(0.7, 0.0, Some(PlanarSpace::World)),
			brushed(0.7, 90.0, Some(PlanarSpace::Object)),
			brushed(0.7, 45.0, None),
		]
	}) else {
		return;
	};
	// How far the light is from the middle to the side, up, and up to the
	// right.
	let spread = |picture: &Image| {
		let (mut all, mut side, mut up, mut slant) = (0.0, 0.0, 0.0, 0.0);
		for (at, pixel) in picture.iter().enumerate() {
			let x = (at % SIZE as usize) as f32 - 31.5;
			let y = 31.5 - (at / SIZE as usize) as f32;
			let light = linear(pixel[1]);
			all += light;
			side += light * x * x;
			up += light * y * y;
			slant += light * x * y;
		}
		[side, up, slant].map(|sum| sum / all)
	};
	let found: Vec<_> = pictures.iter().map(spread).collect();
	let ratio = |at: usize| found[at][0] / found[at][1];
	assert!((0.9..1.1).contains(&ratio(0)), "round without it: {found:?}");
	assert!(ratio(1) > 1.8, "long to the side: {found:?}");
	assert!(ratio(2) < 1.0 / 1.8, "long upwards: {found:?}");
	assert!(ratio(3) > 1.8 && ratio(4) < 1.0 / 1.8, "from the sides too: {found:?}");
	assert!(
		found[5][2] > 0.2 * found[5][0],
		"counter-clockwise is up to the right: {found:?}"
	);
}

#[test]
fn a_varnish_is_smooth_over_a_rough_and_bumpy_surface() {
	let Some(pictures) = lit_from_the_camera(0.5, |assets| {
		// It leans to the right and up.
		let normal_texture = assets.color("lean", TextureUsage::Normal, [190, 160, 230, 255]);
		let rough = MaterialData {
			base_color: [0.3, 0.02, 0.02, 1.0],
			roughness: 0.9,
			..MaterialData::default()
		};
		let clear_coat = Some(ClearCoat {
			roughness: 0.2,
			..ClearCoat::default()
		});
		let varnished = MaterialData {
			clear_coat,
			..rough.clone()
		};
		let bumpy = MaterialData {
			normal_texture,
			..varnished.clone()
		};
		vec![rough, varnished, bumpy]
	}) else {
		return;
	};
	// The green has the highlight, the red the paint too.
	let light = |picture: usize, x: usize| {
		let [red, green, ..] = pictures[picture][32 * SIZE as usize + x];
		[linear(red), linear(green)]
	};
	let [middle, side] = [32, 14];
	assert!(light(1, middle)[1] > light(0, middle)[1] + 0.1, "it shines");
	assert!(
		(light(2, middle)[1] - light(1, middle)[1]).abs() < 0.02,
		"the bumps under it do not move the shine"
	);
	let [with, without] = [1, 0].map(|at| light(at, side)[0]);
	assert!(
		(0.85..0.99).contains(&(with / without)),
		"less light gets to the paint: {with}, not {without}"
	);
}

#[test]
fn a_cloth_shines_at_its_edges() {
	let Some(pictures) = lit_from_the_camera(1.0, |_| {
		let black = MaterialData {
			base_color: [0.01, 0.01, 0.01, 1.0],
			..matte()
		};
		let velvet = MaterialData {
			cloth: Some(Cloth {
				color: [0.0, 0.8, 0.0],
				roughness: 0.4,
			}),
			..black.clone()
		};
		vec![black, velvet]
	}) else {
		return;
	};
	let light = |picture: usize, x: usize| linear(pictures[picture][32 * SIZE as usize + x][1]);
	// The sphere is 56 pixels wide.
	let [edge, middle] = [6, 32];
	assert!(light(0, edge) < light(0, middle), "a matte one is darker there");
	assert!(
		light(1, edge) > light(0, edge) + 0.05 && light(1, edge) > 3.0 * light(1, middle),
		"{} at the edge, {} in the middle",
		light(1, edge),
		light(1, middle)
	);
	assert!(
		pictures[1][32 * SIZE as usize + edge][0] <= pictures[0][32 * SIZE as usize + edge][0],
		"the shine has its own color"
	);
}

/// A node of the built-in graph.
const SCENE_COLOR: NodeId = NodeId(24);

/// Two squares that look along z: a red one, and a green one behind it that
/// comes later in the list.
const TWO_SIDES: &str = "v -1 -1 0 1 0 0\nv 1 -1 0 1 0 0\nv 1 1 0 1 0 0\nv -1 1 0 1 0 0\nv -1 -1 -0.5 0 1 0\n\
                         v 1 -1 -0.5 0 1 0\nv 1 1 -0.5 0 1 0\nv -1 1 -0.5 0 1 0\nvn 0 0 1\n\
                         f 1//1 2//1 3//1 4//1\nf 5//1 6//1 7//1 8//1\n";

/// Glass that mirrors nothing, so that only what comes through is seen.
fn clear() -> MaterialData {
	MaterialData {
		roughness: 0.0,
		specular: 0.0,
		transmission: Some(Transmission::default()),
		..MaterialData::default()
	}
}

/// A pane of glass, how it stands before the four colors.
struct Pane {
	material: MaterialData,
	/// Around y, in degrees.
	turn: f64,
	scale: f64,
	mesh: &'static str,
}

impl Pane {
	const fn of(material: MaterialData) -> Self {
		Self {
			material,
			turn: 0.0,
			scale: 1.0,
			mesh: SQUARE,
		}
	}
}

/// Four colors that shine in the dark, seen through each of the panes, and
/// first through nothing.
fn through(msaa: u32, panes: &[Pane], change: impl FnOnce(&mut GraphDesc)) -> Option<Vec<Image>> {
	let (mut sky, mut meshes) = (None, Vec::new());
	let mut spheres = Spheres::with(|assets| {
		sky = assets.color("sky", TextureUsage::Hdr, [255; 4]);
		let squares = std::iter::once(SQUARE).chain(panes.iter().map(|pane| pane.mesh));
		for (at, obj) in squares.enumerate() {
			meshes.push(import_obj(
				assets.project,
				assets.registry,
				assets.sources,
				&format!("square{at}"),
				obj,
			));
		}
		let wall = glow(four_colors(assets));
		std::iter::once(wall)
			.chain(panes.iter().map(|pane| pane.material.clone()))
			.collect()
	})?;
	spheres.scene.world.world_mut().insert_resource(RenderSettings {
		msaa,
		..RenderSettings::default()
	});
	let place = |at: usize| DVec3::new(at as f64 * 10.0, 0.0, 0.0);
	for at in 0..=panes.len() {
		spheres.spawn(meshes[0], 0, place(at), 1.0);
	}
	for (at, pane) in (1..).zip(panes) {
		let model = Model {
			mesh: meshes[at],
			material: material_id(at),
		};
		let transform = Transform {
			position: place(at) + DVec3::Z,
			orientation: Quat::from_rotation_y(pane.turn.to_radians() as f32),
			scale: DVec3::splat(pane.scale),
		};
		spheres.scene.world.world_mut().spawn((model, transform));
	}
	spheres.through_a_long_lens(20.0, 0.105);
	spheres.as_it_is();
	edit_graph(&mut spheres.scene, change);
	spheres.view().environment = sky.map(|sky| (sky, 0.0));
	let pictures = (0..=panes.len()).map(|at| {
		spheres.view().position.x = place(at).x;
		spheres.image((SIZE, SIZE), if at == 0 { 30 } else { 4 })
	});
	Some(pictures.collect())
}

/// The pixel at this place of a picture (0 to 1, from the top left).
fn at(picture: &Image, x: f32, y: f32) -> [u8; 4] {
	let side = SIZE as f32;
	picture[(y * side) as usize * SIZE as usize + (x * side) as usize]
}

#[test]
fn a_glass_shows_what_is_behind_it() {
	for msaa in [1, 4] {
		let glass = |change: fn(&mut MaterialData, &mut Transmission)| {
			let (mut data, mut glass) = (clear(), Transmission::default());
			change(&mut data, &mut glass);
			Pane::of(MaterialData {
				transmission: Some(glass),
				..data
			})
		};
		let panes = vec![
			glass(|_, _| {}),
			glass(|data, _| data.base_color = [1.0, 0.5, 0.0, 1.0]),
			glass(|_, glass| {
				glass.thickness = 0.5;
				glass.attenuation_distance = 0.25;
				glass.attenuation_color = [1.0, 0.5, 0.0];
			}),
			glass(|data, _| data.roughness = 0.5),
			glass(|_, glass| glass.strength = 0.25),
			glass(|data, _| {
				data.blend = BlendMode::Blend;
				data.base_color = [0.0, 0.0, 0.0, 0.5];
			}),
		];
		let Some(pictures) = through(msaa, &panes, |_| {}) else {
			return;
		};
		assert_eq!(letters(&pictures[0], QUARTERS), "rgbw", "the wall itself");
		assert_alike(&pictures[0], &pictures[1], 2, "clear: nothing is changed");
		let white = |of: usize| {
			let [r, g, b, _] = at(&pictures[of], 0.73, 0.73);
			[r, g, b].map(linear)
		};
		let near = |of: usize, wanted: [f32; 3]| {
			let found = white(of);
			let off = found.iter().zip(wanted).map(|(a, b)| (a - b).abs());
			assert!(
				off.fold(0.0, f32::max) < 0.02,
				"{msaa} samples, {of}: {found:?}, not {wanted:?}"
			);
		};
		near(2, [1.0, 0.5, 0.0]);
		near(3, [1.0, 0.25, 0.0]);
		near(5, [0.25; 3]);
		near(6, [0.5; 3]);
		// How many columns of the lower half it takes to go from blue to white.
		let border = |of: usize| {
			let row = &pictures[of][46 * SIZE as usize..][..SIZE as usize];
			row[8..56].iter().filter(|pixel| (13..242).contains(&pixel[0])).count()
		};
		assert!(border(1) <= 3, "clear glass is sharp: {}", border(1));
		assert!(border(4) >= 10, "rough glass is not: {}", border(4));
	}
}

#[test]
fn a_thick_glass_moves_what_is_behind_it() {
	let pane = |thickness, scale, ior| Pane {
		turn: 45.0,
		scale,
		..Pane::of(MaterialData {
			ior,
			transmission: Some(Transmission {
				thickness,
				..Transmission::default()
			}),
			..clear()
		})
	};
	let panes = vec![
		pane(0.0, 1.0, 1.5),
		pane(0.6, 1.0, 1.5),
		pane(0.3, 2.0, 1.5),
		pane(0.6, 1.0, 1.0),
	];
	let Some(pictures) = through(4, &panes, |_| {}) else {
		return;
	};
	// The column where blue ends and white begins.
	let border = |of: usize| {
		let row = &pictures[of][46 * SIZE as usize..][..SIZE as usize];
		(16..48).find(|&x| row[x][0] > 128).map_or(99.0, |x| x as f32)
	};
	// The ray goes in at 45 degrees and on at asin(sin(45) / 1.5) = 28.1: at
	// the back of 0.6 m it is 0.6 / cos(28.1) * sin(45 - 28.1) = 0.198 m to the
	// side, where the picture is 2 m high.
	let moved = 0.6 / 28.13_f32.to_radians().cos() * 16.87_f32.to_radians().sin() * SIZE as f32 / 2.0;
	// The glass bends the ray to its own normal, which points to the right and
	// at the eye: what is seen lies to the left, so the border is to the right.
	let found = [0, 1, 2, 3, 4].map(border);
	assert!(
		(found[1] - found[0]).abs() <= 1.0,
		"a thin one bends nothing: {found:?}"
	);
	assert!((found[2] - found[0] - moved).abs() <= 1.5, "{moved}: {found:?}");
	assert!((found[3] - found[2]).abs() <= 1.0, "it grows with the thing: {found:?}");
	assert!((found[4] - found[0]).abs() <= 1.0, "air bends nothing: {found:?}");
}

#[test]
fn of_a_glass_thing_the_near_side_is_seen() {
	for msaa in [1, 4] {
		let pane = Pane {
			mesh: TWO_SIDES,
			..Pane::of(MaterialData {
				vertex_colors: VertexColors::Multiply,
				..clear()
			})
		};
		let Some(pictures) = through(msaa, &[pane], |_| {}) else {
			return;
		};
		let [r, g, _, _] = at(&pictures[1], 0.73, 0.73);
		assert!(r > 240 && g < 10, "{msaa} samples: {r} {g}");
	}
}

#[test]
fn without_the_picture_behind_it_a_glass_blends() {
	let panes = vec![
		Pane::of(clear()),
		Pane::of(MaterialData {
			transmission: Some(Transmission {
				strength: 0.5,
				..Transmission::default()
			}),
			..clear()
		}),
	];
	let Some(pictures) = through(4, &panes, |desc| desc.remove_node(SCENE_COLOR)) else {
		return;
	};
	assert_eq!(letters(&pictures[1], QUARTERS), "rgbw");
	let half = linear(at(&pictures[2], 0.73, 0.73)[1]);
	assert!((half - 0.5).abs() < 0.03, "half goes through: {half}");
}

#[test]
fn the_picture_is_copied_only_for_a_glass() {
	let Some(mut spheres) = Spheres::new(&[matte(), clear()]) else {
		return;
	};
	spheres.spawn(spheres.round, 0, DVec3::ZERO, 1.0);
	spheres.spawn(spheres.round, 1, DVec3::new(10.0, 0.0, 0.0), 1.0);
	spheres.through_a_long_lens(6.0, 0.18);
	let timings = GpuTimings::default();
	spheres.scene.world.world_mut().insert_resource(timings.clone());
	let mut copied = |x: f64| {
		spheres.view().position.x = x;
		spheres.scene.render_frames(12);
		spheres.scene.wait_for_gpu();
		timings.reset();
		for _ in 0..3 {
			spheres.scene.render_frames(1);
			spheres.scene.wait_for_gpu();
		}
		let nodes = timings.averages();
		(!nodes.is_empty()).then(|| nodes.iter().any(|(label, _)| label.starts_with("Scene Color")))
	};
	let found = [0.0, 10.0].map(&mut copied);
	if found[0].is_none() {
		eprintln!("no timestamp queries: skipped");
		return;
	}
	assert_eq!(found, [Some(false), Some(true)], "out of sight, then in sight");
}

/// Where the glass of [`write_glass_pictures`] stands, and what it is.
fn glasses() -> Vec<MaterialData> {
	let thick = Transmission {
		thickness: 0.8,
		..Transmission::default()
	};
	let glass = |roughness, transmission| MaterialData {
		roughness,
		transmission: Some(transmission),
		..MaterialData::default()
	};
	let bottle = Transmission {
		attenuation_color: [0.15, 0.6, 0.3],
		attenuation_distance: 0.6,
		..thick
	};
	vec![
		glass(0.0, Transmission::default()),
		glass(0.0, thick),
		glass(0.3, thick),
		glass(0.6, thick),
		glass(0.05, bottle),
		MaterialData {
			base_color: [0.9, 0.35, 0.1, 1.0],
			..glass(0.15, thick)
		},
	]
}

#[test]
#[ignore = "writes a picture of things of glass to target/tmp"]
fn write_glass_pictures() {
	let kinds = glasses();
	let mut square = None;
	let Some(mut spheres) = Spheres::with(|assets| {
		square = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			SQUARE,
		));
		let checks = assets.texture("checks", 256, TextureUsage::Color, |x, y| {
			let (column, row) = (x / 16, y / 16);
			match ((column + row) % 2, (column / 2 + row) % 3) {
				(0, _) => [235, 230, 215, 255],
				(_, 0) => [190, 60, 45, 255],
				(_, 1) => [45, 90, 160, 255],
				_ => [50, 55, 60, 255],
			}
		});
		let mut materials = kinds.clone();
		materials.push(MaterialData {
			base_color_texture: checks,
			..matte()
		});
		materials
	}) else {
		return;
	};
	let wall = square.expect("the wall");
	for x in -1..=1 {
		spheres.spawn(wall, kinds.len(), DVec3::new(f64::from(x) * 3.0, 0.0, -1.0), 1.5);
	}
	let mesh = spheres.round;
	for at in 0..kinds.len() {
		let x = (at as f64 - (kinds.len() - 1) as f64 / 2.0) * 1.1;
		spheres.spawn(mesh, at, DVec3::new(x, 0.0, 0.0), 1.0);
	}
	spheres.sun(Vec3::new(-0.4, -0.6, -0.7), 3.0);
	spheres.through_a_long_lens(12.0, 0.13);
	let size = (1536, 352);
	let picture = spheres.image(size, 40);
	write_sheet(&picture_name("glass"), size, &[picture]);
}

/// A square of 2 by 2 that looks along z.
const SQUARE: &str = "v -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nvn 0 0 1\n\
                      f 1/1/1 2/2/1 3/3/1 4/4/1\n";

/// The same with colors: green at the left, red at the right.
const PAINTED: &str = "v -1 -1 0 0 1 0\nv 1 -1 0 1 0 0\nv 1 1 0 1 0 0\nv -1 1 0 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\n\
                       vt 0 1\nvn 0 0 1\nf 1/1/1 2/2/1 3/3/1 4/4/1\n";

/// Pictures of `obj` with each of the materials, from the front. It fills all
/// but the edge of them.
fn squares_of(obj: &str, make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>) -> Option<Vec<Image>> {
	let (mut mesh, mut count) = (None, 0);
	let mut spheres = Spheres::with(|assets| {
		mesh = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			obj,
		));
		let materials = make(assets);
		count = materials.len();
		materials
	})?;
	for at in 0..count {
		spheres.spawn(mesh?, at, DVec3::new(at as f64 * 10.0, 0.0, 0.0), 1.0);
	}
	spheres.sun(Vec3::new(-0.6, 0.0, -0.8), 2.0);
	spheres.through_a_long_lens(10.0, 0.21);
	spheres.as_it_is();
	let pictures = (0..count).map(|at| {
		spheres.view().position.x = at as f64 * 10.0;
		spheres.image((SIZE, SIZE), if at == 0 { 12 } else { 3 })
	});
	Some(pictures.collect())
}

/// A texture of four squares: red and green above, blue and white below.
fn four_colors(assets: &mut Assets<'_>) -> Option<AssetId> {
	assets.texture("four", 64, TextureUsage::Color, |x, y| match (x < 32, y < 32) {
		(true, true) => [255, 0, 0, 255],
		(false, true) => [0, 255, 0, 255],
		(true, false) => [0, 0, 255, 255],
		(false, false) => [255; 4],
	})
}

/// Only what the texture gives off is seen.
fn glow(emissive_texture: Option<AssetId>) -> MaterialData {
	MaterialData {
		base_color: [0.0, 0.0, 0.0, 1.0],
		emissive: [1.0; 3],
		emissive_intensity: NITS,
		emissive_texture,
		..matte()
	}
}

/// The colors at these places of a picture (0 to 1, from the top left), a
/// letter for each.
fn letters(picture: &Image, places: [(f32, f32); 4]) -> String {
	let side = SIZE as f32;
	let letter = |(x, y): (f32, f32)| {
		let [r, g, b, _] = picture[(y * side) as usize * SIZE as usize + (x * side) as usize];
		match [r, g, b].map(|channel| channel > 128) {
			[true, false, false] => 'r',
			[false, true, false] => 'g',
			[false, false, true] => 'b',
			[true, true, true] => 'w',
			_ => '?',
		}
	};
	places.map(letter).iter().collect()
}

/// The middles of the four quarters: above, then below.
const QUARTERS: [(f32, f32); 4] = [(0.27, 0.27), (0.73, 0.27), (0.27, 0.73), (0.73, 0.73)];

#[test]
fn the_textures_are_scaled_turned_and_moved() {
	let transform = |scale: f32, rotation, offset| UvTransform {
		scale: [scale; 2],
		offset: [offset, 0.0],
		rotation,
	};
	let Some(pictures) = squares_of(SQUARE, |assets| {
		let four = four_colors(assets);
		[
			UvTransform::default(),
			transform(1.0, 90.0, 0.0),
			transform(1.0, 0.0, 0.5),
			transform(2.0, 0.0, 0.0),
		]
		.map(|uv| MaterialData { uv, ..glow(four) })
		.to_vec()
	}) else {
		return;
	};
	assert_eq!(letters(&pictures[0], QUARTERS), "rgbw");
	assert_eq!(letters(&pictures[1], QUARTERS), "brwg", "turned clockwise");
	assert_eq!(letters(&pictures[2], QUARTERS), "grwb", "moved by half");
	let first_quarter = [(0.15, 0.15), (0.38, 0.15), (0.15, 0.38), (0.38, 0.38)];
	assert_eq!(letters(&pictures[3], first_quarter), "rgbw", "all of it in a quarter");
}

#[test]
fn a_hole_is_where_the_turned_texture_has_it() {
	let Some(pictures) = squares_of(SQUARE, |assets| {
		// Only the right half is there.
		let half = assets.texture("half", 64, TextureUsage::Color, |x, _| {
			[255, 255, 255, if x < 32 { 0 } else { 255 }]
		});
		[0.0, 90.0]
			.map(|rotation| MaterialData {
				base_color: [0.0, 0.0, 0.0, 1.0],
				base_color_texture: half,
				emissive: [1.0, 0.0, 0.0],
				emissive_intensity: NITS,
				blend: BlendMode::Mask,
				uv: UvTransform {
					rotation,
					..UvTransform::default()
				},
				..matte()
			})
			.to_vec()
	}) else {
		return;
	};
	let red = |picture: &Image| letters(picture, QUARTERS).replace(|c| c != 'r', ".");
	assert_eq!(red(&pictures[0]), ".r.r");
	assert_eq!(red(&pictures[1]), "..rr", "the right half went down");
}

/// Pictures of the cube of the engine with `material`, at `places` and turned
/// around y by so many degrees.
fn cubes(make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>, shots: &[(usize, DVec3, f64)]) -> Option<Vec<Image>> {
	let mut spheres = Spheres::with(make)?;
	spheres.through_a_long_lens(10.0, 0.105);
	spheres.sun(Vec3::new(-0.6, 0.0, -0.8), 2.0);
	spheres.as_it_is();
	let cube = spheres.scene.cube;
	let pictures = shots.iter().enumerate().map(|(at, &(material, position, turn))| {
		let model = Model {
			mesh: cube,
			material: material_id(material),
		};
		let place = Transform {
			position,
			orientation: Quat::from_rotation_y(turn.to_radians() as f32),
			..Transform::default()
		};
		let entity = spheres.scene.world.world_mut().spawn((model, place)).id();
		spheres.view().position = position + DVec3::new(0.0, 0.0, 10.5);
		let picture = spheres.image((SIZE, SIZE), if at == 0 { 12 } else { 4 });
		spheres.scene.world.world_mut().despawn(entity);
		picture
	});
	Some(pictures.collect())
}

const fn planes(space: PlanarSpace) -> Option<Triplanar> {
	Some(Triplanar {
		space,
		tiles: 1.0,
		sharpness: 4.0,
	})
}

#[test]
fn a_texture_laid_on_from_the_sides_stands_upright_and_still() {
	let far = f64::from(1024 * 1000);
	let (thing, world) = (0, 1);
	let shots = [
		// The four walls of a thing that turns.
		(thing, DVec3::ZERO, 0.0),
		(thing, DVec3::ZERO, 90.0),
		(thing, DVec3::ZERO, 180.0),
		(thing, DVec3::ZERO, 270.0),
		(thing, DVec3::new(0.5, 0.0, 0.0), 0.0),
		// The pattern of the world.
		(world, DVec3::ZERO, 0.0),
		(world, DVec3::ZERO, 180.0),
		(world, DVec3::new(0.5, 0.0, 0.0), 0.0),
		(world, DVec3::new(far, 0.0, -far), 0.0),
	];
	let Some(pictures) = cubes(
		|assets| {
			let four = four_colors(assets);
			[PlanarSpace::Object, PlanarSpace::World]
				.map(|space| MaterialData {
					triplanar: planes(space),
					..glow(four)
				})
				.to_vec()
		},
		&shots,
	) else {
		return;
	};
	let seen: Vec<_> = pictures.iter().map(|picture| letters(picture, QUARTERS)).collect();
	// The corner of a tile is in the middle of the face.
	assert_eq!(seen[..5], ["wbgr"; 5], "it moves with the thing");
	assert_eq!(
		seen[5..],
		["wbgr", "wbgr", "bwrg", "wbgr"],
		"it stands still in the world"
	);
}

#[test]
fn a_normal_map_from_the_sides_leans_like_one_on_the_uv() {
	let gray = MaterialData {
		base_color: [0.3, 0.3, 0.3, 1.0],
		roughness: 0.4,
		..MaterialData::default()
	};
	let shots: Vec<_> = (0..4)
		.flat_map(|turn| [0, 1, 2].map(|material| (material, DVec3::ZERO, f64::from(turn) * 90.0)))
		.collect();
	let Some(pictures) = cubes(
		|assets| {
			// It leans to the right and up.
			let normal_texture = assets.color("lean", TextureUsage::Normal, [190, 160, 230, 255]);
			[None, planes(PlanarSpace::Object), planes(PlanarSpace::World)]
				.map(|triplanar| MaterialData {
					normal_texture,
					triplanar,
					..gray.clone()
				})
				.to_vec()
		},
		&shots,
	) else {
		return;
	};
	for (turn, wall) in pictures.chunks(3).enumerate() {
		let [by_uv, by_thing, by_world] = wall else {
			continue;
		};
		// The edge of the cube is left out: more than one side counts there.
		let middle = |picture: &Image| picture[32 * SIZE as usize + 32];
		let off = [by_thing, by_world].map(|picture| apart(&vec![middle(by_uv)], &vec![middle(picture)]));
		assert!(off.iter().all(|off| *off <= 2), "wall {turn}: {off:?} steps apart");
	}
	let flat = cubes(|_| vec![gray.clone()], &shots[..1]);
	let Some(flat) = flat else {
		return;
	};
	let [flat, leaning] = [&flat[0], &pictures[0]].map(|picture| picture[32 * SIZE as usize + 32]);
	assert!(
		leaning[1] > flat[1] + 4,
		"it leans to the light: {leaning:?}, not {flat:?}"
	);
}

#[test]
fn a_detail_is_seen_from_near_only() {
	let Some(pictures) = squares_of(SQUARE, |assets| {
		let gray = assets.color("gray", TextureUsage::Color, [128, 128, 128, 255]);
		let dark = assets.color("dark", TextureUsage::Color, [90, 90, 90, 255]);
		let lean = assets.color("lean", TextureUsage::Normal, [190, 128, 230, 255]);
		let plain = MaterialData {
			base_color: [0.4, 0.4, 0.4, 1.0],
			..matte()
		};
		let with = |base_color_texture, normal_texture, distance| MaterialData {
			detail: Some(Detail {
				base_color_texture,
				normal_texture,
				distance,
				..Detail::default()
			}),
			..plain.clone()
		};
		vec![
			plain.clone(),
			with(gray, None, 0.0),
			with(dark, None, 0.0),
			with(dark, lean, 5.0),
			with(gray, lean, 0.0),
			with(None, None, 0.0),
		]
	}) else {
		return;
	};
	let middle = |at: usize| pictures[at][32 * SIZE as usize + 32][1];
	assert_alike(&pictures[0], &pictures[1], 2, "middle gray changes nothing");
	assert_alike(&pictures[0], &pictures[5], 1, "nor does an empty one");
	assert!(
		middle(2) + 20 < middle(0),
		"a dark one darkens: {} of {}",
		middle(2),
		middle(0)
	);
	assert_alike(&pictures[0], &pictures[3], 1, "it is gone at 10 meters");
	assert!(
		middle(4) > middle(0) + 5,
		"its bumps catch the light: {} of {}",
		middle(4),
		middle(0)
	);
}

#[test]
fn a_height_map_moves_the_picture_as_depth_does() {
	let mut mesh = None;
	let Some(mut spheres) = Spheres::with(|assets| {
		mesh = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			SQUARE,
		));
		let four = four_colors(assets);
		// Half way down everywhere.
		let half = assets.color("half", TextureUsage::Data, [128, 128, 128, 255]);
		let white = assets.color("white", TextureUsage::Data, [255; 4]);
		let with = |height_texture, distance, rotation| MaterialData {
			parallax: Some(Parallax {
				height_texture,
				depth: 0.2,
				distance,
				..Parallax::default()
			}),
			uv: UvTransform {
				rotation,
				..UvTransform::default()
			},
			..glow(four)
		};
		let moved = |x, y, rotation| MaterialData {
			uv: UvTransform {
				offset: [x, y],
				rotation,
				..UvTransform::default()
			},
			..glow(four)
		};
		vec![
			glow(four),
			with(half, 0.0, 0.0),
			with(white, 0.0, 0.0),
			with(half, 4.0, 0.0),
			// Seen from 45 degrees, what is 0.1 deeper is 0.1 to the side that
			// is away from the eye: to the left, and down (v goes down too).
			moved(-0.1, 0.0, 0.0),
			moved(0.0, 0.1, 0.0),
			with(half, 0.0, 90.0),
			moved(0.0, 0.1, 90.0),
		]
	}) else {
		return;
	};
	spheres.as_it_is();
	let mesh = mesh.expect("the square");
	// Turned to the left the eye looks from its right, turned down from above.
	let (left, down) = (
		Quat::from_rotation_y(-std::f32::consts::FRAC_PI_4),
		Quat::from_rotation_x(std::f32::consts::FRAC_PI_4),
	);
	spheres.through_a_long_lens(30.0, 0.07);
	let mut frames = 12;
	let mut picture = |material: usize, orientation: Quat| {
		let model = Model {
			mesh,
			material: material_id(material),
		};
		let place = Transform {
			orientation,
			..Transform::default()
		};
		let entity = spheres.scene.world.world_mut().spawn((model, place)).id();
		let picture = spheres.image((SIZE, SIZE), frames);
		frames = 4;
		spheres.scene.world.world_mut().despawn(entity);
		picture
	};
	// The share of the pixels that are of another color.
	let other = |a: &Image, b: &Image| {
		let count = a
			.iter()
			.zip(b)
			.filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 60));
		count.count() as f32 / a.len() as f32
	};
	for (turn, moved) in [(left, 4), (down, 5)] {
		let [flat, deep, white, far, moved] = [0, 1, 2, 3, moved].map(|material| picture(material, turn));
		assert!(other(&flat, &deep) > 0.04, "it moves: {}", other(&flat, &deep));
		assert!(other(&deep, &moved) < 0.012, "as it should: {}", other(&deep, &moved));
		assert!(
			other(&flat, &white) < 0.002,
			"white is the surface: {}",
			other(&flat, &white)
		);
		assert!(
			other(&flat, &far) < 0.002,
			"it is flat far away: {}",
			other(&flat, &far)
		);
	}
	let [deep, moved] = [6, 7].map(|material| picture(material, left));
	assert!(
		other(&deep, &moved) < 0.012,
		"with turned textures: {}",
		other(&deep, &moved)
	);
}

#[test]
fn the_colors_of_the_vertices_tint_or_mix() {
	let Some(pictures) = squares_of(PAINTED, |_| {
		let colored = |r: f32, g: f32, b: f32| MaterialData {
			base_color: [r, g, b, 1.0],
			..matte()
		};
		let layer = Layer {
			base_color: [0.8, 0.8, 0.0, 1.0],
			..Layer::default()
		};
		let mixed = |sharpness| MaterialData {
			layer: Some(Layer { sharpness, ..layer }),
			..colored(0.0, 0.0, 0.8)
		};
		vec![
			colored(0.8, 0.8, 0.8),
			MaterialData {
				vertex_colors: VertexColors::Multiply,
				..colored(0.8, 0.8, 0.8)
			},
			mixed(1.0),
			mixed(50.0),
		]
	}) else {
		return;
	};
	// Which channels are bright at the left and at the right, and in the
	// middle.
	let seen = |at: usize| {
		let row = &pictures[at][32 * SIZE as usize..][..SIZE as usize];
		[row[6], row[28], row[57]].map(|[r, g, b, _]| {
			let most = r.max(g).max(b);
			[r, g, b].map(|channel| u16::from(channel) * 2 > u16::from(most))
		})
	};
	let (red, green, blue, yellow) = (
		[true, false, false],
		[false, true, false],
		[false, false, true],
		[true, true, false],
	);
	assert_eq!(seen(0), [[true; 3]; 3], "nobody asked for them");
	let tinted = seen(1);
	assert_eq!([tinted[0], tinted[2]], [green, red]);
	let soft = seen(2);
	assert_eq!([soft[0], soft[2]], [blue, yellow]);
	assert_eq!(soft[1], [true; 3], "between them it is both");
	assert_eq!(seen(3), [blue, blue, yellow], "a hard border");
}

#[test]
fn a_bump_does_not_mirror_what_is_under_the_surface() {
	let (mut mesh, mut sky) = (None, None);
	let Some(mut spheres) = Spheres::with(|assets| {
		mesh = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"square",
			SQUARE,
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
	assert_alike(&pictures[0], &pictures[1], 1, "the same picture");
	assert_alike(&pictures[0], &pictures[2], 1, "the same picture");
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
				emissive_intensity: NITS,
				..MaterialData::default()
			};
			let brighter = MaterialData {
				emissive_intensity: 2.0 * NITS,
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
	assert_alike(
		&pictures[0],
		&pictures[1],
		2,
		"twice as strong, half as bright a texture",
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

/// The materials that show off a part of how light is given back, each after
/// the same one without it.
fn layered() -> [[MaterialData; 2]; 5] {
	let paint = MaterialData {
		base_color: [0.35, 0.02, 0.02, 1.0],
		roughness: 0.55,
		metallic: 0.6,
		..MaterialData::default()
	};
	let wood = MaterialData {
		base_color: [0.22, 0.09, 0.03, 1.0],
		roughness: 0.8,
		..MaterialData::default()
	};
	let metal = MaterialData {
		base_color: [0.8, 0.8, 0.82, 1.0],
		roughness: 0.3,
		metallic: 1.0,
		..MaterialData::default()
	};
	let velvet = MaterialData {
		base_color: [0.05, 0.01, 0.12, 1.0],
		..matte()
	};
	let clear_coat = Some(ClearCoat::default());
	let brushed = |rotation| {
		Some(Anisotropy {
			strength: 0.8,
			rotation,
		})
	};
	let cloth = Some(Cloth {
		color: [0.5, 0.35, 0.9],
		roughness: 0.4,
	});
	[
		[paint.clone(), MaterialData { clear_coat, ..paint }],
		[wood.clone(), MaterialData { clear_coat, ..wood }],
		[
			metal.clone(),
			MaterialData {
				anisotropy: brushed(0.0),
				..metal.clone()
			},
		],
		[
			metal.clone(),
			MaterialData {
				anisotropy: brushed(90.0),
				..metal
			},
		],
		[velvet.clone(), MaterialData { cloth, ..velvet }],
	]
}

#[test]
#[ignore = "writes a picture of varnish, brushed metal and cloth to target/tmp"]
fn write_layer_pictures() {
	let materials = layered();
	let Some(mut spheres) = Spheres::new(&materials.concat()) else {
		return;
	};
	let mesh = spheres.round;
	for column in 0..materials.len() {
		for (row, y) in [(0, 0.55), (1, -0.55)] {
			let x = (column as f64 - (materials.len() - 1) as f64 / 2.0) * 1.1;
			spheres.spawn(mesh, column * 2 + row, DVec3::new(x, y, 0.0), 1.0);
		}
	}
	spheres.sun(Vec3::new(-0.5, -0.7, -0.6), 3.0);
	spheres.through_a_long_lens(12.0, 0.2);
	let size = (1280, 520);
	let picture = spheres.image(size, 30);
	write_sheet(&picture_name("layers"), size, &[picture]);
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
	// The cube of the sample is 1.5 meters a side. Cubes that go into each
	// other have faces in one plane, and those flicker through each other.
	for x in -2..=2 {
		for y in 0..2 {
			let place = DVec3::new(f64::from(x), f64::from(y), -1.0);
			scene.spawn_box(place, DVec3::splat(1.0 / 1.5));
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

/// A number from 0 to 1 for a point of a grid that repeats after `period`.
fn chance(x: i32, y: i32, period: i32) -> f32 {
	let (x, y) = (x.rem_euclid(period) as u32, y.rem_euclid(period) as u32);
	let mut n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ (period as u32).wrapping_mul(2_246_822_519);
	n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
	((n ^ (n >> 16)) & 0xffff) as f32 / 65535.0
}

/// Smooth noise from 0 to 1 that repeats at 1, with `cells` bumps on a side and
/// smaller ones on them.
fn noise(u: f32, v: f32, cells: i32) -> f32 {
	let (mut sum, mut share, mut cells) = (0.0, 0.5, cells);
	for _ in 0..4 {
		let (x, y) = (u * cells as f32, v * cells as f32);
		let (i, j) = (x.floor() as i32, y.floor() as i32);
		let [a, b] = [x - x.floor(), y - y.floor()].map(|t| t * t * (3.0 - 2.0 * t));
		let at = |di, dj| chance(i + di, j + dj, cells);
		let (above, below) = (
			at(0, 0) + (at(1, 0) - at(0, 0)) * a,
			at(0, 1) + (at(1, 1) - at(0, 1)) * a,
		);
		sum += (above + (below - above) * b) * share;
		share *= 0.5;
		cells *= 2;
	}
	sum / 0.9375
}

/// How high a wall of 3 by 6 bricks is at a point, 0 (the mortar) to 1.
fn bricks(u: f32, v: f32) -> f32 {
	let row = (v * 6.0).floor();
	let x = (u * 3.0 + if row.rem_euclid(2.0) > 0.5 { 0.5 } else { 0.0 }).rem_euclid(1.0);
	let y = (v * 6.0).rem_euclid(1.0);
	let edge = (x.min(1.0 - x) * 2.0).min(y.min(1.0 - y));
	let up = ((edge - 0.05) / 0.09).clamp(0.0, 1.0);
	up * up * (3.0 - 2.0 * up) * 0.85 + 0.15 * noise(u, v, 12)
}

/// The normal map of a height, `depth` the height of 1 in sides of the picture.
fn normal_of(height: impl Fn(f32, f32) -> f32, size: u32, depth: f32) -> impl Fn(u32, u32) -> [u8; 4] {
	move |x, y| {
		let step = 1.0 / size as f32;
		let (u, v) = ((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
		let along = (height(u + step, v) - height(u - step, v)) * depth / (2.0 * step);
		let down = (height(u, v + step) - height(u, v - step)) * depth / (2.0 * step);
		let n = Vec3::new(-along, down, 1.0).normalize();
		let [x, y, z] = n.to_array().map(|c| (c * 127.5 + 127.5).round() as u8);
		[x, y, z, 255]
	}
}

/// The three maps of a stone: a color with spots, bumps, and small bumps.
fn stone(assets: &mut Assets<'_>) -> [Option<AssetId>; 3] {
	let size = 256;
	let place = |x: u32, y: u32| (x as f32 / size as f32, y as f32 / size as f32);
	let color = assets.texture("stone", size, TextureUsage::Color, |x, y| {
		let (u, v) = place(x, y);
		let shade = 90.0 + 110.0 * noise(u, v, 5);
		[shade as u8, (shade * 0.93) as u8, (shade * 0.83) as u8, 255]
	});
	let bumps = normal_of(|u, v| noise(u, v, 6), size, 0.06);
	let bumps = assets.texture("stone_normal", size, TextureUsage::Normal, bumps);
	let grains = normal_of(|u, v| noise(u + 0.3, v, 24), size, 0.02);
	let grains = assets.texture("grain_normal", size, TextureUsage::Normal, grains);
	[color, bumps, grains]
}

/// The parts of a material that lay its textures on, without and with each:
/// from three sides, a detail near the camera, moss by the colors of the
/// vertices.
#[test]
#[ignore = "writes pictures of the parts of the material to target/tmp"]
fn write_texture_pictures() {
	let mut painted = None;
	let Some(mut spheres) = Spheres::with(|assets| {
		// A square with the red going up from the middle.
		let mut grid = String::new();
		for y in 0..=16_i32 {
			for x in 0..=16_i32 {
				let (u, v) = (x as f32 / 16.0, y as f32 / 16.0);
				let red = ((v - 0.45) * 2.0 + noise(u, v, 4) - 0.5).clamp(0.0, 1.0);
				writeln!(grid, "v {} {} 0 {red} 1 1\nvt {u} {v}", u * 2.0 - 1.0, v * 2.0 - 1.0).expect("write");
			}
		}
		for i in (0..16 * 17).filter(|i| i % 17 != 16) {
			let [a, b, c, d] = [1, 2, 19, 18].map(|corner| i + corner);
			writeln!(grid, "f {a}/{a} {b}/{b} {c}/{c} {d}/{d}").expect("write");
		}
		painted = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"painted",
			&grid,
		));
		let [color, bumps, grains] = stone(assets);
		let moss = assets.texture("moss", 256, TextureUsage::Color, |x, y| {
			let shade = noise(x as f32 / 256.0, y as f32 / 256.0, 20);
			[(40.0 + 60.0 * shade) as u8, (70.0 + 90.0 * shade) as u8, 25, 255]
		});
		let plain = MaterialData {
			base_color_texture: color,
			normal_texture: bumps,
			roughness: 0.8,
			uv: UvTransform {
				scale: [4.0, 2.0],
				..UvTransform::default()
			},
			..MaterialData::default()
		};
		let layer = Layer {
			base_color_texture: moss,
			normal_texture: grains,
			roughness: 1.0,
			sharpness: 4.0,
			..Layer::default()
		};
		vec![
			plain.clone(),
			MaterialData {
				triplanar: Some(Triplanar {
					space: PlanarSpace::Object,
					tiles: 1.5,
					..Triplanar::default()
				}),
				..plain.clone()
			},
			MaterialData {
				detail: Some(Detail {
					normal_texture: grains,
					scale: [4.0; 2],
					normal_scale: 1.5,
					..Detail::default()
				}),
				..plain.clone()
			},
			MaterialData {
				layer: Some(layer),
				..plain
			},
		]
	}) else {
		return;
	};
	let size = (384, 384);
	spheres.sun(Vec3::new(-0.7, -0.5, -0.45), 3.0);
	let painted = painted.expect("the grid");
	// The mesh, the material, how far the camera is and how high.
	let shots = [
		(spheres.round, 0, 0.5, 0.8),
		(spheres.round, 1, 0.5, 0.8),
		(painted, 0, 0.4, 0.0),
		(painted, 2, 0.4, 0.0),
		(painted, 0, 2.2, 0.0),
		(painted, 3, 2.2, 0.0),
	];
	let mut pictures = Vec::new();
	for (at, (mesh, material, back, up)) in shots.into_iter().enumerate() {
		let place = DVec3::new(at as f64 * 20.0, 0.0, 0.0);
		spheres.spawn(mesh, material, place, 1.0);
		let camera = place + DVec3::new(0.0, up, back);
		spheres.scene.look(camera, 0.0, -(up.atan2(back) as f32));
		pictures.push(spheres.image(size, if at == 0 { 16 } else { 6 }));
	}
	write_sheet(&picture_name("textures"), size, &pictures);
}

/// A wall of bricks from the side: without its height map and with it.
#[test]
#[ignore = "writes a picture of the depth of a height map to target/tmp"]
fn write_depth_pictures() {
	let mut wall = None;
	let Some(mut spheres) = Spheres::with(|assets| {
		wall = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"wall",
			SQUARE,
		));
		let size = 512;
		let place = |x: u32, y: u32| (x as f32 / size as f32, y as f32 / size as f32);
		let color = assets.texture("bricks", size, TextureUsage::Color, |x, y| {
			let (u, v) = place(x, y);
			let brick = ((bricks(u, v) - 0.3) * 4.0).clamp(0.0, 1.0);
			let shade = 0.65 + 0.35 * noise(u, v, 9);
			let mix = |mortar: f32, stone: f32| ((mortar + (stone - mortar) * brick) * shade) as u8;
			[mix(170.0, 190.0), mix(165.0, 92.0), mix(155.0, 70.0), 255]
		});
		let height = assets.texture("bricks_height", size, TextureUsage::Data, |x, y| {
			let (u, v) = place(x, y);
			[(bricks(u, v) * 255.0) as u8; 4]
		});
		let bumps = normal_of(bricks, size, 0.05);
		let normal_texture = assets.texture("bricks_normal", size, TextureUsage::Normal, bumps);
		let flat = MaterialData {
			base_color_texture: color,
			normal_texture,
			roughness: 0.85,
			..MaterialData::default()
		};
		let deep = MaterialData {
			parallax: Some(Parallax {
				height_texture: height,
				..Parallax::default()
			}),
			..flat.clone()
		};
		vec![flat, deep]
	}) else {
		return;
	};
	let size = (640, 448);
	let wall = wall.expect("the wall");
	spheres.sun(Vec3::new(-0.5, -0.6, -0.6), 3.0);
	let mut pictures = Vec::new();
	for at in 0..2 {
		let place = DVec3::new(at as f64 * 20.0, 0.0, 0.0);
		spheres.spawn(wall, at, place, 1.0);
		spheres.scene.look(place + DVec3::new(0.95, 0.1, 0.65), 0.95, -0.05);
		pictures.push(spheres.image(size, if at == 0 { 16 } else { 6 }));
	}
	write_sheet(&picture_name("depth"), size, &pictures);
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

/// A floor from 10 meters behind the camera to 300 before it, 100 to a side.
/// Its textures repeat every 2 meters.
const FLOOR: &str = "v -100 0 10\nv 100 0 10\nv 100 0 -300\nv -100 0 -300\nvt 0 0\nvt 100 0\nvt 100 155\n\
                     vt 0 155\nvn 0 1 0\nf 1/1/1 2/2/1 3/3/1 4/4/1\n";

/// A floor of each of the materials, one far under the other, and the camera 1
/// meter above the first: it looks along it.
fn floors(make: impl FnOnce(&mut Assets<'_>) -> Vec<MaterialData>) -> Option<Spheres> {
	let (mut floor, mut count) = (None, 0);
	let mut spheres = Spheres::with(|assets| {
		floor = Some(import_obj(
			assets.project,
			assets.registry,
			assets.sources,
			"floor",
			FLOOR,
		));
		let materials = make(assets);
		count = materials.len();
		materials
	})?;
	for at in 0..count {
		spheres.spawn(floor?, at, DVec3::new(0.0, -100.0 * at as f64, 0.0), 1.0);
	}
	spheres.scene.look(DVec3::Y, 0.0, 0.0);
	Some(spheres)
}

/// Reads the textures with this level of anisotropic filtering.
fn filter(spheres: &mut Spheres, anisotropic_filtering: u32) {
	spheres.scene.world.world_mut().insert_resource(RenderSettings {
		anisotropic_filtering,
		..RenderSettings::default()
	});
}

/// Black and white stripes that run up the picture, 32 pixels each.
fn stripes(assets: &mut Assets<'_>, name: &str) -> Option<AssetId> {
	assets.texture(name, 64, TextureUsage::Color, |x, _| {
		if x < 32 { [0, 0, 0, 255] } else { [255; 4] }
	})
}

/// How far apart the darkest and the brightest pixel are in the middle of the
/// row `below` pixels under the horizon.
fn contrast(picture: &Image, side: u32, below: u32) -> u8 {
	let row = ((side / 2 + below) * side) as usize;
	let middle = &picture[row + side as usize / 4..row + side as usize * 3 / 4];
	let green = || middle.iter().map(|pixel| pixel[1]);
	green().max().unwrap_or(0) - green().min().unwrap_or(0)
}

/// Stripes that go away from the camera are as wide as many pixels across, and
/// a pixel is meters long along them. Without the filtering the length decides
/// what level of the texture is read, and they are gray.
#[test]
fn a_floor_stays_sharp_far_away() {
	let Some(mut spheres) = floors(|assets| vec![glow(stripes(assets, "stripes"))]) else {
		return;
	};
	spheres.as_it_is();
	let side = 256;
	// 25 meters away.
	let below = 9;
	let mut at_level = |level, frames| {
		filter(&mut spheres, level);
		contrast(&spheres.image((side, side), frames), side, below)
	};
	let off = at_level(1, 12);
	// The setting works at once: nothing is loaded again.
	let some = at_level(4, 1);
	let all = at_level(16, 1);
	eprintln!("contrast: off {off}, 4x {some}, 16x {all}");
	assert!(off < 60, "blurred without it: {off}");
	assert!(all > 200, "sharp with 16x: {all}");
	assert!(off < some && some < all, "4x is between them: {off} {some} {all}");
	assert_eq!(at_level(1, 1), off, "it is turned off the same way");
}

/// A texture with sharp pixels cannot have it, and one with a height map is
/// searched without it: both are drawn at every level (the GPU refuses a
/// sampler that is not right).
#[test]
fn textures_with_sharp_pixels_are_not_filtered_along() {
	let Some(mut spheres) = floors(|assets| {
		let sharp = stripes(assets, "sharp");
		let entry = sharp.and_then(|id| assets.registry.get(id)).expect("it is listed");
		let path = entry.path.clone();
		let mut settings = texture_settings(assets.project, &path).expect("its settings");
		settings.filter = Filter::Nearest;
		set_texture_settings(assets.project, &path, &settings).expect("change them");
		let deep = MaterialData {
			parallax: Some(Parallax {
				height_texture: assets.color("height", TextureUsage::Data, [128; 4]),
				..Parallax::default()
			}),
			..glow(stripes(assets, "soft"))
		};
		vec![glow(sharp), deep]
	}) else {
		return;
	};
	spheres.as_it_is();
	let side = 256;
	filter(&mut spheres, 1);
	let off = spheres.image((side, side), 12);
	filter(&mut spheres, 16);
	assert!(
		off == spheres.image((side, side), 1),
		"sharp pixels are read the same way"
	);
	assert!(contrast(&off, side, 60) > 200, "the floor is there");

	spheres.view().position.y = -99.0;
	let all = contrast(&spheres.image((side, side), 3), side, 9);
	filter(&mut spheres, 1);
	let off = contrast(&spheres.image((side, side), 1), side, 9);
	assert!(off < 60 && all > 200, "the color over a height map: {off} {all}");
}

/// The materials of the floors to look at and to measure: a checkered one, and
/// one of bricks with bumps.
fn floor_materials(assets: &mut Assets<'_>) -> Vec<MaterialData> {
	let checkers = assets.texture("checkers", 256, TextureUsage::Color, |x, y| {
		if (x / 64 + y / 64) % 2 == 0 {
			[225, 225, 220, 255]
		} else {
			[45, 48, 55, 255]
		}
	});
	let size = 512;
	let color = assets.texture("bricks", size, TextureUsage::Color, |x, y| {
		let (u, v) = (x as f32 / size as f32, y as f32 / size as f32);
		let brick = ((bricks(u, v) - 0.3) * 4.0).clamp(0.0, 1.0);
		let shade = 0.65 + 0.35 * noise(u, v, 9);
		let mix = |mortar: f32, stone: f32| ((mortar + (stone - mortar) * brick) * shade) as u8;
		[mix(170.0, 190.0), mix(165.0, 92.0), mix(155.0, 70.0), 255]
	});
	let bumps = normal_of(bricks, size, 0.02);
	let normal_texture = assets.texture("bricks_normal", size, TextureUsage::Normal, bumps);
	vec![
		MaterialData {
			base_color_texture: checkers,
			roughness: 0.6,
			..MaterialData::default()
		},
		MaterialData {
			base_color_texture: color,
			normal_texture,
			roughness: 0.85,
			..MaterialData::default()
		},
	]
}

/// The floors without and with anisotropic filtering.
#[test]
#[ignore = "writes pictures of a floor to the horizon to target/tmp"]
fn write_floor_pictures() {
	let Some(mut spheres) = floors(floor_materials) else {
		return;
	};
	spheres.sun(Vec3::new(-0.5, -0.6, -0.6), 3.0);
	let size = (640, 448);
	for (at, name) in ["checkers", "bricks"].into_iter().enumerate() {
		let place = DVec3::new(0.0, 1.0 - 100.0 * at as f64, 0.0);
		spheres.scene.look(place, 0.35, -0.12);
		for (level, set) in [(1, "before"), (16, "after")] {
			filter(&mut spheres, level);
			let picture = spheres.image(size, 16);
			write_sheet(&format!("floor_{name}_{set}"), size, &[picture]);
		}
	}
}

/// The levels are taken in turns: what else the GPU does falls on all of them.
#[test]
#[ignore = "a measurement, not a check: the times depend on the machine"]
fn how_long_the_filtering_takes() {
	let Some(mut spheres) = floors(floor_materials) else {
		return;
	};
	spheres.sun(Vec3::new(-0.5, -0.6, -0.6), 3.0);
	spheres.scene.resize((1920, 1080));
	let levels = [1, 2, 4, 8, 16];
	for (at, name) in ["checkers", "bricks"].into_iter().enumerate() {
		let place = DVec3::new(0.0, 1.0 - 100.0 * at as f64, 0.0);
		spheres.scene.look(place, 0.35, -0.12);
		spheres.scene.render_frames(30);
		let mut best = [None; 5];
		for _ in 0..3 {
			for (level, best) in levels.into_iter().zip(&mut best) {
				filter(&mut spheres, level);
				let Some(now) = quickest(&mut spheres.scene, 2) else {
					eprintln!("the adapter has no timestamp queries");
					return;
				};
				*best = Some(best.map_or(now, |best| quicker(best, now)));
			}
		}
		for (level, (opaque, total)) in levels.into_iter().zip(best.into_iter().flatten()) {
			eprintln!("{name}, {level:>2}x: opaque {opaque:.3} ms, frame {total:.3} ms (1920x1080)");
		}
	}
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

#[test]
#[ignore = "a measurement, not a check: the times depend on the machine"]
fn how_long_the_parts_of_a_material_take() {
	let plain = MaterialData {
		roughness: 0.4,
		..MaterialData::default()
	};
	let coat = MaterialData {
		clear_coat: Some(ClearCoat::default()),
		..plain.clone()
	};
	let long = MaterialData {
		anisotropy: Some(Anisotropy::default()),
		..plain.clone()
	};
	let cloth = MaterialData {
		cloth: Some(Cloth::default()),
		..plain.clone()
	};
	let glass = MaterialData {
		transmission: Some(Transmission {
			thickness: 0.5,
			..Transmission::default()
		}),
		..plain.clone()
	};
	for (title, material) in [
		("plain", plain),
		("varnish", coat),
		("anisotropy", long),
		("cloth", cloth),
		// It is not among the opaque ones: look at the frame.
		("glass", glass),
	] {
		for lamps in [0, 24] {
			measure(
				&format!("{title}, {lamps} lamps"),
				std::slice::from_ref(&material),
				lamps,
			);
		}
	}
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
			intensity: 4.0 * NITS,
			unit: LampUnit::Candela,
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
	match quickest(&mut spheres.scene, 8) {
		Some((opaque, total)) => {
			eprintln!("{title:>16}: opaque {opaque:.3} ms, frame {total:.3} ms (1920x1080)");
		}
		None => eprintln!("{title}: the adapter has no timestamp queries"),
	}
}

/// The lesser of each time.
const fn quicker(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
	(a.0.min(b.0), a.1.min(b.1))
}

/// The milliseconds the opaque pass and the whole frame take, the best of a few
/// rounds: other programs use the GPU too. `None`: they cannot be measured.
fn quickest(scene: &mut Scene, rounds: usize) -> Option<(f64, f64)> {
	let timings = GpuTimings::default();
	scene.world.world_mut().insert_resource(timings.clone());
	let mut best: Option<(f64, f64)> = None;
	for _ in 0..rounds {
		scene.wait_for_gpu();
		timings.reset();
		for _ in 0..25 {
			scene.render_frames(1);
			scene.wait_for_gpu();
		}
		let nodes = timings.averages();
		if nodes.is_empty() {
			return None;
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
		best = Some(best.map_or((opaque, total), |best| quicker(best, (opaque, total))));
	}
	best
}
