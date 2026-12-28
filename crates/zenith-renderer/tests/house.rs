//! The sample scene (`Sandbox/House`): a room and a yard. Every stage of the
//! renderer is looked at in it, from the same three cameras.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)] // tests may panic

mod common;

use std::{collections::HashSet, sync::Arc, time::Instant};

use bevy_ecs::entity::Entity;
use common::{Scene, edit_graph_of};
use glam::{Quat, Vec3};
use zenith_components::{IsActive, Name, Transform};
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	DebugShow, DebugViews, GpuCache, ProjectRes, RenderSettings, Renderer,
	assets::{AssetId, AssetRegistry, builtin, json::MaterialData},
	clock::FrameClock,
	components::{Camera, CameraTarget, Decal, DirectionalLight, Environment, Model},
	debug_view::DebugView,
	extract::{ExtraViews, ViewSource},
	graph::{GraphDesc, GraphId, Severity, SlotRef},
	pick::{Outlined, PickRequest, PickResult},
	targets::{DisplayScale, RenderTargets},
	timing::GpuTimings,
};
use zenith_world::{Time, World};

const HOUSE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/House");
const WORLD: &str = "Worlds://world.zenith";
const GRAPH: &str = "Assets://Graphs/House.zenithgraph";
/// The places the pictures are taken from.
const CAMERAS: [&str; 3] = ["Camera Room", "Camera Table", "Camera Yard"];

fn house() -> Project {
	Project::open(HOUSE).expect("open the house")
}

fn restore(world: &mut World, project: &Project) {
	let path = ZPath::new(WORLD).expect("a path");
	world
		.restore_bytes(&project.read_bytes(&path).expect("read the world"))
		.expect("restore the world");
}

/// The house in the world of a scene, as a host puts it there.
fn scene() -> Option<Scene> {
	let mut scene = Scene::new()?;
	scene.world.world_mut().resource_mut::<ExtraViews>().0.clear();
	zenith_renderer::register_components(scene.world.registry_mut());
	let project = Arc::new(house());
	zenith_renderer::install_project(&mut scene.world, Arc::clone(&project)).expect("install the project");
	restore(&mut scene.world, &project);
	Some(scene)
}

fn textures(material: &MaterialData) -> impl Iterator<Item = AssetId> {
	[
		material.base_color_texture,
		material.normal_texture,
		material.orm_texture,
		material.emissive_texture,
		material.parallax.and_then(|parallax| parallax.height_texture),
	]
	.into_iter()
	.flatten()
}

#[test]
fn everything_the_house_names_is_there() {
	let project = house();
	let registry = AssetRegistry::scan(&project).expect("scan the assets");
	assert!(registry.problems().is_empty(), "{:?}", registry.problems());
	let mut world = World::new("house");
	zenith_renderer::register_components(world.registry_mut());
	restore(&mut world, &project);
	let ecs = world.world_mut();

	let mut used = HashSet::new();
	for (name, model) in ecs.query::<(&Name, &Model)>().iter(ecs) {
		if builtin::mesh(model.mesh).is_none() {
			assert!(registry.path(model.mesh).is_some(), "{} has no mesh", name.name);
			used.insert(model.mesh);
		}
		assert!(registry.path(model.material).is_some(), "{} has no material", name.name);
		used.insert(model.material);
	}
	for (name, decal) in ecs.query::<(&Name, &Decal)>().iter(ecs) {
		assert!(registry.path(decal.material).is_some(), "{} has no material", name.name);
		used.insert(decal.material);
	}
	let materials: Vec<AssetId> = used.iter().copied().collect();
	for path in materials.iter().filter_map(|id| registry.path(*id)) {
		if !path.to_string().ends_with(".zenithmaterial") {
			continue;
		}
		let material = MaterialData::parse(&project.read_string(path).expect("read it")).expect("a material");
		for texture in textures(&material) {
			assert!(registry.path(texture).is_some(), "{path} has no texture {texture}");
			used.insert(texture);
		}
	}

	let mut names = Vec::new();
	let mut active = 0;
	for (name, camera, is_active, sky) in ecs.query::<(&Name, &Camera, &IsActive, &Environment)>().iter(ecs) {
		names.push(name.name.clone());
		active += u32::from(is_active.active);
		let graph = camera.graph.expect("a graph").0;
		assert!(registry.path(graph).is_some(), "{} has no graph", name.name);
		assert!(registry.path(sky.sky).is_some(), "{} has no sky", name.name);
		used.extend([graph, sky.sky]);
	}
	names.sort();
	assert_eq!(names, CAMERAS);
	assert_eq!(active, 1, "one camera draws, the others wait");

	let idle: Vec<String> = registry
		.iter()
		.filter(|(id, _)| !used.contains(id))
		.map(|(_, asset)| asset.path.to_string())
		.collect();
	assert!(idle.is_empty(), "nothing uses {idle:?}");
}

