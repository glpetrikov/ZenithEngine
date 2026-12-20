//! `zenith.light_cull`: sorts the point and spot lights into a grid of cells.
//!
//! The grid is 16 x 9 tiles by 24 slices in depth, so the passes that light
//! meshes look at the few lights that reach a pixel, not at all of them.
//!
//! The grid is a buffer slot, `light_grid`: for each cell its count, then the
//! numbers of its lights. A light is kept by a cell if the sphere of its range
//! touches the cell (a spot light is not cut by its cone). A pass that is not
//! given the grid looks at every light, which gives the same picture.

use zenith_error::{ZResult, ZenithError};

use super::inputs::{CameraData, LightsData};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		BufferDesc, ExecContext, InitContext, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass,
	},
	prepare::cluster::{CELLS, ClusterUniform, GRID_BYTES},
	shaders,
};

/// What a view keeps between frames: the buffer of the numbers of the pass.
#[derive(Default)]
struct ViewCluster(Option<wgpu::Buffer>);

#[derive(Default)]
pub struct LightCull {
	layout: Option<LayoutId>,
	pipeline: Option<ComputePipelineId>,
	// The pass of one view is prepared and recorded before the next view's.
	group: Option<wgpu::BindGroup>,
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
			.output(OutputDesc::create_buffer("light_grid", BufferDesc::bytes(GRID_BYTES)))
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
		let (Some(layout), Some(camera), Some(lights), Some(grid)) = (
			self.layout.and_then(|layout| ctx.cache.get_layout(layout).cloned()),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.data::<LightsData>("lights").cloned(),
			ctx.buffer("light_grid").cloned(),
		) else {
			return PassAction::Skip;
		};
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
		Ok(())
	}
}
