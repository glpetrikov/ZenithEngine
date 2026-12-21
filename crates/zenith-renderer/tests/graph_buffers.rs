//! What stage 13 adds to the render graph: compute passes, buffer slots,
//! textures that stay from frame to frame, textures made only when they are
//! read, and multisampled ones. Running needs a GPU and is skipped without
//! one.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Mutex;

use bevy_ecs::world::World;
use serde_json::Map;
use zenith_error::ZResult;
use zenith_renderer::{
	CacheSettings, GpuCache, RenderSettings,
	assets::AssetId,
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		BufferDesc, BufferSize, CompiledGraph, ExecContext, Frame, GraphDesc, InitContext, InputDesc, NodeDesc, NodeId,
		OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc, PassRegistry, PrepareContext, RenderPass,
		SlotKind, SlotRef, TextureDesc, TexturePool, ViewInfo, ViewKey, compile, desc::LinkDesc,
	},
	wgpu,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// What the passes of a test tell the test (a pass is made by the registry,
/// so it cannot be handed anything).
static SEEN: Mutex<Seen> = Mutex::new(Seen::new());

#[derive(Default)]
struct Seen {
	buffer: Option<wgpu::Buffer>,
	buffer_size: Option<u64>,
	/// For each frame: is there a texture of last frame, and the view of the
	/// one written.
	history: Vec<(bool, Option<wgpu::TextureView>)>,
	side: Vec<bool>,
	samples: Vec<u32>,
}

impl Seen {
	const fn new() -> Self {
		Self {
			buffer: None,
			buffer_size: None,
			history: Vec::new(),
			side: Vec::new(),
			samples: Vec::new(),
		}
	}
}

fn seen() -> std::sync::MutexGuard<'static, Seen> {
	SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The tests share `SEEN`: one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
	let guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	*seen() = Seen::new();
	guard
}

const FILL: &str = "
@group(0) @binding(0) var<storage, read_write> data: array<u32>;
@compute @workgroup_size(8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x < arrayLength(&data)) {
		data[id.x] = id.x * 3u + 7u;
	}
}
";

const fn storage_layout() -> [wgpu::BindGroupLayoutEntry; 1] {
	[wgpu::BindGroupLayoutEntry {
		binding: 0,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only: false },
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		count: None,
	}]
}

/// A compute pass that creates a buffer of `count` numbers and fills it.
#[derive(Default)]
struct Fill {
	pipeline: Option<ComputePipelineId>,
	layout: Option<LayoutId>,
	group: Option<wgpu::BindGroup>,
	count: u32,
}

impl RenderPass for Fill {
	fn describe() -> PassDesc {
		PassDesc::new("test.fill", "Fill", PassCategory::Compute)
			.output(OutputDesc::create_buffer(
				"numbers",
				BufferDesc {
					size: BufferSize::FromParam {
						name: "count".into(),
						stride: 4,
					},
				},
			))
			.param(ParamDesc::int("count", 64))
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.count = u32::try_from(params.int("count").unwrap_or(64)).unwrap_or(1);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let shader = ctx.cache.shader("test/fill", FILL);
		let layout = ctx.cache.layout(&storage_layout());
		self.layout = Some(layout);
		self.pipeline = Some(ctx.cache.compute_pipeline(&ComputeKey {
			shader,
			entry: "main",
			layouts: vec![layout],
		}));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let (Some(layout), Some(buffer)) = (self.layout, ctx.buffer("numbers").cloned()) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout).cloned() else {
			return PassAction::Skip;
		};
		self.group = Some(ctx.bind_group(
			&layout,
			&[wgpu::BindGroupEntry {
				binding: 0,
				resource: buffer.as_entire_binding(),
			}],
		));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let (Some(pipeline), Some(group)) = (self.pipeline, &self.group) else {
			return Ok(());
		};
		let Some(pipeline) = ctx.cache.get_compute_pipeline(pipeline) else {
			return Ok(());
		};
		let mut pass = ctx.begin_compute_pass("fill");
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.dispatch_workgroups(self.count.div_ceil(8), 1, 1);
		Ok(())
	}
}