#[test]
fn a_project_brings_its_graphs_and_a_world_keeps_what_the_host_needs() {
	let Some(scene) = scene() else {
		return;
	};
	let world = scene.world.world();
	// `scene` has loaded a world, which clears the one before.
	assert!(world.contains_resource::<ProjectRes>());
	assert!(world.contains_resource::<PickRequest>());
	assert!(world.contains_resource::<PickResult>());
	assert!(world.contains_resource::<Outlined>());
	assert!(world.contains_resource::<DisplayScale>());

	let text = house()
		.read_string(&ZPath::new(GRAPH).expect("a path"))
		.expect("read the graph");
	let id = GraphId(GraphDesc::parse(&text).expect("a graph").uuid);
	let entry = world
		.resource::<Renderer>()
		.graphs()
		.get(id)
		.expect("the graph of the project");
	assert!(entry.compiled.is_some());
	let errors: Vec<_> = entry
		.diagnostics
		.iter()
		.filter(|found| found.severity == Severity::Error)
		.collect();
	assert!(errors.is_empty(), "{errors:?}");
}

/// The sun stands `height` degrees over the horizon, on the side it is on, and
/// the sky is made from it.
fn lower_the_sun(scene: &mut Scene, height: f32) {
	let ecs = scene.world.world_mut();
	for (mut place, _) in ecs.query::<(&mut Transform, &DirectionalLight)>().iter_mut(ecs) {
		let shines = place.orientation * Vec3::NEG_Z;
		let (down, along) = height.to_radians().sin_cos();
		let side = Vec3::new(shines.x, 0.0, shines.z).normalize() * along;
		place.orientation = Quat::from_rotation_arc(Vec3::NEG_Z, side - Vec3::Y * down);
	}
	let text = house()
		.read_string(&ZPath::new(GRAPH).expect("a path"))
		.expect("read the graph");
	let id = GraphId(GraphDesc::parse(&text).expect("a graph").uuid);
	edit_graph_of(scene, id, |desc| {
		let air = desc.add_node("zenith.atmosphere", [-480.0, -500.0]);
		for node in ["zenith.sky", "zenith.environment_light"] {
			let to = desc.nodes.iter().find(|found| found.pass == node).expect(node).id;
			desc.connect(SlotRef::new(air, "atmosphere"), SlotRef::new(to, "atmosphere"));
		}
	});
}

