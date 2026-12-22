//! The depth pre-pass and the thin G-buffer, multisampling and the render
//! scale, in the built-in graph.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Mutex;

use common::{SIZE, Scene};
use glam::DVec3;
use zenith_components::Transform;
use zenith_error::ZResult;
use zenith_renderer::{
	RenderSettings, Renderer,
	graph::{
		ExecContext, GraphId, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext, RenderPass,
		SlotKind, SlotRef,
	},
	wgpu,
};

/// The textures the probe was given.
static SEEN: Mutex<Vec<(String, wgpu::Texture)>> = Mutex::new(Vec::new());
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Sits in the chain of the picture and keeps the G-buffer it is given.
#[derive(Default)]
struct Probe;

impl RenderPass for Probe {
	fn describe() -> PassDesc {
		PassDesc::new("test.probe", "Probe", PassCategory::Post)
			.input(InputDesc::read("normal", SlotKind::Color).optional())
			.input(InputDesc::read("velocity", SlotKind::Color).optional())
			.input(InputDesc::read("entity_id", SlotKind::Color).optional())
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		seen.clear();
		for slot in ["normal", "velocity", "entity_id"] {
			if let Some(view) = ctx.texture(slot) {
				seen.push((slot.to_owned(), view.texture().clone()));
			}
		}
		PassAction::Run
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

/// Puts the probe in the chain of the picture, reading the G-buffer.
fn with_probe(scene: &mut Scene, slots: &[&str]) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	renderer.passes_mut().register::<Probe>();
	let mut desc = renderer
		.graphs()
		.get(GraphId::BUILTIN)
		.expect("the built-in graph")
		.desc
		.clone();
	let id_of = |desc: &zenith_renderer::graph::GraphDesc, pass: &str| {
		desc.nodes
			.iter()
			.find(|node| node.pass == pass)
			.map_or_else(|| panic!("no {pass}"), |node| node.id)
	};
	let (sprites, resolve, prepass) = (
		id_of(&desc, "zenith.sprites"),
		id_of(&desc, "zenith.resolve"),
		id_of(&desc, "zenith.depth_prepass"),
	);
	let probe = desc.add_node("test.probe", [0.0, 0.0]);
	desc.connect(SlotRef::new(sprites, "color"), SlotRef::new(probe, "color"));
	desc.connect(SlotRef::new(probe, "color"), SlotRef::new(resolve, "color"));
	for slot in slots {
		desc.connect(SlotRef::new(prepass, *slot), SlotRef::new(probe, *slot));
	}
	renderer.set_graph(desc);
}

/// The four bytes of the pixel (`x`, `y`) of a texture of 4 bytes a pixel.
fn texel(scene: &Scene, texture: &wgpu::Texture, x: u32, y: u32) -> [u8; 4] {
	let renderer = scene.world.world().resource::<Renderer>();
	let device = renderer.device();
	let buffer = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("read back"),
		size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
		usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
		mapped_at_creation: false,
	});
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
	let mut source = texture.as_image_copy();
	source.origin = wgpu::Origin3d { x, y, z: 0 };
	encoder.copy_texture_to_buffer(
		source,
		wgpu::TexelCopyBufferInfo {
			buffer: &buffer,
			layout: wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
				rows_per_image: Some(1),
			},
		},
		wgpu::Extent3d {
			width: 1,
			height: 1,
			depth_or_array_layers: 1,
		},
	);
	renderer.queue().submit([encoder.finish()]);
	buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
	device
		.poll(wgpu::PollType::wait_indefinitely())
		.expect("wait for the GPU");
	let bytes = buffer.get_mapped_range(..4).expect("read the buffer");
	[bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn seen(name: &str) -> Option<wgpu::Texture> {
	SEEN.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.iter()
		.find(|(slot, _)| slot == name)
		.map(|(_, texture)| texture.clone())
}

#[test]
fn the_picture_is_the_same_with_and_without_the_pre_pass() {
	let Some(mut with) = Scene::new() else {
		return;
	};
	with.spawn_cube(DVec3::ZERO);
	with.spawn_cube(DVec3::new(0.0, 0.0, -2.0));
	with.render_frames(30);

	let Some(mut without) = Scene::new() else {
		return;
	};
	without.spawn_cube(DVec3::ZERO);
	without.spawn_cube(DVec3::new(0.0, 0.0, -2.0));
	{
		let mut renderer = without.world.world_mut().resource_mut::<Renderer>();
		let mut desc = renderer
			.graphs()
			.get(GraphId::BUILTIN)
			.expect("the built-in graph")
			.desc
			.clone();
		let prepass = desc
			.nodes
			.iter()
			.find(|node| node.pass == "zenith.depth_prepass")
			.map(|node| node.id)
			.expect("the pre-pass");
		desc.remove_node(prepass);
		renderer.set_graph(desc);
	}
	without.render_frames(30);
	assert_eq!(with.image(), without.image());
}

#[test]
fn the_g_buffer_is_made_only_for_what_is_read() {
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	with_probe(&mut scene, &["entity_id"]);
	scene.render_frames(30);
	assert!(seen("entity_id").is_some());
	assert!(seen("normal").is_none(), "nobody reads it: it is not made");
	assert!(seen("velocity").is_none());
}

#[test]
fn the_g_buffer_has_the_entity_the_normal_and_the_velocity_of_each_pixel() {
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	with_probe(&mut scene, &["normal", "velocity", "entity_id"]);
	scene.render_frames(30);
	let middle = (SIZE / 2, SIZE / 2);
	let corner = (1, 1);

	let entity = seen("entity_id").expect("entity_id");
	let id = u32::from_le_bytes(texel(&scene, &entity, middle.0, middle.1));
	assert!(id > 0, "the cube is there");
	assert_eq!(
		u32::from_le_bytes(texel(&scene, &entity, corner.0, corner.1)),
		0,
		"nothing in the corner"
	);

	// The face looks at the camera: the normal is (0, 0, 1) in view space, the
	// middle of the octahedron.
	let normal = seen("normal").expect("normal");
	let packed = u32::from_le_bytes(texel(&scene, &normal, middle.0, middle.1));
	let (x, y) = (
		f64::from(packed & 1023) / 1023.0,
		f64::from((packed >> 10) & 1023) / 1023.0,
	);
	assert!(
		(x - 0.5).abs() < 0.01 && (y - 0.5).abs() < 0.01,
		"octahedral ({x}, {y})"
	);

	// Still: no velocity.
	let velocity = seen("velocity").expect("velocity");
	// (A zero may carry a sign.)
	let still = texel(&scene, &velocity, middle.0, middle.1);
	assert!(
		still
			.as_chunks::<2>()
			.0
			.iter()
			.all(|half| u16::from_le_bytes(*half) << 1 == 0),
		"{still:?}"
	);

	// Moved to the right: the pixel moves right.
	let mut query = scene.world.world_mut().query::<&mut Transform>();
	for mut transform in query.iter_mut(scene.world.world_mut()) {
		transform.position.x += 0.1;
	}
	scene.render_frames(1);
	let velocity = seen("velocity").expect("velocity");
	let [low, high, _, _] = texel(&scene, &velocity, middle.0, middle.1);
	let x = u16::from_le_bytes([low, high]);
	assert!(x != 0 && x & 0x8000 == 0, "a positive velocity in x: {x:#06x}");
}

#[test]
fn a_still_thing_far_from_the_origin_has_no_velocity() {
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(mut scene) = Scene::new() else {
		return;
	};
	let far = DVec3::new(1.0e7 + 0.3, 1234.567, -1.0e7 + 0.7);
	scene.spawn_cube(far);
	scene.look(far + DVec3::new(0.2, 0.3, 3.1), 0.05, -0.1);
	with_probe(&mut scene, &["velocity"]);
	scene.render_frames(30);
	let velocity = seen("velocity").expect("velocity");
	for (x, y) in [
		(SIZE / 2, SIZE / 2),
		(SIZE / 2 - 9, SIZE / 2 + 7),
		(SIZE / 2 + 8, SIZE / 2 - 5),
	] {
		let still = texel(&scene, &velocity, x, y);
		assert!(
			still
				.as_chunks::<2>()
				.0
				.iter()
				.all(|half| u16::from_le_bytes(*half) << 1 == 0),
			"at {x}, {y}: {still:?}"
		);
	}
}

#[test]
fn multisampling_smooths_the_edges_and_keeps_the_middle() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.look_from_above(None);
	scene.render_frames(30);
	let sharp = scene.image();

	scene.world.world_mut().insert_resource(RenderSettings {
		msaa: 4,
		..RenderSettings::default()
	});
	scene.render_frames(2);
	let smooth = scene.image();
	let middle = (SIZE * SIZE / 2 + SIZE / 2) as usize;
	assert_eq!(sharp[middle], smooth[middle], "inside the cube nothing changes");
	let different = sharp.iter().zip(&smooth).filter(|(a, b)| a != b).count();
	assert!(different > 10, "the edges are blended: {different} pixels differ");
}

