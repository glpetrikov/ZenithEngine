//! Occlusion culling: `zenith.occlusion_cull` leaves out the hidden models.
//!
//! They are hidden behind others, by the depth of the last frame, which
//! `zenith.resolve` turns into a pyramid for the next frame ([`HizBuilder`]).
//!
//! The opaque models of the camera (the list `zenith.input_meshes` gives) go
//! to a compute pass that tests the sphere around each one against the
//! pyramid, packs the ones that stay next to each other, and counts them in
//! indirect draw commands; `zenith.depth_prepass` and `zenith.opaque` draw
//! with those. The test is a frame late: a model that comes out from behind
//! another is drawn the frame after it does (the pyramid is of the frame
//! before), and a model that moves is tested where it is, against where the
//! others were.

use std::sync::{
	Arc,
	atomic::{AtomicBool, Ordering},
};

use bytemuck::{Pod, Zeroable};
use zenith_error::{ZResult, ZenithError};

use super::inputs::{IndirectDraws, MeshesData};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, ViewKey, pass::data,
	},
	prepare::{DrawLists, InstanceData},
	settings::RenderSettings,
	shaders,
	stats::RenderStats,
};

/// The most levels the pyramid has (a texture of 65 536 is half that many
/// levels).
const MAX_LEVELS: usize = 16;
/// The bytes of a command: the five numbers of an indexed indirect draw, and
/// the batch that counts its instances.
pub const COMMAND_SIZE: u64 = 24;
/// The bytes of an instance on the GPU.
const INSTANCE_SIZE: u64 = size_of::<InstanceData>() as u64;

/// One level of the pyramid in the buffer: where it starts, in floats, and
/// its size.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct HizLevel {
	pub offset: u32,
	pub width: u32,
	pub height: u32,
	pub pad: u32,
}

/// The levels of the pyramid of a depth texture of `size`: the first is half
/// of it, the last one texel. Returns the levels and the floats in all.
fn pyramid_levels((width, height): (u32, u32)) -> (Vec<HizLevel>, u32) {
	let mut levels = Vec::new();
	let (mut w, mut h) = (width.max(1), height.max(1));
	let mut offset = 0;
	while levels.len() < MAX_LEVELS {
		w = w.div_ceil(2);
		h = h.div_ceil(2);
		levels.push(HizLevel {
			offset,
			width: w,
			height: h,
			pad: 0,
		});
		offset += w * h;
		if w == 1 && h == 1 {
			break;
		}
	}
	(levels, offset)
}

/// The data of `zenith.occlusion_cull` the pass that builds the pyramid reads.
#[derive(Clone, Debug)]
pub struct HizData {
	pub buffer: wgpu::Buffer,
	pub levels: Vec<HizLevel>,
	/// The size of the depth texture the levels are for.
	pub size: (u32, u32),
	/// The pyramid was built, so the next frame can read it.
	pub ready: Arc<AtomicBool>,
}

/// What `zenith.occlusion_cull` keeps for a view between frames.
#[derive(Default)]
struct ViewCull {
	hiz: Option<HizData>,
	params: Option<wgpu::Buffer>,
	starts: Option<(wgpu::Buffer, u64)>,
	counters: Option<(wgpu::Buffer, u64)>,
	packed: Option<(wgpu::Buffer, u64)>,
	commands: Option<(wgpu::Buffer, u64)>,
	/// The camera of the frame before: where it was.
	previous: Option<glam::DVec3>,
	/// Where the counts of the GPU are read back, a frame or two late.
	readback: Option<(Arc<Readback>, u64)>,
}

/// The counts of what the camera draws, from the GPU to the stats.
struct Readback {
	staging: wgpu::Buffer,
	/// A copy of the counts was recorded and is on its way to the GPU.
	copied: AtomicBool,
	/// The staging buffer is being mapped: it cannot be copied into.
	mapping: AtomicBool,
}

/// `Params` of `occlusion_cull.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Params {
	prev_view_proj: [[f32; 4]; 4],
	delta: [f32; 4],
	scale: [f32; 4],
	counts: [u32; 4],
	levels: [HizLevel; MAX_LEVELS],
}