/// Writes `target/tmp/house-<camera>.png`:
///
/// ```text
/// cargo test -p zenith-renderer --test house -- --ignored --nocapture write_house_pictures
/// ```
///
/// The pictures of a finished stage are kept in `docs/pictures/house`. With
/// `HOUSE_GRAPH=editor` they are what the view of the editor shows, in
/// `house-<camera>-editor.png`; with `HOUSE_CAMERA=Room` only one is drawn;
/// with `HOUSE_COMPRESSION=off` the textures are not compressed;
/// `HOUSE_SUN=6` puts the sun 6 degrees over the horizon in a sky that is made
/// from it (`house-<camera>-sun.png`); `HOUSE_SCALE=67` draws the scene with 67
/// percent of the pixels a side (`house-<camera>-67.png`) and `HOUSE_SIZE=1080`
/// the picture with that many lines; `HOUSE_PASSES=all` tells the time of all
/// passes, not of the slowest.
#[test]
#[ignore = "writes pictures to look at"]
fn write_house_pictures() {
	let Some(mut scene) = scene() else {
		return;
	};
	let lines = std::env::var("HOUSE_SIZE").ok().and_then(|lines| lines.parse().ok());
	let lines: u32 = lines.unwrap_or(720);
	let size = (lines * 16 / 9, lines);
	let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp");
	std::fs::create_dir_all(folder).expect("the folder");
	let timings = GpuTimings::default();
	scene.world.world_mut().insert_resource(timings.clone());
	// A tenth of a second a frame: 240 frames are 4 seconds for a fast GPU, and
	// the exposure would still be on its way.
	scene.world.world_mut().resource_mut::<FrameClock>().step = Some(0.1);
	let editor = std::env::var("HOUSE_GRAPH").is_ok_and(|graph| graph == "editor");
	let only = std::env::var("HOUSE_CAMERA").ok();
	let plain = std::env::var("HOUSE_COMPRESSION").is_ok_and(|compression| compression == "off");
	let scale: u32 = std::env::var("HOUSE_SCALE")
		.ok()
		.and_then(|scale| scale.parse().ok())
		.unwrap_or(100);
	scene.world.world_mut().insert_resource(RenderSettings {
		texture_compression: !plain,
		render_scale: scale,
		..RenderSettings::default()
	});
	let sun: Option<f32> = std::env::var("HOUSE_SUN").ok().and_then(|height| height.parse().ok());
	if let Some(height) = sun {
		lower_the_sun(&mut scene, height);
	}
	let shown = if std::env::var("HOUSE_PASSES").is_ok_and(|passes| passes == "all") {
		usize::MAX
	} else {
		8
	};
	for (at, wanted) in (1..).zip(CAMERAS) {
		if only.as_ref().is_some_and(|only| !wanted.ends_with(only.as_str())) {
			continue;
		}
		let target = AssetId::from_bytes([at; 16]);
		let ecs = scene.world.world_mut();
		let mut cameras = ecs.query::<(Entity, &Name, &mut Camera, &mut IsActive)>();
		for (_, name, mut camera, mut is_active) in cameras.iter_mut(ecs) {
			is_active.active = name.name == wanted;
			if editor {
				camera.graph = Some(GraphId::EDITOR);
			}
			camera.target = CameraTarget::Texture {
				id: target,
				size: size.into(),
			};
		}
		let start = Instant::now();
		// Everything is loaded first, then the exposure and the TAA settle.
		scene.render_frames(2);
		let loading = |scene: &Scene| scene.world.world().resource::<GpuCache>().pending() > 0;
		while loading(&scene) {
			scene.render_frames(1);
		}
		let loaded = start.elapsed();
		timings.reset();
		for _ in 0..240 {
			scene.world.world_mut().resource_mut::<Time>().advance(1.0 / 60.0);
			scene.render_frames(1);
		}
		scene.wait_for_gpu();
		scene.target = scene
			.world
			.world()
			.resource::<RenderTargets>()
			.texture_target(target)
			.expect("the camera has drawn");
		let mut picture = image::RgbImage::new(size.0, size.1);
		for (pixel, color) in picture.pixels_mut().zip(scene.image()) {
			*pixel = image::Rgb([color[0], color[1], color[2]]);
		}
		let mut name = wanted.replace("Camera ", "").to_lowercase();
		if editor {
			name += "-editor";
		} else if sun.is_some() {
			name += "-sun";
		}
		if scale != 100 {
			name = format!("{name}-{scale}");
		}
		picture
			.save(format!("{folder}/house-{name}.png"))
			.expect("write the picture");
		let mut nodes = timings.averages();
		nodes.sort_by(|a, b| b.1.total_cmp(&a.1));
		eprintln!(
			"{wanted}: loaded in {:.1} s, the assets take {} MiB, the GPU {:.1} ms a frame",
			loaded.as_secs_f32(),
			scene.world.world().resource::<GpuCache>().memory() >> 20,
			nodes.iter().map(|(_, ms)| ms).sum::<f64>(),
		);
		for (node, ms) in nodes.iter().take(shown) {
			eprintln!("  {ms:6.2} ms  {node}");
		}
	}
}

