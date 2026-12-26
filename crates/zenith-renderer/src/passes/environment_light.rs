//! `zenith.environment_light`: the light of the sky, made ready for the passes
//! that shade.
//!
//! From the picture of the environment (or the default sky) it makes nine
//! spherical harmonics, the light on matte surfaces, and a picture blurred for
//! each roughness, the reflections of glossy ones. That is done once, in
//! compute passes, and again only when the picture or a parameter changes.
//! Without the node the shaders look at the picture itself, which is rougher.

use zenith_error::{ZResult, ZenithError};

use super::{atmosphere::AtmosphereData, inputs::EnvironmentData, sky::default_sky};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, pass::data,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The size of the sharpest level.
pub(super) const SIZE: (u32, u32) = (512, 256);
/// The sizes of the copy of the sky: 512 x 256 down to 4 x 2.
pub(super) const COPY_LEVELS: u32 = 8;
/// The levels of roughness, from a mirror to a matte surface: 512 x 256 down to
/// 16 x 8.
pub(super) const ROUGH_LEVELS: u32 = 6;
/// The blue of the default sky is stronger than that of a real one, for the
/// eye; things lit by it as it is would look painted.
const DEFAULT_SKY_SATURATION: f32 = 0.5;
/// The size of the copy the harmonics are summed from: 64 x 32.
const HARMONICS_LEVEL: u32 = 3;

/// The data `environment_light`.
#[derive(Clone, Debug)]
pub struct EnvironmentLightData {
	/// Equirectangular; a level for each roughness, evenly from 0 to 1.
	pub specular: wgpu::TextureView,
	pub levels: u32,
	/// Nine colors (`vec4`): spherical harmonics of the light on a matte
	/// surface.
	pub harmonics: wgpu::Buffer,
	/// How strong the matte and the glossy part are.
	pub diffuse: f32,
	pub glossy: f32,
	/// The flat ambient light of the lights node stays on top of the sky.
	pub flat_ambient: bool,
}

/// A step of the work: a dispatch.
pub(super) struct Step {
	pub pipeline: ComputePipelineId,
	pub group: wgpu::BindGroup,
	/// Of the picture that is written.
	pub size: (u32, u32),
}

/// What a view keeps: the result, and what it was made from.
#[derive(Default)]
struct Made {
	from: Option<(wgpu::TextureView, u64, u32, [ComputePipelineId; 4])>,
	specular: Option<wgpu::TextureView>,
	harmonics: Option<wgpu::Buffer>,
}

pub struct EnvironmentLight {
	diffuse: f32,
	glossy: f32,
	max_brightness: f32,
	flat_ambient: bool,
	layout: Option<LayoutId>,
	default_sky: Option<wgpu::TextureView>,
	// The work of the view that is prepared, if it has any.
	steps: Vec<Step>,
}

impl Default for EnvironmentLight {
	fn default() -> Self {
		Self {
			diffuse: 1.0,
			glossy: 1.0,
			max_brightness: 64.0,
			flat_ambient: false,
			layout: None,
			default_sky: None,
			steps: Vec::new(),
		}
	}
}

/// What the steps of the blur are bound to.
pub(super) struct Bench<'a> {
	pub layout: &'a wgpu::BindGroupLayout,
	pub sampler: &'a wgpu::Sampler,
	pub harmonics: &'a wgpu::Buffer,
}

impl Bench<'_> {
	#[allow(clippy::cast_precision_loss)] // sizes of pictures
	fn step(
		&self,
		device: &wgpu::Device,
		pipeline: ComputePipelineId,
		from: &wgpu::TextureView,
		to: &wgpu::TextureView,
		size: (u32, u32),
		rest: [f32; 4],
	) -> Step {
		use wgpu::util::DeviceExt;

		let numbers: [[f32; 4]; 2] = [
			[size.0 as f32, size.1 as f32, rest[0], rest[1]],
			[rest[2], rest[3], 0.0, 0.0],
		];
		let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Sky Step"),
			contents: bytemuck::cast_slice(&numbers),
			usage: wgpu::BufferUsages::UNIFORM,
		});
		Step {
			pipeline,
			group: device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("Zenith Sky Step"),
				layout: self.layout,
				entries: &[
					wgpu::BindGroupEntry {
						binding: 0,
						resource: params.as_entire_binding(),
					},
					wgpu::BindGroupEntry {
						binding: 1,
						resource: wgpu::BindingResource::Sampler(self.sampler),
					},
					wgpu::BindGroupEntry {
						binding: 2,
						resource: wgpu::BindingResource::TextureView(from),
					},
					wgpu::BindGroupEntry {
						binding: 3,
						resource: wgpu::BindingResource::TextureView(to),
					},
					wgpu::BindGroupEntry {
						binding: 4,
						resource: self.harmonics.as_entire_binding(),
					},
				],
			}),
			size,
		}
	}

	/// The steps that blur the picture in level 0 of `copy` (made by
	/// [`sky_texture`] with [`COPY_LEVELS`]) for each roughness, into `levels`.
	#[allow(clippy::cast_precision_loss)] // a few levels
	pub(super) fn blur(
		&self,
		device: &wgpu::Device,
		[halve, prefilter]: [ComputePipelineId; 2],
		copy: &wgpu::Texture,
		levels: &[wgpu::TextureView],
	) -> Vec<Step> {
		let mut steps = Vec::new();
		for level in 1..COPY_LEVELS {
			let (from, to) = (level_view(copy, level - 1), level_view(copy, level));
			steps.push(self.step(device, halve, &from, &to, level_size(level), [0.0; 4]));
		}
		let whole = copy.create_view(&wgpu::TextureViewDescriptor::default());
		for (level, to) in (0..).zip(levels) {
			let roughness = level as f32 / (levels.len() - 1).max(1) as f32;
			steps.push(self.step(
				device,
				prefilter,
				&whole,
				to,
				level_size(level),
				[0.0, 0.0, roughness, COPY_LEVELS as f32],
			));
		}
		steps
	}
}

