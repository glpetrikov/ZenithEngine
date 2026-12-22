//! `zenith.cmaa2`: conservative morphological anti-aliasing, in the way of
//! CMAA2.
//!
//! It smooths the steps of slanted lines and leaves everything else as it was,
//! so text and textures stay sharper than with `zenith.smaa` and
//! `zenith.fxaa`. A compute shader finds the steps and makes a list of them,
//! and only the pixels of that list are drawn: the cost follows the number of
//! edges in the picture.

use zenith_error::{ZResult, ZenithError};

use super::fullscreen::{In, Scratch, StepDesc, Steps, Target};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId, PipelineId, PipelineKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const EDGES: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
/// The bytes of a shape in the list.
const SHAPE: u64 = 8;
/// The list has room for a shape in one of so many pixels. What does not fit is
/// not smoothed.
const PIXELS_PER_SHAPE: u64 = 8;
/// The sides of a group of the compute shader.
const GROUP: u32 = 8;

#[derive(Default)]
struct Cmaa2View {
	edges: Scratch,
	mixed: Scratch,
	/// The numbers, the arguments of the draw and the list, for so many shapes.
	buffers: Option<(u64, [wgpu::Buffer; 3])>,
}

/// What a frame draws between the first and the last step.
struct Shapes {
	find: wgpu::BindGroup,
	groups: (u32, u32),
	draw: wgpu::BindGroup,
	arguments: wgpu::Buffer,
	target: wgpu::TextureView,
}

pub struct Cmaa2 {
	threshold: f32,
	max_length: f32,
	sharp: bool,
	layouts: Option<(LayoutId, LayoutId)>,
	pipelines: Option<(ComputePipelineId, PipelineId)>,
	shapes: Option<Shapes>,
	steps: Steps,
}