/// Maps the counts copied the frame before and, when the GPU is done, puts
/// their sum in the stats of `key`.
fn read_back(readback: &Arc<Readback>, stats: &RenderStats, key: ViewKey, batches: usize, ordered: bool) {
	if readback.mapping.load(Ordering::Acquire) || !readback.copied.swap(false, Ordering::AcqRel) {
		return;
	}
	readback.mapping.store(true, Ordering::Release);
	let (this, stats) = (Arc::clone(readback), stats.clone());
	let bytes = batches as u64 * 4;
	readback
		.staging
		.clone()
		.map_async(wgpu::MapMode::Read, ..bytes, move |result| {
			if result.is_ok() {
				let total: u32 = this.staging.slice(..bytes).get_mapped_range().map_or(0, |range| {
					range
						.as_chunks::<4>()
						.0
						.iter()
						.map(|chunk| u32::from_le_bytes(*chunk))
						.sum()
				});
				this.staging.unmap();
				stats.update(key, |counts| {
					if ordered {
						counts.transparent_drawn = Some(total);
					} else {
						counts.drawn = Some(total);
					}
				});
			}
			this.mapping.store(false, Ordering::Release);
		});
}

/// A buffer of at least `bytes`, kept while it is big enough.
fn buffer_of(
	slot: &mut Option<(wgpu::Buffer, u64)>,
	device: &wgpu::Device,
	label: &str,
	bytes: u64,
	usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
	match slot {
		Some((buffer, size)) if *size >= bytes => buffer.clone(),
		_ => {
			let size = bytes.next_power_of_two().max(256);
			let buffer = device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size,
				usage,
				mapped_at_creation: false,
			});
			*slot = Some((buffer.clone(), size));
			buffer
		}
	}
}

const fn storage_entry(binding: u32, read_only: bool, min: u64) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only },
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(min),
		},
		count: None,
	}
}

#[derive(Default)]
pub struct OcclusionCull {
	readback: Option<Arc<Readback>>,
	counters: Option<(wgpu::Buffer, u64)>,
	layout: Option<LayoutId>,
	cull: Option<ComputePipelineId>,
	finish: Option<ComputePipelineId>,
	/// Made this frame for this view: the group and how much to dispatch.
	work: Option<Work>,
	enabled: bool,
	/// The list keeps its order (the models that blend): the ones that are
	/// hidden stay in their places as nothing, and the pyramid is the one of
	/// another node.
	ordered: bool,
}

struct Work {
	group: wgpu::BindGroup,
	instances: u32,
	commands: u32,
}

