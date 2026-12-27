//! `zenith.local_exposure`: another exposure for each part of the picture. The
//! sun is a thousand times as bright as a lamp; one exposure makes the window
//! white or the room black, and the eye sees both.
//!
//! The picture is sorted into a small grid of tiles and strengths (a
//! bilateral grid) that says how bright the surroundings of a pixel are, and
//! only their contrast is made smaller. It goes after the bloom and before the
//! color grading, and wants the data of `zenith.auto_exposure` to know what
//! middle gray is; without it that is the one of a sunny day.

use zenith_error::{ZResult, ZenithError};

use super::{
	auto_exposure::ExposureData,
	fullscreen::{In, StepDesc, Steps, Target},
};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The tiles from the top of the picture to the bottom.
const ROWS: u32 = 18;
/// The bins of a tile, as in the shader.
const BINS: u32 = 32;

/// The grids of a view: as they are filled, and blurred.
#[derive(Default)]
struct ViewGrid {
	columns: u32,
	grids: Option<[wgpu::TextureView; 2]>,
}

/// The compute steps of a frame.
struct Work {
	fill: ComputePipelineId,
	blur: ComputePipelineId,
	fill_group: wgpu::BindGroup,
	blur_group: wgpu::BindGroup,
	columns: u32,
}

#[derive(Default)]
pub struct LocalExposure {
	highlights: f32,
	shadows: f32,
	detail: f32,
	blend: f32,
	layouts: Option<[LayoutId; 2]>,
	/// An exposure of 1, for a graph that measures none.
	one: Option<wgpu::Buffer>,
	work: Option<Work>,
	steps: Steps,
}

fn layout_entries(read: wgpu::TextureViewDimension) -> [wgpu::BindGroupLayoutEntry; 2] {
	let binding = u32::from(read == wgpu::TextureViewDimension::D3);
	[
		(
			binding,
			wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: true },
				view_dimension: read,
				multisampled: false,
			},
		),
		(
			2,
			wgpu::BindingType::StorageTexture {
				access: wgpu::StorageTextureAccess::WriteOnly,
				format: FORMAT,
				view_dimension: wgpu::TextureViewDimension::D3,
			},
		),
	]
	.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty,
		count: None,
	})
}

/// The columns of tiles that are about as wide as high.
fn columns_of(width: u32, height: u32) -> u32 {
	(width * ROWS).div_ceil(height.max(1)).clamp(4, 96)
}

impl RenderPass for LocalExposure {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.local_exposure", "Local Exposure", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("exposure", SlotKind::data(data::EXPOSURE)).optional())
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("highlights", 0.7)
					.range(0.0, 1.0)
					.tooltip("The contrast that is left between middle gray and the bright parts: less shows more of what is behind a window; 1 changes nothing"),
			)
			.param(
				ParamDesc::float("shadows", 0.8)
					.range(0.0, 1.0)
					.tooltip("The same for the dark parts: less makes them lighter"),
			)
			.param(
				ParamDesc::float("detail", 1.0)
					.range(0.0, 2.0)
					.tooltip("The contrast of the small things in each part; 1 leaves it"),
			)
			.param(
				ParamDesc::float("blend", 0.3)
					.range(0.0, 1.0)
					.tooltip("How much the plain mean of the surroundings counts: more keeps the contrast at edges, too much gives halos"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let share = |name: &str, default: f32, most: f32| params.float(name).unwrap_or(default).clamp(0.0, most);
		self.highlights = share("highlights", 0.7, 1.0);
		self.shadows = share("shadows", 0.8, 1.0);
		self.detail = share("detail", 1.0, 2.0);
		self.blend = share("blend", 0.3, 1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::LOCAL_EXPOSURE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::LOCAL_EXPOSURE)));
		}
		self.layouts = Some(
			[wgpu::TextureViewDimension::D2, wgpu::TextureViewDimension::D3]
				.map(|read| ctx.cache.layout(&layout_entries(read))),
		);
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		self.work = self.prepare_work(ctx, &mut steps);
		self.steps = steps;
		if self.work.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		if let Some(work) = &self.work
			&& let (Some(fill), Some(blur)) = (
				ctx.cache.get_compute_pipeline(work.fill),
				ctx.cache.get_compute_pipeline(work.blur),
			) {
			let mut pass = ctx.begin_compute_pass("local exposure");
			pass.set_pipeline(fill);
			pass.set_bind_group(0, &work.fill_group, &[]);
			pass.dispatch_workgroups(work.columns, ROWS, 1);
			pass.set_pipeline(blur);
			pass.set_bind_group(0, &work.blur_group, &[]);
			pass.dispatch_workgroups(work.columns.div_ceil(4), ROWS.div_ceil(4), BINS.div_ceil(4));
		}
		self.steps.run(ctx, "local exposure")
	}
}