/// Ends the graph and keeps the buffer it is given.
#[derive(Default)]
struct Keep;

impl RenderPass for Keep {
	fn describe() -> PassDesc {
		PassDesc::new("test.keep", "Keep", PassCategory::Output).input(InputDesc::read("numbers", SlotKind::Buffer))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let buffer = ctx.buffer("numbers").cloned();
		let mut seen = seen();
		seen.buffer_size = buffer.as_ref().map(wgpu::Buffer::size);
		seen.buffer = buffer;
		PassAction::Run
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

const PLAIN: TextureDesc = TextureDesc::view(FORMAT);

/// Makes a texture that stays from frame to frame, and says if it had last
/// frame's.
#[derive(Default)]
struct Remember;

impl RenderPass for Remember {
	fn describe() -> PassDesc {
		PassDesc::new("test.remember", "Remember", PassCategory::Post).output(OutputDesc::create(
			"memory",
			SlotKind::Color,
			PLAIN.with_history(),
		))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let last = ctx.history_texture("memory").is_some();
		let this = ctx.texture("memory").cloned();
		seen().history.push((last, this));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		drop(ctx.begin_render_pass("remember", &[("memory", wgpu::Color::BLACK)], None));
		Ok(())
	}
}

/// Ends the graph; reads the texture of `Remember` if it is linked.
#[derive(Default)]
struct End;

impl RenderPass for End {
	fn describe() -> PassDesc {
		PassDesc::new("test.end", "End", PassCategory::Post)
			.input(InputDesc::read("memory", SlotKind::Color).optional())
			.input(InputDesc::read("side", SlotKind::Color).optional())
			.input(InputDesc::read("scene", SlotKind::Color).optional())
			.output(OutputDesc::create("target", SlotKind::Color, TextureDesc::VIEW_TARGET))
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

/// Ends the graph on the target of the view.
#[derive(Default)]
struct Output;

impl RenderPass for Output {
	fn describe() -> PassDesc {
		PassDesc::new("test.output", "Output", PassCategory::Output).input(InputDesc::read("color", SlotKind::Color))
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

/// A texture on the side that is made only when somebody reads it, and a
/// multisampled one.
#[derive(Default)]
struct Sides;

impl RenderPass for Sides {
	fn describe() -> PassDesc {
		PassDesc::new("test.sides", "Sides", PassCategory::Geometry)
			.output(OutputDesc::create("side", SlotKind::Color, PLAIN.with_lazy()))
			.output(OutputDesc::create("scene", SlotKind::Color, PLAIN.with_msaa()))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut seen = seen();
		seen.side.push(ctx.texture("side").is_some());
		seen.samples.push(ctx.texture_samples("scene").unwrap_or(0));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		drop(ctx.begin_render_pass("scene", &[("scene", wgpu::Color::BLACK)], None));
		Ok(())
	}
}

fn passes() -> PassRegistry {
	let mut passes = PassRegistry::new();
	passes.register::<Fill>();
	passes.register::<Keep>();
	passes.register::<Remember>();
	passes.register::<End>();
	passes.register::<Sides>();
	passes.register::<Output>();
	passes
}

fn graph(nodes: &[(u32, &str)], links: &[((u32, &str), (u32, &str))]) -> GraphDesc {
	let mut graph = GraphDesc::new(AssetId::generate().expect("an id"), "test");
	graph.nodes = nodes
		.iter()
		.map(|&(id, pass)| NodeDesc {
			id: NodeId(id),
			pass: pass.into(),
			params: Map::new(),
			editor: None,
			extra: Map::new(),
		})
		.collect();
	graph.links = links
		.iter()
		.map(|&((from, output), (to, input))| LinkDesc {
			from: SlotRef::new(NodeId(from), output),
			to: SlotRef::new(NodeId(to), input),
		})
		.collect();
	graph
}

struct Gpu {
	device: wgpu::Device,
	queue: wgpu::Queue,
	cache: GpuCache,
	pool: TexturePool,
	world: World,
	target: wgpu::TextureView,
	frame: u64,
}

impl Gpu {
	fn new() -> Option<Self> {
		let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
		let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
		let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
			label: Some("test device"),
			required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
			..Default::default()
		}))
		.ok()?;
		let target = device
			.create_texture(&wgpu::TextureDescriptor {
				label: Some("target"),
				size: wgpu::Extent3d {
					width: 8,
					height: 8,
					depth_or_array_layers: 1,
				},
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: FORMAT,
				usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
				view_formats: &[],
			})
			.create_view(&wgpu::TextureViewDescriptor::default());
		Some(Self {
			cache: GpuCache::new(&device, &queue, CacheSettings::default()),
			device,
			queue,
			pool: TexturePool::new(),
			world: World::new(),
			target,
			frame: 0,
		})
	}

	fn run(&mut self, graph: &mut CompiledGraph) {
		self.frame += 1;
		let mut encoder = self
			.device
			.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
		let view = ViewInfo {
			key: ViewKey(1),
			target: &self.target,
			target_format: FORMAT,
			target_size: (8, 8),
			viewport: None,
			clear: None,
		};
		let mut frame = Frame {
			device: &self.device,
			queue: &self.queue,
			cache: &mut self.cache,
			world: &self.world,
			pool: &mut self.pool,
			encoder: &mut encoder,
			number: self.frame,
			timer: None,
		};
		graph.run(&mut frame, &view);
		self.pool.end_frame(self.frame);
		self.queue.submit([encoder.finish()]);
	}

	/// The numbers in a buffer of the GPU.
	fn read(&self, buffer: &wgpu::Buffer) -> Vec<u32> {
		let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("read back"),
			size: buffer.size(),
			usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
			mapped_at_creation: false,
		});
		let mut encoder = self
			.device
			.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
		encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, buffer.size());
		self.queue.submit([encoder.finish()]);
		staging.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
		self.device
			.poll(wgpu::PollType::wait_indefinitely())
			.expect("wait for the GPU");
		let bytes = staging.get_mapped_range(..).expect("read the buffer");
		bytes
			.as_chunks::<4>()
			.0
			.iter()
			.map(|chunk| u32::from_le_bytes(*chunk))
			.collect()
	}
}