impl RenderPass for OcclusionCull {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.occlusion_cull", "Occlusion Culling", PassCategory::Compute)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			.output(OutputDesc::data("visible", data::MESHES))
			.output(OutputDesc::data("hiz", data::HIZ))
			.input(InputDesc::read("pyramid", SlotKind::data(data::HIZ)).optional())
			.param(ParamDesc::bool("ordered", false).tooltip(
				"Keep the order of the models (for the ones that blend); the depth pyramid comes from another node",
			))
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.enabled = true;
		self.ordered = params.bool("ordered").unwrap_or(false);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let Some(shader) = ctx.cache.named_shader(shaders::OCCLUSION_CULL) else {
			return Err(ZenithError::Other(format!("no shader {}", shaders::OCCLUSION_CULL)));
		};
		let layout = ctx.cache.layout(&[
			wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::COMPUTE,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
				},
				count: None,
			},
			storage_entry(1, true, INSTANCE_SIZE),
			storage_entry(2, true, 16),
			storage_entry(3, true, 4),
			storage_entry(4, false, INSTANCE_SIZE),
			storage_entry(5, false, 4),
			storage_entry(6, true, 4),
			storage_entry(7, false, 4),
		]);
		self.layout = Some(layout);
		let make = |ctx: &mut InitContext<'_>, entry| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout],
			})
		};
		self.cull = Some(make(ctx, "cull"));
		self.finish = Some(make(ctx, "finish"));
		Ok(())
	}

	#[allow(clippy::too_many_lines)] // one piece of work: the buffers and the group
	#[allow(clippy::cast_possible_truncation)] // counts of instances and draws are small
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.work = None;
		let Some(mut meshes) = ctx.data::<MeshesData>("meshes").cloned() else {
			return PassAction::Skip;
		};
		let settings = ctx.world.get_resource::<RenderSettings>().cloned().unwrap_or_default();
		let (Some(layout), Some(camera), Some(spheres), Some(instances)) = (
			self.layout.and_then(|id| ctx.cache.get_layout(id).cloned()),
			ctx.world
				.get_resource::<crate::prepare::PreparedViews>()
				.and_then(|views| views.get(ctx.view.key)),
			ctx.world
				.get_resource::<DrawLists>()
				.and_then(|lists| lists.sphere_buffer().cloned()),
			meshes.instances.clone(),
		) else {
			ctx.set_data("visible", meshes);
			return PassAction::Run;
		};
		let (position, previous_position, view_proj, proj) = (
			camera.position,
			camera.prev_position,
			camera.uniform.prev_view_proj,
			camera.uniform.proj,
		);
		let near = camera.uniform.viewport[2];
		let perspective = proj[3][3] == 0.0;
		let device = ctx.device;
		let queue = ctx.queue;
		let key = ctx.view.key;
		let scene_size = settings.scene_size(ctx.view.size());
		let ordered = self.ordered;
		let borrowed = ctx.data::<HizData>("pyramid").cloned();

		// The commands: one for each submesh of each batch.
		let mut commands: Vec<[u32; 6]> = Vec::new();
		let mut first_command = Vec::with_capacity(meshes.list.batches.len());
		let mut starts: Vec<u32> = Vec::with_capacity(meshes.list.batches.len());
		for (batch_index, batch) in meshes.list.batches.iter().enumerate() {
			starts.push(batch.instances.start);
			match ctx.cache.mesh(batch.mesh) {
				Some(mesh) => {
					first_command.push(commands.len() as u32);
					for submesh in mesh.drawn(&batch.submeshes) {
						commands.push([
							submesh.indices.len() as u32,
							// The models that blend keep all their places: the
							// draw counts them all, and the hidden ones are
							// nothing.
							if ordered { batch.instances.len() as u32 } else { 0 },
							submesh.indices.start,
							submesh.base_vertex.cast_unsigned(),
							0,
							batch_index as u32,
						]);
					}
				}
				None => first_command.push(u32::MAX),
			}
		}
		let (first, count) = match (meshes.list.batches.first(), meshes.list.batches.last()) {
			(Some(first), Some(last)) => (first.instances.start, last.instances.end - first.instances.start),
			_ => (0, 0),
		};
		if count == 0 || commands.is_empty() || !settings.occlusion_culling || (ordered && borrowed.is_none()) {
			ctx.set_data("visible", meshes);
			return PassAction::Run;
		}

		let state = ctx.view_state::<ViewCull>();
		// The pyramid of the depth, made again when the size changes.
		if !ordered && state.hiz.as_ref().is_none_or(|hiz| hiz.size != scene_size) {
			let (levels, floats) = pyramid_levels(scene_size);
			let buffer = device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Depth Pyramid"),
				size: u64::from(floats.max(1)) * 4,
				usage: wgpu::BufferUsages::STORAGE,
				mapped_at_creation: false,
			});
			state.hiz = Some(HizData {
				buffer,
				levels,
				size: scene_size,
				ready: Arc::new(AtomicBool::new(false)),
			});
		}
		let Some(hiz) = borrowed.or_else(|| state.hiz.clone()) else {
			return PassAction::Skip;
		};
		let uniform_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
		let storage_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
		let params_buffer = state
			.params
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Occlusion Params"),
					size: size_of::<Params>() as u64,
					usage: uniform_usage,
					mapped_at_creation: false,
				})
			})
			.clone();
		let starts_buffer = buffer_of(
			&mut state.starts,
			device,
			"Zenith Batch Starts",
			starts.len() as u64 * 4,
			storage_usage,
		);
		let counters = buffer_of(
			&mut state.counters,
			device,
			"Zenith Batch Counters",
			starts.len() as u64 * 4,
			storage_usage | wgpu::BufferUsages::COPY_SRC,
		);
		let total_instances = u64::from(meshes.list.batches.last().map_or(0, |batch| batch.instances.end));
		let packed = buffer_of(
			&mut state.packed,
			device,
			"Zenith Packed Instances",
			total_instances * INSTANCE_SIZE,
			wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
		);
		let commands_buffer = buffer_of(
			&mut state.commands,
			device,
			"Zenith Draw Commands",
			commands.len() as u64 * COMMAND_SIZE,
			wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
		);
		let known = state.previous.is_some();
		state.previous = Some(position);
		let ready = hiz.ready.load(Ordering::Acquire) && known && perspective;
		let staging_bytes = (starts.len() as u64 * 4).next_power_of_two().max(256);
		if state.readback.as_ref().is_none_or(|(_, size)| *size < staging_bytes) {
			let staging = device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Drawn Count"),
				size: staging_bytes,
				usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
				mapped_at_creation: false,
			});
			state.readback = Some((
				Arc::new(Readback {
					staging,
					copied: AtomicBool::new(false),
					mapping: AtomicBool::new(false),
				}),
				staging_bytes,
			));
		}
		let readback = state.readback.as_ref().map(|(readback, _)| Arc::clone(readback));

		let delta = (position - previous_position).as_vec3();
		let mut params = Params::zeroed();
		params.prev_view_proj = view_proj;
		params.delta = [delta.x, delta.y, delta.z, near];
		params.scale = [
			proj[0][0],
			proj[1][1],
			f32::from(u8::from(ready)),
			f32::from(u8::from(ordered)),
		];
		params.counts = [first, count, starts.len() as u32, hiz.levels.len() as u32];
		for (slot, level) in params.levels.iter_mut().zip(&hiz.levels) {
			*slot = *level;
		}
		queue.write_buffer(&params_buffer, 0, bytemuck::bytes_of(&params));
		queue.write_buffer(&starts_buffer, 0, bytemuck::cast_slice(&starts));
		queue.write_buffer(&counters, 0, &vec![0_u8; starts.len() * 4]);
		queue.write_buffer(&commands_buffer, 0, bytemuck::cast_slice(&commands));
		let group = ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: params_buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: instances.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: spheres.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: starts_buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 4,
					resource: packed.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 5,
					resource: counters.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 6,
					resource: hiz.buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 7,
					resource: commands_buffer.as_entire_binding(),
				},
			],
		);
		self.work = Some(Work {
			group,
			instances: count,
			commands: commands.len() as u32,
		});
		meshes.indirect = Some(IndirectDraws {
			instances: packed,
			commands: commands_buffer,
			first_command,
		});
		// What the last frame counted on the GPU goes to the stats now; this
		// frame's count is copied in `exec`.
		if let (Some(readback), Some(stats)) = (&readback, ctx.world.get_resource::<RenderStats>().cloned()) {
			read_back(readback, &stats, key, starts.len(), ordered);
		}
		self.readback = readback;
		self.counters = Some((counters, starts.len() as u64 * 4));
		ctx.set_data("visible", meshes);
		if !ordered {
			ctx.set_data("hiz", hiz);
		}
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let (Some(work), Some(cull), Some(finish)) = (&self.work, self.cull, self.finish) else {
			return Ok(());
		};
		let (Some(cull), Some(finish)) = (
			ctx.cache.get_compute_pipeline(cull),
			ctx.cache.get_compute_pipeline(finish),
		) else {
			return Ok(());
		};
		let mut pass = ctx.begin_compute_pass("occlusion cull");
		pass.set_bind_group(0, &work.group, &[]);
		pass.set_pipeline(cull);
		pass.dispatch_workgroups(work.instances.div_ceil(64), 1, 1);
		pass.set_pipeline(finish);
		pass.dispatch_workgroups(work.commands.div_ceil(64), 1, 1);
		drop(pass);
		if let (Some(readback), Some((counters, bytes))) = (&self.readback, &self.counters)
			&& !readback.mapping.load(Ordering::Acquire)
		{
			ctx.encoder
				.copy_buffer_to_buffer(counters, 0, &readback.staging, 0, *bytes);
			readback.copied.store(true, Ordering::Release);
		}
		Ok(())
	}
}

