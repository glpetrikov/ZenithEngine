//! What the tests that draw a world into a texture share: a device (the tests
//! are skipped where there is no adapter), the sample project and a view that
//! looks at the origin from 4 units away.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic, dead_code)]

mod device;
mod turn;

use std::{path::Path, sync::Arc};

use bevy_ecs::schedule::Schedule;
pub use device::device;
use glam::{DVec3, Quat};
use turn::Turn;
use zenith_components::Transform;
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	ProjectRes, RenderSettings, Renderer,
	assets::{AssetId, AssetRegistry},
	components::{ClearMode, Model, Projection},
	extract::{ExtraViews, ExtractedView, ViewSource, ViewTarget},
	graph::{GraphDesc, GraphId, NodeId},
	install,
	targets::{RenderTargetId, RenderTargets},
	wgpu,
};

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
pub const SIZE: u32 = 64;

pub fn id_of(registry: &AssetRegistry, path: &str) -> AssetId {
	registry
		.id_of(&ZPath::new(path).expect("a valid path"))
		.unwrap_or_else(|| panic!("{path} is not an asset: {:?}", registry.problems()))
}

/// Changes the built-in graph.
pub fn edit_graph(scene: &mut Scene, change: impl FnOnce(&mut GraphDesc)) {
	edit_graph_of(scene, GraphId::BUILTIN, change);
}

/// Takes the nodes that measure the exposure out: the numbers of a test are
/// those of a sunny day, whatever else is in its picture.
pub fn fix_exposure(desc: &mut GraphDesc) {
	let nodes = |desc: &GraphDesc, pass: &str| -> Vec<NodeId> {
		let of_pass = desc.nodes.iter().filter(|node| node.pass == pass);
		of_pass.map(|node| node.id).collect()
	};
	for node in nodes(desc, "zenith.local_exposure") {
		let source = desc.links.iter().find(|link| link.to.0 == node && link.to.1 == "hdr");
		let source = source.expect("a picture for it").from.clone();
		for link in &mut desc.links {
			if link.from.0 == node {
				link.from = source.clone();
			}
		}
		desc.remove_node(node);
	}
	for node in nodes(desc, "zenith.auto_exposure") {
		desc.remove_node(node);
	}
}

/// Changes the graph `id`.
pub fn edit_graph_of(scene: &mut Scene, id: GraphId, change: impl FnOnce(&mut GraphDesc)) {
	let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
	let mut desc = renderer.graphs().get(id).expect("the graph").desc.clone();
	change(&mut desc);
	renderer.set_graph(desc);
}

pub fn set_param(desc: &mut GraphDesc, node: NodeId, name: &str, value: impl Into<serde_json::Value>) {
	desc.node_mut(node)
		.expect("the node is in the graph")
		.params
		.insert(name.into(), value.into());
}

/// Writes pictures of `size` pixels side by side to `target/tmp/<name>.png`,
/// for the tests that make them to be looked at.
#[allow(clippy::cast_possible_truncation)] // a few pictures
pub fn write_sheet(name: &str, size: (u32, u32), pictures: &[Vec<[u8; 4]>]) {
	let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp");
	std::fs::create_dir_all(folder).expect("the folder");
	let mut sheet = image::RgbImage::new((size.0 + 8) * pictures.len() as u32, size.1);
	for (i, picture) in (0..).zip(pictures) {
		for (at, p) in (0..).zip(picture) {
			sheet.put_pixel(
				i * (size.0 + 8) + at % size.0,
				at / size.0,
				image::Rgb([p[0], p[1], p[2]]),
			);
		}
	}
	sheet.save(format!("{folder}/{name}.png")).expect("write the picture");
}