#[test]
fn a_compute_pass_fills_a_buffer_the_next_pass_gets() {
	let _guard = one_at_a_time();
	let Some(mut gpu) = Gpu::new() else {
		return;
	};
	let mut desc = graph(
		&[(1, "test.fill"), (2, "test.keep")],
		&[((1, "numbers"), (2, "numbers"))],
	);
	if let Some(node) = desc.node_mut(NodeId(1)) {
		node.params.insert("count".into(), 100.into());
	}
	let mut compiled = compile(&desc, &passes()).expect("it compiles");
	gpu.run(&mut compiled);
	let (buffer, size) = {
		let seen = seen();
		(seen.buffer.clone().expect("a buffer"), seen.buffer_size)
	};
	assert_eq!(
		size,
		Some(400),
		"100 numbers: the size is the parameter times the stride"
	);
	let numbers = gpu.read(&buffer);
	assert_eq!(numbers.len(), 100);
	assert_eq!(numbers[0], 7);
	assert_eq!(numbers[99], 99 * 3 + 7);
	assert_eq!(gpu.pool.buffer_count(), 1);
	gpu.run(&mut compiled);
	assert_eq!(gpu.pool.buffer_count(), 1, "the buffer is taken from the pool again");
}

#[test]
fn a_buffer_cannot_be_linked_to_a_texture_input() {
	let desc = graph(
		&[(1, "test.fill"), (2, "test.end"), (3, "test.output")],
		&[((1, "numbers"), (2, "memory")), ((2, "target"), (3, "color"))],
	);
	let compiled = compile(&desc, &passes()).expect("it compiles, without the link");
	assert!(
		compiled
			.diagnostics()
			.iter()
			.any(|d| d.message.contains("link is dropped")),
		"{:?}",
		compiled.diagnostics()
	);
}

