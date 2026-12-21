//! `zenith.light_cull`: sorts the point and spot lights into a grid of cells.
//!
//! The grid is 16 x 9 tiles by 24 slices in depth, so the passes that light
//! meshes look at the few lights that reach a pixel, not at all of them.
//!
//! The grid is a buffer slot, `light_grid`: for each cell a bit for every
//! light, set if the sphere of its range touches the cell (a spot light is not
//! cut by its cone). No light is dropped, however many reach one cell. A pass
//! that is not given the grid looks at every light, which gives the same
//! picture.
//!
//! The parameter `max_lights` is the room of the grid (432 bytes a light). With
//! more lights in a view than that, the grid is not filled and every light is
//! looked at: still the right picture, only slower.

use std::sync::{Arc, Mutex};

use bevy_ecs::resource::Resource;
use zenith_error::{ZResult, ZenithError};

use super::inputs::{CameraData, LightsData};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		BufferDesc, BufferSize, ExecContext, InitContext, OutputDesc, ParamDesc, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass,
	},
	prepare::cluster::{BYTES_PER_LIGHT, CELLS, ClusterUniform, grid_fits},
	shaders,
};

/// How many lights the cells of the grid hold, over the cells that hold any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellCounts {
	pub cells: u32,
	pub mean: f64,
	pub max: u32,
}

#[derive(Default)]
struct StatsState {
	staging: Option<wgpu::Buffer>,
	/// A copy was recorded and not yet mapped.
	copied: bool,
	mapping: bool,
	counts: Option<CellCounts>,
}

/// Statistics of the grid, off unless a host puts this resource in the world.
/// The grid is read back without waiting, so the numbers are a few frames old
/// (with several views, of the last one).
#[derive(Resource, Clone, Default)]
pub struct LightGridStats(Arc<Mutex<StatsState>>);

impl LightGridStats {
	pub fn counts(&self) -> Option<CellCounts> {
		self.0.lock().ok().and_then(|state| state.counts)
	}

	/// Maps what was copied the frame before.
	fn read(&self) {
		let Ok(mut state) = self.0.lock() else {
			return;
		};
		if !state.copied {
			return;
		}
		let Some(staging) = state.staging.clone() else {
			return;
		};
		state.copied = false;
		state.mapping = true;
		drop(state);
		let shared = Arc::clone(&self.0);
		let mapped = staging.clone();
		staging.map_async(wgpu::MapMode::Read, .., move |result| {
			let Ok(mut state) = shared.lock() else {
				return;
			};
			state.mapping = false;
			if result.is_err() {
				return;
			}
			if let Ok(range) = mapped.slice(..).get_mapped_range() {
				let words = range.len() / 4 / CELLS as usize;
				let (mut cells, mut total, mut max) = (0_u32, 0_u64, 0_u32);
				for cell in range.chunks_exact((words * 4).max(4)) {
					// Words past the lights of the frame may hold old bits; the
					// buffer is made anew when its size changes and the pass
					// writes every word the lights use.
					let count = cell
						.as_chunks::<4>()
						.0
						.iter()
						.map(|word| word.iter().map(|byte| byte.count_ones()).sum::<u32>())
						.sum::<u32>();
					if count > 0 {
						cells += 1;
						total += u64::from(count);
						max = max.max(count);
					}
				}
				#[allow(clippy::cast_precision_loss)] // far below 2^52
				let mean = total as f64 / f64::from(cells.max(1));
				state.counts = Some(CellCounts { cells, mean, max });
			}
			mapped.unmap();
		});
	}

	/// Records the copy of the grid, if the last one was read.
	fn copy(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, grid: &wgpu::Buffer) {
		let Ok(mut state) = self.0.lock() else {
			return;
		};
		if state.copied || state.mapping {
			return;
		}
		if state
			.staging
			.as_ref()
			.is_none_or(|staging| staging.size() != grid.size())
		{
			state.staging = Some(device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Light Grid Stats"),
				size: grid.size(),
				usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
				mapped_at_creation: false,
			}));
		}
		if let Some(staging) = &state.staging {
			encoder.copy_buffer_to_buffer(grid, 0, staging, 0, grid.size());
			state.copied = true;
		}
	}
}