/// Records `steps`.
pub(super) fn run_steps(ctx: &mut ExecContext<'_>, label: &str, steps: &[Step]) {
	if steps.is_empty() {
		return;
	}
	let cache = ctx.cache;
	let mut pass = ctx.begin_compute_pass(label);
	for step in steps {
		let Some(pipeline) = cache.get_compute_pipeline(step.pipeline) else {
			continue;
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, &step.group, &[]);
		pass.dispatch_workgroups(step.size.0.div_ceil(8), step.size.1.div_ceil(8), 1);
	}
}

pub(super) const fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 5] {
	const fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
		wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		}
	}
	const fn buffer(ty: wgpu::BufferBindingType) -> wgpu::BindingType {
		wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: None,
		}
	}
	[
		entry(0, buffer(wgpu::BufferBindingType::Uniform)),
		entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
		entry(
			2,
			wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: true },
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
		),
		entry(
			3,
			wgpu::BindingType::StorageTexture {
				access: wgpu::StorageTextureAccess::WriteOnly,
				format: FORMAT,
				view_dimension: wgpu::TextureViewDimension::D2,
			},
		),
		entry(4, buffer(wgpu::BufferBindingType::Storage { read_only: false })),
	]
}

pub(super) fn sky_texture(device: &wgpu::Device, label: &str, levels: u32) -> wgpu::Texture {
	device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size: wgpu::Extent3d {
			width: SIZE.0,
			height: SIZE.1,
			depth_or_array_layers: 1,
		},
		mip_level_count: levels,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: FORMAT,
		usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
		view_formats: &[],
	})
}

pub(super) fn level_view(texture: &wgpu::Texture, level: u32) -> wgpu::TextureView {
	texture.create_view(&wgpu::TextureViewDescriptor {
		base_mip_level: level,
		mip_level_count: Some(1),
		..wgpu::TextureViewDescriptor::default()
	})
}

const fn level_size(level: u32) -> (u32, u32) {
	(SIZE.0 >> level, SIZE.1 >> level)
}

impl EnvironmentLight {
	/// The dispatches that make the light of `source`, and what they make.
	#[allow(clippy::cast_precision_loss)] // sizes of pictures
	fn plan(
		&self,
		ctx: &mut PrepareContext<'_>,
		source: &wgpu::TextureView,
		[shrink, halve, irradiance, prefilter]: [ComputePipelineId; 4],
	) -> Option<(Vec<Step>, wgpu::TextureView, wgpu::Buffer)> {
		let layout = ctx.cache.get_layout(self.layout?).cloned()?;
		let sampler = ctx.cache.sampler(&SamplerKey {
			address_mode: wgpu::AddressMode::Repeat,
			..SamplerKey::LINEAR_CLAMP
		});
		let device = ctx.device;
		let copy = sky_texture(device, "Zenith Sky Copy", COPY_LEVELS);
		let specular = sky_texture(device, "Zenith Sky Reflections", ROUGH_LEVELS);
		let harmonics = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Zenith Sky Harmonics"),
			size: 9 * 16,
			usage: wgpu::BufferUsages::STORAGE,
			mapped_at_creation: false,
		});
		let bench = Bench {
			layout: &layout,
			sampler: &sampler,
			harmonics: &harmonics,
		};
		// Enough looks that no texel of a large picture is passed over.
		let source_size = source.texture().size();
		let looks = source_size
			.width
			.div_ceil(SIZE.0)
			.max(source_size.height.div_ceil(SIZE.1));
		let mut steps = vec![bench.step(
			device,
			shrink,
			source,
			&level_view(&copy, 0),
			SIZE,
			[looks.min(16) as f32, self.max_brightness, 0.0, 0.0],
		)];
		let levels: Vec<_> = (0..ROUGH_LEVELS).map(|level| level_view(&specular, level)).collect();
		steps.extend(bench.blur(device, [halve, prefilter], &copy, &levels));
		// It writes the buffer only; the picture bound is not touched. Before
		// the blurs or after them, the copy is the same.
		steps.push(bench.step(
			device,
			irradiance,
			&level_view(&copy, HARMONICS_LEVEL),
			&levels[0],
			(1, 1),
			[0.0; 4],
		));
		let specular = specular.create_view(&wgpu::TextureViewDescriptor::default());
		Some((steps, specular, harmonics))
	}
}