#[test]
fn the_picture_is_drawn_at_another_scale() {
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	scene.render_frames(30);
	// The mean of a square in the middle: one pixel of the bricks is another
	// one at another scale.
	let middle = |image: &[[u8; 4]]| {
		let size = SIZE as usize;
		let side = size / 2 - 4..size / 2 + 4;
		[0, 1, 2].map(|channel| {
			let sum: u32 = side
				.clone()
				.flat_map(|y| side.clone().map(move |x| y * size + x))
				.map(|at| u32::from(image[at][channel]))
				.sum();
			sum / 64
		})
	};
	let plain = middle(&scene.image());
	for scale in [50, 200] {
		scene.world.world_mut().insert_resource(RenderSettings {
			render_scale: scale,
			..RenderSettings::default()
		});
		scene.render_frames(2);
		let scaled = middle(&scene.image());
		assert!(
			(0..3).all(|i| scaled[i].abs_diff(plain[i]) < 12),
			"scale {scale}: the middle of the cube is the same, {scaled:?} and {plain:?}"
		);
	}
}

/// Like `with_probe`, but the probe sits after `zenith.resolve` and reads the
/// resolved G-buffer: the pre-pass is linked to the resolve pass, and the
/// resolved textures to the probe.
fn with_resolved_probe(scene: &mut Scene, slots: &[&str]) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	renderer.passes_mut().register::<Probe>();
	let mut desc = renderer
		.graphs()
		.get(GraphId::BUILTIN)
		.expect("the built-in graph")
		.desc
		.clone();
	let id_of = |desc: &zenith_renderer::graph::GraphDesc, pass: &str| {
		desc.nodes
			.iter()
			.find(|node| node.pass == pass)
			.map_or_else(|| panic!("no {pass}"), |node| node.id)
	};
	let (resolve, prepass, tonemap) = (
		id_of(&desc, "zenith.resolve"),
		id_of(&desc, "zenith.depth_prepass"),
		id_of(&desc, "zenith.tonemap"),
	);
	let probe = desc.add_node("test.probe", [0.0, 0.0]);
	desc.connect(SlotRef::new(resolve, "resolved_color"), SlotRef::new(probe, "color"));
	desc.connect(SlotRef::new(probe, "color"), SlotRef::new(tonemap, "hdr"));
	for slot in slots {
		desc.connect(SlotRef::new(prepass, *slot), SlotRef::new(resolve, *slot));
		desc.connect(
			SlotRef::new(resolve, format!("resolved_{slot}")),
			SlotRef::new(probe, *slot),
		);
	}
	renderer.set_graph(desc);
}