/// How much farther out the corners of a six-sided disc of light are than its
/// sides: 1 for a circle, 1.15 for a hexagon with sharp edges. `width` is that
/// of the picture, `middle` the middle of the disc in it, and a corner of the
/// disc points to the right.
#[allow(
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss,
	clippy::cast_precision_loss
)] // places in a small picture
pub fn corners_to_sides(image: &[[u8; 4]], width: u32, middle: (f32, f32)) -> f32 {
	let read = |x: f32, y: f32| {
		// As light, not as the sRGB steps of the picture.
		let at = |x: f32, y: f32| (f32::from(image[y as usize * width as usize + x as usize][0]) / 255.0).powf(2.2);
		let (left, top) = (x.floor(), y.floor());
		let (right, low) = (x - left, y - top);
		let above = at(left + 1.0, top).mul_add(right, at(left, top) * (1.0 - right));
		let below = at(left + 1.0, top + 1.0).mul_add(right, at(left, top + 1.0) * (1.0 - right));
		below.mul_add(low, above * (1.0 - low))
	};
	// Where the light has fallen to half of what it is in the middle.
	let half = read(middle.0, middle.1) / 2.0;
	assert!(
		(0.02..0.49).contains(&half),
		"no disc at {middle:?}, or one too bright: {half}"
	);
	let edge = |degrees: f32| {
		let (sin, cos) = degrees.to_radians().sin_cos();
		let steps = (1..).map(|step| step as f32 * 0.1);
		let mut out = steps.take_while(|r| read(r.mul_add(cos, middle.0), r.mul_add(sin, middle.1)) > half);
		out.by_ref().last().unwrap_or(0.0)
	};
	let around = |first: f32| (0..6_u8).map(|i| edge(f32::from(i).mul_add(60.0, first))).sum::<f32>();
	around(0.0) / around(30.0)
}

/// A world with the sample project, a renderer, a target, and one view that
/// looks at the origin from 4 units away.
pub struct Scene {
	pub world: zenith_world::World,
	pub render: Schedule,
	pub target: RenderTargetId,
	pub cube: AssetId,
	pub material: AssetId,
	/// A material that blends.
	pub glass: AssetId,
	/// The project of a scene that has its own, until the test ends.
	folder: Option<tempfile::TempDir>,
	/// The last field: it is given back when all the others are gone.
	turn: Turn,
}

/// The sample project.
const SAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/Test");

impl Scene {
	pub fn new() -> Option<Self> {
		let Some((device, queue)) = device() else {
			eprintln!("no adapter: skipped");
			return None;
		};
		let project = Project::open(SAMPLE).expect("open the sample");
		let registry = AssetRegistry::scan(&project).expect("scan its assets");
		Some(Self::of(&device, queue, project, registry))
	}

	/// The same with a project in a temporary folder, which has the cube of the
	/// sample and what `fill` adds. `fill` gets a folder for its sources, too.
	pub fn with_own_assets(fill: impl FnOnce(&Project, &mut AssetRegistry, &Path)) -> Option<Self> {
		let Some((device, queue)) = device() else {
			eprintln!("no adapter: skipped");
			return None;
		};
		let folder = tempfile::tempdir().expect("a temporary folder");
		let root = folder.path().join("Game");
		let project = Project::create(&root).expect("make a project");
		let cube = root.join("Assets/Models/Cube");
		std::fs::create_dir_all(&cube).expect("a folder for the cube");
		for file in std::fs::read_dir(Path::new(SAMPLE).join("Assets/Models/Cube")).expect("the cube") {
			let file = file.expect("a file").path();
			std::fs::copy(&file, cube.join(file.file_name().expect("a name"))).expect("copy it");
		}
		let mut registry = AssetRegistry::scan(&project).expect("scan its assets");
		fill(&project, &mut registry, folder.path());
		registry.rescan(&project).expect("scan them again");
		let mut scene = Self::of(&device, queue, project, registry);
		scene.folder = Some(folder);
		Some(scene)
	}

	fn of(device: &wgpu::Device, queue: wgpu::Queue, project: Project, registry: AssetRegistry) -> Self {
		let turn = Turn::wait();
		let cube = id_of(&registry, "Assets://Models/Cube/cube.zenithmodel");
		let material = id_of(&registry, "Assets://Models/Cube/Brick.zenithmaterial");
		let glass = id_of(&registry, "Assets://Models/Cube/Glass.zenithmaterial");

		let mut world = zenith_world::World::new("w");
		install(
			&mut world,
			Renderer::from_device(device.clone(), queue, FORMAT),
			RenderSettings::default(),
		);
		let target = world
			.world_mut()
			.resource_mut::<RenderTargets>()
			.create(device, (SIZE, SIZE), FORMAT);
		world.world_mut().insert_resource(ProjectRes(Arc::new(project)));
		world.world_mut().insert_resource(registry);
		world.world_mut().resource_mut::<ExtraViews>().0.push(ExtractedView {
			source: ViewSource::Host(1),
			position: DVec3::new(0.0, 0.0, 4.0),
			rotation: Quat::IDENTITY,
			projection: Projection::default(),
			target: ViewTarget::Target(target),
			viewport: None,
			order: 0,
			clear: ClearMode::default(),
			graph: None,
			environment: None,
		});
		let mut scene = Self {
			world,
			render: zenith_renderer::schedule(),
			target,
			cube,
			material,
			glass,
			folder: None,
			turn,
		};
		// The tests run side by side, each with maps of its own: ones of
		// the size of a game would fill the memory of the GPU.
		edit_graph(&mut scene, |desc| {
			fix_exposure(desc);
			for node in &mut desc.nodes {
				if node.pass == "zenith.shadow" || node.pass == "zenith.light_shadows" {
					node.params.insert("size".into(), 1024.into());
				}
			}
		});
		scene
	}