impl RenderPass for EnvironmentLight {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.environment_light", "Environment Light", PassCategory::Lighting)
			// In the place of the picture of the environment.
			.input(InputDesc::read("atmosphere", SlotKind::data(data::ATMOSPHERE)).optional())
			.output(OutputDesc::data("environment_light", data::ENVIRONMENT_LIGHT))
			.param(
				ParamDesc::float("diffuse", 1.0)
					.range(0.0, 16.0)
					.tooltip("How strong the light of the sky is on matte surfaces"),
			)
			.param(
				ParamDesc::float("specular", 1.0)
					.range(0.0, 16.0)
					.tooltip("How strong the sky is in reflections"),
			)
			.param(
				ParamDesc::float("max_brightness", 64.0)
					.range(1.0, 65000.0)
					.tooltip("The brightest light of the picture that counts: the sun in it has a light of its own"),
			)
			.param(
				ParamDesc::bool("flat_ambient", false)
					.tooltip("Keep the flat ambient light of the lights node on top of the sky"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.diffuse = params.float("diffuse").unwrap_or(1.0).max(0.0);
		self.glossy = params.float("specular").unwrap_or(1.0).max(0.0);
		self.max_brightness = params.float("max_brightness").unwrap_or(64.0).clamp(1.0, 65000.0);
		self.flat_ambient = params.bool("flat_ambient").unwrap_or(false);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.default_sky = Some(default_sky(ctx.device, ctx.queue, DEFAULT_SKY_SATURATION));
		if ctx.cache.named_shader(shaders::ENVIRONMENT).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::ENVIRONMENT)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let (Some(layout), Some(shader)) = (self.layout, ctx.cache.named_shader(shaders::ENVIRONMENT)) else {
			return PassAction::Skip;
		};
		// The picture, its version (that of the atmosphere is drawn anew) and
		// its strength.
		let (source, version, intensity) = if let Some(air) = ctx.data::<AtmosphereData>("atmosphere") {
			(air.picture.clone(), air.picture_version, 1.0)
		} else {
			let Some(environment) = ctx.data::<EnvironmentData>("environment").cloned() else {
				return PassAction::Skip;
			};
			let source = match (environment.texture, &self.default_sky) {
				(Some(texture), _) => texture,
				(None, Some(sky)) if environment.default_sky => sky.clone(),
				_ => return PassAction::Skip,
			};
			(source, 0, environment.intensity)
		};
		let pipelines = ["shrink", "halve", "irradiance", "prefilter"].map(|entry| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout],
			})
		});
		let from = (source, version, self.max_brightness.to_bits(), pipelines);
		if ctx.view_state::<Made>().from.as_ref() != Some(&from) {
			if pipelines.iter().any(|id| ctx.cache.get_compute_pipeline(*id).is_none()) {
				return PassAction::Skip;
			}
			let Some((steps, specular, harmonics)) = self.plan(ctx, &from.0, pipelines) else {
				return PassAction::Skip;
			};
			self.steps = steps;
			*ctx.view_state::<Made>() = Made {
				from: Some(from),
				specular: Some(specular),
				harmonics: Some(harmonics),
			};
		}
		let made = ctx.view_state::<Made>();
		let (Some(specular), Some(harmonics)) = (made.specular.clone(), made.harmonics.clone()) else {
			return PassAction::Skip;
		};
		ctx.set_data(
			"environment_light",
			EnvironmentLightData {
				specular,
				levels: ROUGH_LEVELS,
				harmonics,
				diffuse: self.diffuse * intensity,
				glossy: self.glossy * intensity,
				flat_ambient: self.flat_ambient,
			},
		);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		run_steps(ctx, "environment light", &self.steps);
		Ok(())
	}
}