impl LocalExposure {
	fn prepare_work(&mut self, ctx: &mut PrepareContext<'_>, steps: &mut Steps) -> Option<Work> {
		let hdr = ctx.texture("hdr").cloned()?;
		let (width, height) = ctx.texture_size("hdr")?;
		let device = ctx.device;
		let measured = ctx.data::<ExposureData>("exposure").map(|exposure| exposure.0.clone());
		let numbers = if measured.is_some() {
			[self.highlights, self.shadows, self.detail, self.blend]
		} else {
			[1.0, 1.0, 1.0, 0.0]
		};
		let exposure = measured.unwrap_or_else(|| {
			let one = &mut self.one;
			one.get_or_insert_with(|| super::auto_exposure::buffer_of_one(device))
				.clone()
		});
		let columns = columns_of(width, height);
		let state = ctx.view_state::<ViewGrid>();
		if state.columns != columns {
			state.columns = columns;
			state.grids = None;
		}
		let [filled, blurred] = state
			.grids
			.get_or_insert_with(|| {
				["Zenith Local Exposure Bins", "Zenith Local Exposure"].map(|label| {
					device
						.create_texture(&wgpu::TextureDescriptor {
							label: Some(label),
							size: wgpu::Extent3d {
								width: columns,
								height: ROWS,
								depth_or_array_layers: BINS,
							},
							mip_level_count: 1,
							sample_count: 1,
							dimension: wgpu::TextureDimension::D3,
							format: FORMAT,
							usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
							view_formats: &[],
						})
						.create_view(&wgpu::TextureViewDescriptor::default())
				})
			})
			.clone();

		let ids = self.layouts?;
		let shader = ctx.cache.named_shader(shaders::LOCAL_EXPOSURE)?;
		let [fill, blur] = [("fill", ids[0]), ("blur", ids[1])].map(|(entry, layout)| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout],
			})
		});
		let fill_layout = ctx.cache.get_layout(ids[0]).cloned()?;
		let blur_layout = ctx.cache.get_layout(ids[1]).cloned()?;
		let view = wgpu::BindingResource::TextureView;
		let fill_group = ctx.bind_group(&fill_layout, &at_places([(0, view(&hdr)), (2, view(&filled))]));
		let blur_group = ctx.bind_group(&blur_layout, &at_places([(1, view(&filled)), (2, view(&blurred))]));
		steps
			.add(
				ctx,
				&StepDesc {
					shader: shaders::LOCAL_EXPOSURE,
					entry: "apply",
					format: FORMAT,
					inputs: &[In::Color(&hdr), In::Volume(&blurred), In::Storage(&exposure)],
					params: &[numbers],
					additive: false,
				},
				Target::Slot("color"),
			)
			.then_some(Work {
				fill,
				blur,
				fill_group,
				blur_group,
				columns,
			})
	}
}

fn at_places(resources: [(u32, wgpu::BindingResource<'_>); 2]) -> [wgpu::BindGroupEntry<'_>; 2] {
	resources.map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
}