/// What a view keeps for the pass that builds the pyramid: the numbers of
/// each level.
#[derive(Default)]
struct ViewLevels(Option<wgpu::Buffer>);

/// The bytes between the levels in their buffer (the alignment of a dynamic
/// offset of a uniform buffer).
const LEVEL_STRIDE: u64 = 256;

/// Builds the pyramid of the depth of the frame, for the next frame's
/// occlusion test. A part of `zenith.resolve`, which has the depth with one
/// sample per pixel.
#[derive(Default)]
pub struct HizBuilder {
	layout: Option<LayoutId>,
	pipeline: Option<ComputePipelineId>,
	group: Option<wgpu::BindGroup>,
	levels: u32,
}

impl HizBuilder {
	/// # Errors
	/// There is no shader for it.
	pub fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let Some(shader) = ctx.cache.named_shader(shaders::HIZ_BUILD) else {
			return Err(ZenithError::Other(format!("no shader {}", shaders::HIZ_BUILD)));
		};
		let layout = ctx.cache.layout(&[
			wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::COMPUTE,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: true,
					min_binding_size: wgpu::BufferSize::new(32),
				},
				count: None,
			},
			wgpu::BindGroupLayoutEntry {
				binding: 1,
				visibility: wgpu::ShaderStages::COMPUTE,
				ty: wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Depth,
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
				count: None,
			},
			storage_entry(2, false, 4),
		]);
		self.layout = Some(layout);
		self.pipeline = Some(ctx.cache.compute_pipeline(&ComputeKey {
			shader,
			entry: "main",
			layouts: vec![layout],
		}));
		Ok(())
	}

	/// Gets the levels ready to be built from `depth` (the depth texture of
	/// the frame, one sample a pixel).
	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>, hiz: &HizData, depth: &wgpu::TextureView) {
		self.group = None;
		let Some(layout) = self.layout.and_then(|id| ctx.cache.get_layout(id).cloned()) else {
			return;
		};
		let device = ctx.device;
		let queue = ctx.queue;
		let buffer = ctx
			.view_state::<ViewLevels>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Depth Pyramid Levels"),
					size: LEVEL_STRIDE * MAX_LEVELS as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		let mut source = (0, hiz.size.0, hiz.size.1);
		let mut bytes = vec![0_u8; LEVEL_STRIDE as usize * hiz.levels.len()];
		for (index, level) in hiz.levels.iter().enumerate() {
			let numbers: [u32; 8] = [
				source.0,
				source.1,
				source.2,
				level.offset,
				level.width,
				level.height,
				u32::from(index == 0),
				0,
			];
			let at = index * LEVEL_STRIDE as usize;
			bytes[at..at + 32].copy_from_slice(bytemuck::bytes_of(&numbers));
			source = (level.offset, level.width, level.height);
		}
		queue.write_buffer(&buffer, 0, &bytes);
		self.levels = u32::try_from(hiz.levels.len()).unwrap_or(0);
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
						buffer: &buffer,
						offset: 0,
						size: wgpu::BufferSize::new(32),
					}),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(depth),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: hiz.buffer.as_entire_binding(),
				},
			],
		));
		// The pyramid is there from now on, for the next frame to read.
		hiz.ready.store(true, Ordering::Release);
	}

	/// Builds the levels one after the other.
	pub fn exec(&self, ctx: &mut ExecContext<'_>, hiz: &HizData) {
		let (Some(group), Some(pipeline)) = (
			&self.group,
			self.pipeline.and_then(|id| ctx.cache.get_compute_pipeline(id)),
		) else {
			return;
		};
		let mut pass = ctx.begin_compute_pass("depth pyramid");
		pass.set_pipeline(pipeline);
		for (index, level) in hiz.levels.iter().enumerate().take(self.levels as usize) {
			pass.set_bind_group(0, group, &[u32::try_from(index as u64 * LEVEL_STRIDE).unwrap_or(0)]);
			pass.dispatch_workgroups(level.width.div_ceil(8), level.height.div_ceil(8), 1);
		}
	}
}