impl Default for Cmaa2 {
	fn default() -> Self {
		Self {
			threshold: 0.07,
			max_length: 86.0,
			sharp: false,
			layouts: None,
			pipelines: None,
			shapes: None,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Cmaa2 {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.cmaa2", "CMAA2", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("threshold", 0.07)
					.range(0.02, 0.5)
					.tooltip("The jump in color that makes an edge: lower finds more"),
			)
			.param(
				ParamDesc::int("max_length", 86)
					.range(4.0, 128.0)
					.tooltip("The longest line followed to each side of a step"),
			)
			.param(ParamDesc::bool("sharp", false).tooltip("Smooths less, for pictures with much text or fine texture"))
	}

	#[allow(clippy::cast_precision_loss)] // a small number
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.threshold = params.float("threshold").unwrap_or(0.07).clamp(0.01, 1.0);
		self.max_length = params.int("max_length").unwrap_or(86).clamp(4, 128) as f32;
		self.sharp = params.bool("sharp").unwrap_or(false);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let Some(shader) = ctx.cache.named_shader(shaders::CMAA2) else {
			return Err(ZenithError::Other(format!("no shader {}", shaders::CMAA2)));
		};
		let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty,
			count: None,
		};
		let buffer = |ty| wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: None,
		};
		let texture = wgpu::BindingType::Texture {
			sample_type: wgpu::TextureSampleType::Float { filterable: true },
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: false,
		};
		let written = buffer(wgpu::BufferBindingType::Storage { read_only: false });
		let compute = wgpu::ShaderStages::COMPUTE;
		let find = ctx.cache.layout(&[
			entry(0, compute, buffer(wgpu::BufferBindingType::Uniform)),
			entry(3, compute, texture),
			entry(5, compute, written),
			entry(6, compute, written),
		]);
		let draw = ctx.cache.layout(&[
			entry(2, wgpu::ShaderStages::VERTEX_FRAGMENT, texture),
			entry(
				7,
				wgpu::ShaderStages::VERTEX,
				buffer(wgpu::BufferBindingType::Storage { read_only: true }),
			),
		]);
		self.layouts = Some((find, draw));
		let find = ctx.cache.compute_pipeline(&ComputeKey {
			shader,
			entry: "find",
			layouts: vec![find],
		});
		let add = wgpu::BlendComponent {
			src_factor: wgpu::BlendFactor::One,
			dst_factor: wgpu::BlendFactor::One,
			operation: wgpu::BlendOperation::Add,
		};
		let draw = ctx.cache.pipeline(&PipelineKey {
			vertex_entry: "vs_shape",
			fragment_entry: Some("fs_shape"),
			layouts: vec![draw],
			targets: vec![Some(wgpu::ColorTargetState {
				blend: Some(wgpu::BlendState { color: add, alpha: add }),
				..FORMAT.into()
			})],
			..PipelineKey::new(shader, FORMAT)
		});
		self.pipelines = Some((find, draw));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		self.shapes = None;
		let (Some(hdr), Some(size), Some((find, draw))) =
			(ctx.texture("hdr").cloned(), ctx.texture_size("hdr"), self.layouts)
		else {
			return PassAction::Skip;
		};
		let (Some(find), Some(draw)) = (ctx.cache.get_layout(find).cloned(), ctx.cache.get_layout(draw).cloned())
		else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let room = (u64::from(size.0) * u64::from(size.1) / PIXELS_PER_SHAPE).max(64);
		let view = ctx.view_state::<Cmaa2View>();
		let edges = view.edges.view(device, EDGES, size);
		let mixed = view.mixed.view(device, FORMAT, size);
		if view.buffers.as_ref().is_none_or(|(made_for, _)| *made_for != room) {
			let buffer = |label, size, usage| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some(label),
					size,
					usage,
					mapped_at_creation: false,
				})
			};
			let buffers = [
				buffer(
					"Zenith CMAA2 Parameters",
					256,
					wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
				),
				buffer(
					"Zenith CMAA2 Draw",
					16,
					wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
				),
				buffer("Zenith CMAA2 Shapes", room * SHAPE, wgpu::BufferUsages::STORAGE),
			];
			view.buffers = Some((room, buffers));
		}
		let Some((_, [params, arguments, list])) = view.buffers.clone() else {
			return PassAction::Skip;
		};
		// How much a strong edge hides the ones beside it, and the blur of a
		// corner that is in no line.
		let (hide, corner) = if self.sharp { (0.15, 0.07) } else { (0.1, 0.1) };
		let mut numbers = [[0.0_f32; 4]; 16];
		numbers[0] = [self.threshold, self.max_length, hide, corner];
		ctx.queue.write_buffer(&params, 0, bytemuck::cast_slice(&numbers));
		// Two triangles for each shape, and no shape yet.
		ctx.queue
			.write_buffer(&arguments, 0, bytemuck::cast_slice(&[6_u32, 0, 0, 0]));

		let mut steps = std::mem::take(&mut self.steps);
		let ok = steps.add(
			ctx,
			&StepDesc {
				shader: shaders::CMAA2,
				entry: "edges",
				format: EDGES,
				inputs: &[In::Color(&hdr)],
				params: &numbers,
				additive: false,
			},
			Target::View(edges.clone(), true),
		) && steps.add(
			ctx,
			&StepDesc {
				shader: shaders::CMAA2,
				entry: "apply",
				format: FORMAT,
				inputs: &[In::Color(&hdr), In::Color(&edges), In::Color(&mixed)],
				params: &numbers,
				additive: false,
			},
			Target::Slot("color"),
		);
		self.steps = steps;
		if !ok {
			return PassAction::Skip;
		}
		let find = ctx.bind_group(
			&find,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: params.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: wgpu::BindingResource::TextureView(&edges),
				},
				wgpu::BindGroupEntry {
					binding: 5,
					resource: arguments.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 6,
					resource: list.as_entire_binding(),
				},
			],
		);
		let draw = ctx.bind_group(
			&draw,
			&[
				wgpu::BindGroupEntry {
					binding: 2,
					resource: wgpu::BindingResource::TextureView(&hdr),
				},
				wgpu::BindGroupEntry {
					binding: 7,
					resource: list.as_entire_binding(),
				},
			],
		);
		self.shapes = Some(Shapes {
			find,
			groups: (size.0.div_ceil(GROUP), size.1.div_ceil(GROUP)),
			draw,
			arguments,
			target: mixed,
		});
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let (Some(shapes), Some((find, draw))) = (&self.shapes, self.pipelines) else {
			return Ok(());
		};
		self.steps.run_range(ctx, "cmaa2 edges", 0..1)?;
		let cache = ctx.cache;
		if let Some(find) = cache.get_compute_pipeline(find) {
			let mut pass = ctx.begin_compute_pass("cmaa2 find");
			pass.set_pipeline(find);
			pass.set_bind_group(0, &shapes.find, &[]);
			pass.dispatch_workgroups(shapes.groups.0, shapes.groups.1, 1);
		}
		{
			let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("cmaa2 shapes"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &shapes.target,
					resolve_target: None,
					depth_slice: None,
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
						store: wgpu::StoreOp::Store,
					},
				})],
				depth_stencil_attachment: None,
				occlusion_query_set: None,
				timestamp_writes: None,
				multiview_mask: None,
			});
			if let Some(draw) = cache.get_pipeline(draw) {
				pass.set_pipeline(draw);
				pass.set_bind_group(0, &shapes.draw, &[]);
				pass.draw_indirect(&shapes.arguments, 0);
			}
		}
		self.steps.run_range(ctx, "cmaa2 apply", 1..2)
	}
}