#[derive(Default)]
struct ViewCluster(Option<wgpu::Buffer>);

#[derive(Default)]
pub struct LightCull {
	layout: Option<LayoutId>,
	pipeline: Option<ComputePipelineId>,
	// The pass of one view is prepared and recorded before the next view's.
	group: Option<wgpu::BindGroup>,
	/// The statistics asked for and the grid to copy for them.
	stats: Option<(LightGridStats, wgpu::Device, wgpu::Buffer)>,
}

const fn storage(binding: u32, read_only: bool, element: u64) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only },
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(element),
		},
		count: None,
	}
}

impl RenderPass for LightCull {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.light_cull", "Light Culling", PassCategory::Compute)
			.output(OutputDesc::create_buffer(
				"light_grid",
				BufferDesc {
					size: BufferSize::FromParam {
						name: "max_lights".into(),
						stride: BYTES_PER_LIGHT,
					},
				},
			))
			.param(
				ParamDesc::int("max_lights", 4096)
					.range(32.0, 65536.0)
					.power_of_two()
					.tooltip("Room of the grid for point and spot lights; with more, every light is looked at"),
			)
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let Some(shader) = ctx.cache.named_shader(shaders::LIGHT_CULL) else {
			return Err(ZenithError::Other(format!("no shader {}", shaders::LIGHT_CULL)));
		};
		let layout = ctx.cache.layout(&[
			wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::COMPUTE,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: wgpu::BufferSize::new(size_of::<ClusterUniform>() as u64),
				},
				count: None,
			},
			storage(1, true, size_of::<crate::prepare::GpuLight>() as u64),
			storage(2, false, 4),
		]);
		self.layout = Some(layout);
		self.pipeline = Some(ctx.cache.compute_pipeline(&ComputeKey {
			shader,
			entry: "main",
			layouts: vec![layout],
		}));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.group = None;
		self.stats = None;
		if let Some(stats) = ctx.world.get_resource::<LightGridStats>() {
			stats.read();
		}
		let (Some(layout), Some(camera), Some(lights), Some(grid)) = (
			self.layout.and_then(|layout| ctx.cache.get_layout(layout).cloned()),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.data::<LightsData>("lights").cloned(),
			ctx.buffer("light_grid").cloned(),
		) else {
			return PassAction::Skip;
		};
		if !grid_fits(grid.size(), lights.count) {
			return PassAction::Skip;
		}
		if let Some(stats) = ctx.world.get_resource::<LightGridStats>() {
			self.stats = Some((stats.clone(), ctx.device.clone(), grid.clone()));
		}
		let uniform = ClusterUniform::new(
			glam::Mat4::from_cols_array_2d(&camera.uniform.proj),
			glam::Mat4::from_cols_array_2d(&camera.uniform.view),
			lights.count,
			camera.uniform.viewport[2],
			camera.uniform.viewport[3],
		);
		let device = ctx.device;
		let buffer = ctx
			.view_state::<ViewCluster>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Light Cluster"),
					size: size_of::<ClusterUniform>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniform));
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: lights.lights.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: grid.as_entire_binding(),
				},
			],
		));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let (Some(group), Some(pipeline)) = (&self.group, self.pipeline) else {
			return Ok(());
		};
		let Some(pipeline) = ctx.cache.get_compute_pipeline(pipeline) else {
			return Ok(());
		};
		let mut pass = ctx.begin_compute_pass("light cull");
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.dispatch_workgroups(CELLS.div_ceil(64), 1, 1);
		drop(pass);
		if let Some((stats, device, grid)) = &self.stats {
			stats.copy(device, ctx.encoder, grid);
		}
		Ok(())
	}
}