/// Every texel of a texture of 4 bytes a pixel and a row of `SIZE` pixels, as
/// numbers.
fn all_ids(scene: &Scene, texture: &wgpu::Texture) -> Vec<u32> {
	let renderer = scene.world.world().resource::<Renderer>();
	let device = renderer.device();
	let row = SIZE * 4;
	assert_eq!(row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0, "rows need no padding");
	let buffer = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("read back"),
		size: u64::from(row * SIZE),
		usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
		mapped_at_creation: false,
	});
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
	encoder.copy_texture_to_buffer(
		texture.as_image_copy(),
		wgpu::TexelCopyBufferInfo {
			buffer: &buffer,
			layout: wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(row),
				rows_per_image: Some(SIZE),
			},
		},
		wgpu::Extent3d {
			width: SIZE,
			height: SIZE,
			depth_or_array_layers: 1,
		},
	);
	renderer.queue().submit([encoder.finish()]);
	buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
	device
		.poll(wgpu::PollType::wait_indefinitely())
		.expect("wait for the GPU");
	let bytes = buffer.get_mapped_range(..).expect("read the buffer");
	bytes
		.as_chunks::<4>()
		.0
		.iter()
		.map(|chunk| u32::from_le_bytes(*chunk))
		.collect()
}

/// With 4 samples a pixel on the edge of an object takes the id of one of the
/// objects there, not a mix of them.
#[test]
fn multisampled_entity_ids_on_an_edge_are_the_id_of_one_object_not_a_mix() {
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(mut scene) = Scene::new() else {
		return;
	};
	// Two cubes that overlap on the screen, so there are edges between them
	// as well as against the background.
	scene.spawn_cube(DVec3::new(-0.4, 0.0, 0.0));
	scene.spawn_box(DVec3::new(0.45, 0.17, -0.6), DVec3::new(1.0, 1.3, 1.0));
	let expected: Vec<u32> = {
		let world = scene.world.world_mut();
		let mut query = world.query::<(bevy_ecs::entity::Entity, &zenith_components::Transform)>();
		query.iter(world).map(|(entity, _)| entity.index_u32() + 1).collect()
	};
	assert_eq!(expected.len(), 2);
	scene.world.world_mut().insert_resource(RenderSettings {
		msaa: 4,
		..RenderSettings::default()
	});
	with_resolved_probe(&mut scene, &["entity_id", "normal", "velocity"]);
	scene.render_frames(30);

	let entity = seen("entity_id").expect("entity_id");
	assert_eq!(entity.sample_count(), 1, "the resolved texture has one sample");
	let ids = all_ids(&scene, &entity);
	let mut found: Vec<u32> = ids.iter().copied().filter(|id| *id != 0).collect();
	found.sort_unstable();
	found.dedup();
	let mut want = expected;
	want.sort_unstable();
	assert_eq!(found, want, "only the ids of the two cubes, both of them: {found:?}");
	assert!(ids.contains(&0), "the background has none");

	// The rest of the G-buffer is resolved to one sample too.
	let normal = seen("normal").expect("normal");
	assert_eq!(normal.sample_count(), 1);
	let velocity = seen("velocity").expect("velocity");
	assert_eq!(velocity.sample_count(), 1);
}

/// Without multisampling the resolved G-buffer is a copy.
#[test]
fn the_resolved_g_buffer_is_a_copy_without_multisampling() {
	let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(mut scene) = Scene::new() else {
		return;
	};
	scene.spawn_cube(DVec3::ZERO);
	with_resolved_probe(&mut scene, &["entity_id"]);
	scene.render_frames(30);
	let ids = all_ids(&scene, &seen("entity_id").expect("entity_id"));
	assert!(
		ids[(SIZE * SIZE / 2 + SIZE / 2) as usize] > 0,
		"the cube is in the middle"
	);
	assert_eq!(ids[0], 0, "and nothing in the corner");
}
