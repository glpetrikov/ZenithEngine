//! `zenith.sky`: the environment picture, or the sky of `zenith.atmosphere` if
//! that is linked, behind everything the passes before drew. It is drawn where
//! the depth is still the far plane.

use zenith_error::{ZResult, ZenithError};

use super::{
	atmosphere::{AirUniform, AtmosphereData},
	inputs::{CameraData, EnvironmentData},
	light_probes::entries,
};
use crate::{
	cache::{LayoutId, PipelineId, PipelineKey, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	shaders,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// What the shader reads (`Params` of `sky.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
	intensity: f32,
	_pad: [f32; 3],
}

const fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
	wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
		ty,
		count: None,
	}
}

const fn uniform(size: usize) -> wgpu::BindingType {
	wgpu::BindingType::Buffer {
		ty: wgpu::BufferBindingType::Uniform,
		has_dynamic_offset: false,
		min_binding_size: wgpu::BufferSize::new(size as u64),
	}
}

const PICTURE: wgpu::BindingType = wgpu::BindingType::Texture {
	sample_type: wgpu::TextureSampleType::Float { filterable: true },
	view_dimension: wgpu::TextureViewDimension::D2,
	multisampled: false,
};
const SAMPLER: wgpu::BindingType = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);

const fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 4] {
	[
		entry(0, uniform(size_of::<crate::prepare::CameraUniform>())),
		entry(1, uniform(size_of::<Params>())),
		entry(2, PICTURE),
		entry(3, SAMPLER),
	]
}

/// The same for the sky of an atmosphere: its tables in the place of the
/// picture.
const fn air_layout_entries() -> [wgpu::BindGroupLayoutEntry; 6] {
	[
		entry(0, uniform(size_of::<crate::prepare::CameraUniform>())),
		entry(1, uniform(size_of::<Params>())),
		entry(3, SAMPLER),
		entry(4, uniform(size_of::<AirUniform>())),
		entry(5, PICTURE),
		entry(6, PICTURE),
	]
}

/// What a view keeps between frames: its own parameter buffer.
#[derive(Default)]
struct ViewParams(Option<wgpu::Buffer>);

pub struct Sky {
	intensity: f32,
	layout: Option<LayoutId>,
	air_layout: Option<LayoutId>,
	/// The picture of the default sky, for a view with no `Environment`.
	fallback: Option<wgpu::TextureView>,
	// The pass of one view is prepared and recorded before the next view's.
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
}

impl Default for Sky {
	fn default() -> Self {
		Self {
			intensity: 1.0,
			layout: None,
			air_layout: None,
			fallback: None,
			pipeline: None,
			group: None,
		}
	}
}