#[test]
fn a_texture_with_history_gives_the_last_frame_and_swaps() {
	let _guard = one_at_a_time();
	let Some(mut gpu) = Gpu::new() else {
		return;
	};
	let desc = graph(
		&[(1, "test.remember"), (2, "test.end"), (3, "test.output")],
		&[((1, "memory"), (2, "memory")), ((2, "target"), (3, "color"))],
	);
	let mut compiled = compile(&desc, &passes()).expect("it compiles");
	for _ in 0..4 {
		gpu.run(&mut compiled);
	}
	let seen = seen();
	let had_last: Vec<bool> = seen.history.iter().map(|(last, _)| *last).collect();
	assert_eq!(had_last, [false, true, true, true], "no last frame the first time");
	let written: Vec<_> = seen.history.iter().map(|(_, view)| view.clone()).collect();
	drop(seen);
	assert_eq!(written[0], written[2], "the two swap every frame");
	assert_eq!(written[1], written[3]);
	assert_ne!(written[0], written[1]);
}

#[test]
fn a_lazy_texture_is_made_only_when_it_is_read() {
	let _guard = one_at_a_time();
	let Some(mut gpu) = Gpu::new() else {
		return;
	};
	let unread = graph(
		&[(1, "test.sides"), (2, "test.end"), (3, "test.output")],
		&[((1, "scene"), (2, "scene")), ((2, "target"), (3, "color"))],
	);
	let mut compiled = compile(&unread, &passes()).expect("it compiles");
	gpu.run(&mut compiled);
	let textures = gpu.pool.len();
	let read = graph(
		&[(1, "test.sides"), (2, "test.end"), (3, "test.output")],
		&[
			((1, "scene"), (2, "scene")),
			((1, "side"), (2, "side")),
			((2, "target"), (3, "color")),
		],
	);
	let mut compiled = compile(&read, &passes()).expect("it compiles");
	gpu.run(&mut compiled);
	assert_eq!(seen().side, [false, true]);
	assert!(gpu.pool.len() > textures, "the side texture is in the pool now");
}

#[test]
fn a_multisampled_texture_has_the_samples_of_the_setting() {
	let _guard = one_at_a_time();
	let Some(mut gpu) = Gpu::new() else {
		return;
	};
	let desc = graph(
		&[(1, "test.sides"), (2, "test.end"), (3, "test.output")],
		&[((1, "scene"), (2, "scene")), ((2, "target"), (3, "color"))],
	);
	let mut compiled = compile(&desc, &passes()).expect("it compiles");
	gpu.run(&mut compiled);
	gpu.world.insert_resource(RenderSettings {
		msaa: 4,
		..RenderSettings::default()
	});
	gpu.run(&mut compiled);
	gpu.world.insert_resource(RenderSettings {
		msaa: 2,
		..RenderSettings::default()
	});
	gpu.run(&mut compiled);
	assert_eq!(seen().samples, [1, 4, 4], "1 and 4 are the ones there are; 2 becomes 4");
}

#[test]
fn the_scene_textures_follow_the_render_scale() {
	let settings = RenderSettings {
		render_scale: 50,
		..RenderSettings::default()
	};
	assert_eq!(settings.scene_size((1920, 1080)), (960, 540));
	let settings = RenderSettings {
		render_scale: 400,
		..RenderSettings::default()
	};
	assert_eq!(settings.scene_size((100, 100)), (200, 200), "at most twice");
}