/// Writes every debug view of the camera in `HOUSE_CAMERA` (`Room` if there is
/// none), two in a row, to `target/tmp/house-<camera>-debug.png`:
///
/// ```text
/// cargo test -p zenith-renderer --test house -- --ignored --nocapture write_house_debug_views
/// ```
#[test]
#[ignore = "writes pictures to look at"]
#[allow(clippy::cast_possible_truncation)] // ten small pictures
fn write_house_debug_views() {
	const SIZE: (u32, u32) = (896, 504);
	let Some(mut scene) = scene() else {
		return;
	};
	let timings = GpuTimings::default();
	scene.world.world_mut().insert_resource(timings.clone());
	let wanted = std::env::var("HOUSE_CAMERA").unwrap_or_else(|_| "Room".into());
	let target = AssetId::from_bytes([9; 16]);
	let ecs = scene.world.world_mut();
	let mut seen_by = None;
	for (entity, name, mut camera, mut is_active) in
		ecs.query::<(Entity, &Name, &mut Camera, &mut IsActive)>().iter_mut(ecs)
	{
		is_active.active = name.name.ends_with(&wanted);
		if is_active.active {
			seen_by = Some(entity);
		}
		camera.target = CameraTarget::Texture {
			id: target,
			size: SIZE.into(),
		};
	}
	let camera = seen_by.expect("the camera");
	scene.render_frames(2);
	while scene.world.world().resource::<GpuCache>().pending() > 0 {
		scene.render_frames(1);
	}
	scene.target = scene
		.world
		.world()
		.resource::<RenderTargets>()
		.texture_target(target)
		.expect("the camera has drawn");
	let mut sheet = image::RgbImage::new(SIZE.0 * 2 + 8, (SIZE.1 + 8) * DebugShow::ALL.len().div_ceil(2) as u32);
	for (i, show) in (0..).zip(DebugShow::ALL) {
		let view = match show {
			DebugShow::Depth => DebugView::new(show.clone()).with("high", 12.0),
			DebugShow::Lights => DebugView::new(show.clone()).with("high", 8.0),
			_ => show.clone().into(),
		};
		let ecs = scene.world.world_mut();
		ecs.resource_mut::<DebugViews>().set(ViewSource::Entity(camera), view);
		scene.render_frames(4);
		timings.reset();
		scene.render_frames(12);
		scene.wait_for_gpu();
		// For the velocity: the camera goes sideways, all in one frame.
		if show == DebugShow::Velocity {
			let mut place = scene.world.world_mut().get_mut::<Transform>(camera).expect("its place");
			place.position.x += 0.03;
			scene.render_frames(1);
		}
		let (left, top) = (i % 2 * (SIZE.0 + 8), i / 2 * (SIZE.1 + 8));
		for (at, color) in (0..).zip(scene.image()) {
			sheet.put_pixel(
				left + at % SIZE.0,
				top + at / SIZE.0,
				image::Rgb([color[0], color[1], color[2]]),
			);
		}
		let of = |name: &str| {
			let found = timings.averages().into_iter().filter(|(label, _)| label.contains(name));
			found.map(|(_, ms)| ms).sum::<f64>()
		};
		eprintln!(
			"{show:?}: {:.2} ms, the copy {:.2} ms",
			of("Debug View"),
			of("Debug Tap")
		);
	}
	let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp");
	std::fs::create_dir_all(folder).expect("the folder");
	let name = wanted.to_lowercase();
	sheet
		.save(format!("{folder}/house-{name}-debug.png"))
		.expect("write the picture");
}