impl RenderPass for Sky {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.sky", "Sky", PassCategory::Geometry)
			.input(InputDesc::write("color", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("atmosphere", SlotKind::data(data::ATMOSPHERE)).optional())
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 64.0)
					.tooltip("A multiplier of the sky"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.intensity = params.float("intensity").unwrap_or(1.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.air_layout = Some(ctx.cache.layout(&air_layout_entries()));
		self.fallback = Some(default_sky(ctx.device, ctx.queue, 1.0));
		if ctx.cache.named_shader(shaders::SKY).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::SKY)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.pipeline = None;
		self.group = None;
		let (Some(camera), Some(shader), Some(format)) = (
			ctx.data::<CameraData>("camera").cloned(),
			ctx.cache.named_shader(shaders::SKY),
			ctx.texture_format("color"),
		) else {
			return PassAction::Skip;
		};
		let air = ctx.data::<AtmosphereData>("atmosphere").cloned();
		let (layout_id, picture, intensity) = if air.is_some() {
			(self.air_layout, None, 1.0)
		} else {
			let Some(environment) = ctx.data::<EnvironmentData>("environment").cloned() else {
				return PassAction::Skip;
			};
			// A picture that is not loaded yet: nothing to draw. A view with no
			// picture by design gets the default sky.
			let texture = match (environment.texture, &self.fallback) {
				(Some(texture), _) => texture,
				(None, Some(sky)) if environment.default_sky => sky.clone(),
				_ => return PassAction::Skip,
			};
			(self.layout, Some(texture), environment.intensity)
		};
		let Some((layout_id, layout)) = layout_id.and_then(|id| Some((id, ctx.cache.get_layout(id).cloned()?))) else {
			return PassAction::Skip;
		};
		let params = Params {
			intensity: self.intensity * intensity,
			_pad: [0.0; 3],
		};
		let device = ctx.device;
		let buffer = ctx
			.view_state::<ViewParams>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Sky"),
					size: size_of::<Params>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&params));
		let view = wgpu::BindingResource::TextureView;
		let (camera, buffer) = (camera.buffer.as_entire_binding(), buffer.as_entire_binding());
		self.group = match (&air, &picture) {
			(Some(air), _) => {
				let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
				let mut group = entries([
					camera,
					buffer,
					wgpu::BindingResource::Sampler(&sampler),
					air.uniform.as_entire_binding(),
					view(&air.sky),
					view(&air.way_out),
				]);
				// There is no picture, which is 2.
				for entry in &mut group[2..] {
					entry.binding += 1;
				}
				Some(ctx.bind_group(&layout, &group))
			}
			(None, Some(picture)) => {
				let sampler = ctx.cache.sampler(&SamplerKey {
					address_mode: wgpu::AddressMode::Repeat,
					..SamplerKey::LINEAR_CLAMP
				});
				Some(ctx.bind_group(
					&layout,
					&entries([camera, buffer, view(picture), wgpu::BindingResource::Sampler(&sampler)]),
				))
			}
			(None, None) => None,
		};
		let key = PipelineKey {
			layouts: vec![layout_id],
			fragment_entry: Some(if air.is_some() { "fs_air" } else { "fs_main" }),
			depth_stencil: Some(wgpu::DepthStencilState {
				format: DEPTH_FORMAT,
				depth_write_enabled: Some(false),
				depth_compare: Some(crate::depth::COMPARE),
				stencil: wgpu::StencilState::default(),
				bias: wgpu::DepthBiasState::default(),
			}),
			multisample: wgpu::MultisampleState {
				count: ctx.texture_samples("color").unwrap_or(1),
				..wgpu::MultisampleState::default()
			},
			..PipelineKey::new(shader, format)
		};
		self.pipeline = Some(ctx.cache.pipeline(&key));
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let mut pass = ctx
			.begin_render_pass("sky", &[("color", wgpu::Color::BLACK)], Some("depth"))
			.ok_or_else(|| ZenithError::Other("sky: the color or the depth is not bound".into()))?;
		let (Some(pipeline), Some(group)) = (self.pipeline.and_then(|id| cache.get_pipeline(id)), &self.group) else {
			return Ok(());
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.draw(0..3, 0..1);
		Ok(())
	}
}

/// The default sky as an equirectangular picture one pixel wide.
///
/// A blue sky over a pale horizon, a grey ground under it. The rows go from the
/// zenith (the top) to the nadir (the bottom). `saturation` 1 is the sky that
/// is seen.
pub fn default_sky(device: &wgpu::Device, queue: &wgpu::Queue, saturation: f32) -> wgpu::TextureView {
	const ROWS: u32 = 256;
	const ZENITH: [f32; 3] = [0.03, 0.20, 1.10];
	const HORIZON: [f32; 3] = [0.45, 0.70, 1.15];
	const GROUND: [f32; 3] = [0.30, 0.31, 0.33];
	let mut texels = Vec::with_capacity(ROWS as usize * 4);
	for row in 0..ROWS {
		// How high the direction is, as an angle: 1 at the top, -1 at the
		// bottom.
		let up = 1.0 - 2.0 * (row as f32 + 0.5) / ROWS as f32;
		let sky_amount = up.clamp(0.0, 1.0).sqrt();
		let ground_amount = ((-up) / 0.15).clamp(0.0, 1.0);
		let color = [0, 1, 2].map(|channel: usize| {
			let sky = (ZENITH[channel] - HORIZON[channel]).mul_add(sky_amount, HORIZON[channel]);
			(GROUND[channel] - sky).mul_add(ground_amount, sky)
		});
		let grey = glam::Vec3::from(color).dot(glam::Vec3::new(0.2126, 0.7152, 0.0722));
		for channel in color {
			texels.push(half::f16::from_f32((channel - grey).mul_add(saturation, grey)).to_bits());
		}
		texels.push(half::f16::from_f32(1.0).to_bits());
	}
	let texture = device.create_texture(&wgpu::TextureDescriptor {
		label: Some("Zenith Default Sky"),
		size: wgpu::Extent3d {
			width: 1,
			height: ROWS,
			depth_or_array_layers: 1,
		},
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: wgpu::TextureFormat::Rgba16Float,
		usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
		view_formats: &[],
	});
	queue.write_texture(
		texture.as_image_copy(),
		bytemuck::cast_slice(&texels),
		wgpu::TexelCopyBufferLayout {
			offset: 0,
			bytes_per_row: Some(8),
			rows_per_image: Some(ROWS),
		},
		wgpu::Extent3d {
			width: 1,
			height: ROWS,
			depth_or_array_layers: 1,
		},
	);
	texture.create_view(&wgpu::TextureViewDescriptor::default())
}
