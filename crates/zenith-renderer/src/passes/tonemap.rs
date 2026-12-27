//! `zenith.tonemap`: brings an HDR texture into the range of the screen, into
//! the target of the view.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::auto_exposure::ExposureData;
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	shaders,
	units::{REFERENCE_EV100, exposure_at},
};

const OPERATORS: [&str; 5] = ["aces", "reinhard", "none", "agx", "neutral"];

/// What the shader reads (`Params` of `tonemap.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Params {
	exposure: f32,
	operator: u32,
	vignette: f32,
	_pad: u32,
}

const fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
	[
		wgpu::BindGroupLayoutEntry {
			binding: 0,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: true },
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 1,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 2,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size_of::<Params>() as u64),
			},
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 3,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Storage { read_only: true },
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(16),
			},
			count: None,
		},
	]
}

/// What a view keeps between frames: its own parameter buffer (a buffer
/// written for one view would be seen by all of them).
#[derive(Default)]
struct ViewBuffer(Option<wgpu::Buffer>);

pub struct Tonemap {
	exposure: f32,
	/// The exposure if no node measures one.
	ev100: f32,
	operator: u32,
	vignette: f32,
	/// The exposure used when no node measures one.
	no_exposure: Option<wgpu::Buffer>,
	layout: Option<LayoutId>,
	// The pass of one view is prepared and recorded before the next view's.
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
}

impl Default for Tonemap {
	fn default() -> Self {
		Self {
			exposure: 1.0,
			ev100: REFERENCE_EV100,
			operator: 0,
			vignette: 0.0,
			no_exposure: None,
			layout: None,
			pipeline: None,
			group: None,
		}
	}
}

impl RenderPass for Tonemap {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.tonemap", "Tonemap", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("exposure", SlotKind::data(data::EXPOSURE)).optional())
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::VIEW_TARGET))
			.param(ParamDesc::enumeration("operator", &OPERATORS, "aces"))
			.param(
				ParamDesc::float("ev100", REFERENCE_EV100)
					.range(-10.0, 24.0)
					.tooltip("The exposure, like that of a camera: 15 is a sunny day, 8 a room with lamps, 3 a street at night. Not used with zenith.auto_exposure"),
			)
			.param(
				ParamDesc::float("exposure", 1.0)
					.range(0.0, 64.0)
					.tooltip("The picture is multiplied by it after the exposure"),
			)
			.param(
				ParamDesc::float("vignette", 0.0)
					.range(0.0, 1.0)
					.tooltip("How dark the corners get"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.exposure = params.float("exposure").unwrap_or(1.0);
		self.ev100 = params.float("ev100").unwrap_or(REFERENCE_EV100);
		self.vignette = params.float("vignette").unwrap_or(0.0).clamp(0.0, 1.0);
		let operator = params.str("operator").unwrap_or("aces");
		self.operator = OPERATORS
			.iter()
			.position(|&name| name == operator)
			.and_then(|index| u32::try_from(index).ok())
			.unwrap_or(0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.no_exposure = Some(ctx.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith No Exposure"),
			contents: bytemuck::cast_slice(&[1.0_f32, 0.0, 0.0, 0.0]),
			usage: wgpu::BufferUsages::STORAGE,
		}));
		if ctx.cache.named_shader(shaders::TONEMAP).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::TONEMAP)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pipeline = None;
		self.group = None;
		let (Some(layout_id), Some(shader)) = (self.layout, ctx.cache.named_shader(shaders::TONEMAP)) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Skip;
		};
		let Some(hdr) = ctx.texture("hdr").cloned() else {
			return PassAction::Skip;
		};
		let measured = ctx.data::<ExposureData>("exposure").is_some();
		let by_hand = if measured { 1.0 } else { exposure_at(self.ev100) };
		let params = Params {
			exposure: self.exposure * by_hand,
			operator: self.operator,
			vignette: self.vignette,
			_pad: 0,
		};
		let Some(exposure) = ctx
			.data::<ExposureData>("exposure")
			.map(|data| data.0.clone())
			.or_else(|| self.no_exposure.clone())
		else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		let buffer = ctx
			.view_state::<ViewBuffer>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Tonemap"),
					size: size_of::<Params>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&params));
		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::TextureView(&hdr),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::Sampler(&sampler),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 3,
					resource: exposure.as_entire_binding(),
				},
			],
		));
		let key = PipelineKey {
			layouts: vec![layout_id],
			..PipelineKey::new(shader, ctx.view.target_format)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass("tonemap", &[("color", wgpu::Color::BLACK)], None)
			.ok_or_else(|| ZenithError::Other("tonemap: the target is not bound".into()))?;
		let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) else {
			return Ok(());
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.draw(0..3, 0..1);
		Ok(())
	}
}