	pub fn spawn_cube(&mut self, position: DVec3) {
		self.spawn_box(position, DVec3::ONE);
	}

	/// A cube stretched to `scale`.
	pub fn spawn_box(&mut self, position: DVec3, scale: DVec3) {
		self.spawn_box_of(self.material, position, scale);
	}

	/// A cube of `material` stretched to `scale`.
	pub fn spawn_box_of(&mut self, material: AssetId, position: DVec3, scale: DVec3) {
		let model = Model {
			mesh: self.cube,
			material,
		};
		let transform = Transform {
			position,
			scale,
			..Transform::default()
		};
		self.world.world_mut().spawn((model, transform));
	}

	/// A cube of glass (it blends) stretched to `scale`.
	pub fn spawn_glass(&mut self, position: DVec3, scale: DVec3) {
		self.spawn_box_of(self.glass, position, scale);
	}

	/// Frames until the assets have loaded (the cache loads a few a frame).
	pub fn render_frames(&mut self, frames: usize) {
		for _ in 0..frames {
			self.render.run(self.world.world_mut());
		}
	}

	/// Waits until the GPU has done everything submitted, so the callbacks of
	/// the readbacks have been called.
	pub fn wait_for_gpu(&self) {
		drop(
			self.world
				.world()
				.resource::<Renderer>()
				.device()
				.poll(wgpu::PollType::wait_indefinitely()),
		);
	}

	pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
		let renderer = self.world.world().resource::<Renderer>();
		let target = self
			.world
			.world()
			.resource::<RenderTargets>()
			.get(self.target)
			.expect("the target");
		let device = renderer.device();
		let buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("read back"),
			size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
			usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
			mapped_at_creation: false,
		});
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
		let mut source = target.texture.as_image_copy();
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
}

impl Scene {
	/// Every pixel of the target, row by row.
	pub fn image(&self) -> Vec<[u8; 4]> {
		let renderer = self.world.world().resource::<Renderer>();
		let target = self
			.world
			.world()
			.resource::<RenderTargets>()
			.get(self.target)
			.expect("the target");
		let device = renderer.device();
		let (width, height) = target.size;
		// A row of pixels has to be a multiple of the alignment of the copy.
		let row = width * 4;
		assert_eq!(row % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0, "the rows are padded");
		let buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("read back"),
			size: u64::from(row * height),
			usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
			mapped_at_creation: false,
		});
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
		encoder.copy_texture_to_buffer(
			target.texture.as_image_copy(),
			wgpu::TexelCopyBufferInfo {
				buffer: &buffer,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(row),
					rows_per_image: Some(height),
				},
			},
			wgpu::Extent3d {
				width,
				height,
				depth_or_array_layers: 1,
			},
		);
		renderer.queue().submit([encoder.finish()]);
		buffer.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
		device
			.poll(wgpu::PollType::wait_indefinitely())
			.expect("wait for the GPU");
		let bytes = buffer.get_mapped_range(..).expect("read the buffer");
		bytes.as_chunks::<4>().0.to_vec()
	}

	/// Draws into a texture of `size` pixels from now on.
	pub fn resize(&mut self, size: (u32, u32)) {
		let device = self.world.world().resource::<Renderer>().device().clone();
		self.target = self
			.world
			.world_mut()
			.resource_mut::<RenderTargets>()
			.create(&device, size, FORMAT);
		self.world.world_mut().resource_mut::<ExtraViews>().0[0].target = ViewTarget::Target(self.target);
	}

	/// Puts the camera at `position`, turned by `yaw`, then `pitch`.
	pub fn look(&mut self, position: DVec3, yaw: f32, pitch: f32) {
		let mut extra = self.world.world_mut().resource_mut::<ExtraViews>();
		extra.0[0].position = position;
		extra.0[0].rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
	}

	/// Looks at the origin from above and behind, with `graph`.
	pub fn look_from_above(&mut self, graph: Option<zenith_renderer::graph::GraphId>) {
		let mut extra = self.world.world_mut().resource_mut::<ExtraViews>();
		extra.0[0].position = DVec3::new(0.0, 2.0, 4.0);
		extra.0[0].rotation = Quat::from_rotation_x(-0.45);
		extra.0[0].graph = graph;
	}
}
