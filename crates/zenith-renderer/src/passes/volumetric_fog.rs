//! `zenith.volumetric_fog`: fog that is lit by the sun and the lamps, with the
//! shadows of what stands in their way: shafts of light through a window.
//!
//! What the camera sees up to `distance` is cut into cells (a 3D texture). A
//! compute step asks each cell once a frame, at another place in it each time,
//! how much light it sends to the eye, and keeps the mean over the frames; a
//! second one adds the cells up from the eye outward; and the picture is drawn
//! through the result by its depth. Past `distance` the fog goes on by the
//! formula of `zenith.fog`, lit as it is there, so the node takes the place of
//! that one.
//!
//! Link what lights the scene: the shadow maps, the grid of lights, the light
//! of the sky, and the light field, if there is one: without it a room is
//! filled with the light of the sky.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec4};
use zenith_error::{ZResult, ZenithError};

use super::{
	environment_light::EnvironmentLightData,
	fullscreen::{In, StepDesc, Steps, Target},
	inputs::{CameraData, LightsData},
	light_probes::{LightFieldData, entries},
	light_shadows::LightShadowInfo,
	shadow::ShadowInfo,
	shadow_tiles::ShadowTile,
};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId, SamplerKey},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	prepare::cluster,
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Nine colors: the harmonics of [`EnvironmentLightData`].
const HARMONICS_BYTES: u64 = 9 * 16;
/// The slices are as thick as they are for this depth up to it, and get thicker
/// after.
const FIRST: f32 = 1.0;

/// `Fog` of `volumetric_fog.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct FogUniform {
	sun: ShadowInfo,
	before: [[f32; 4]; 4],
	before_depth: [f32; 4],
	moved: [f32; 4],
	cells: [f32; 4],
	reach: [f32; 4],
	medium: [f32; 4],
	color: [f32; 4],
	ambient: [f32; 4],
	lamp_shadows: [f32; 4],
	cluster: [f32; 4],
}

/// The 3D textures of a view.
struct Volumes {
	size: [u32; 3],
	/// The cells of this frame and of the last, in turn.
	cells: [wgpu::TextureView; 2],
	/// The light and what is left of it from the eye to each slice.
	sum: wgpu::TextureView,
}

impl Volumes {
	fn new(device: &wgpu::Device, size: [u32; 3]) -> Self {
		let make = |label| {
			device
				.create_texture(&wgpu::TextureDescriptor {
					label: Some(label),
					size: wgpu::Extent3d {
						width: size[0],
						height: size[1],
						depth_or_array_layers: size[2],
					},
					mip_level_count: 1,
					sample_count: 1,
					dimension: wgpu::TextureDimension::D3,
					format: FORMAT,
					usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
					view_formats: &[],
				})
				.create_view(&wgpu::TextureViewDescriptor::default())
		};
		Self {
			size,
			cells: [make("Zenith Fog Cells A"), make("Zenith Fog Cells B")],
			sum: make("Zenith Fog Sum"),
		}
	}
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewFog {
	volumes: Option<Volumes>,
	uniform: Option<wgpu::Buffer>,
	/// The camera of the last frame: its place, its matrix to clip space
	/// without the jitter, and that to view space.
	before: Option<(DVec3, Mat4, Mat4)>,
	frame: u32,
	/// How many frames went into the mean.
	filled: u16,
}

/// The stand-ins for what a graph does not give.
struct Defaults {
	depth: wgpu::TextureView,
	/// No squares, no grid, no light of the sky.
	zeros: wgpu::Buffer,
}

/// The compute steps of the view that is prepared.
struct Work {
	scatter: ComputePipelineId,
	integrate: ComputePipelineId,
	field: wgpu::BindGroup,
	scatter_group: wgpu::BindGroup,
	integrate_group: wgpu::BindGroup,
	size: [u32; 3],
}

pub struct VolumetricFog {
	color: [f32; 3],
	density: f32,
	height_falloff: f32,
	base_height: f32,
	anisotropy: f32,
	distance: f32,
	ambient: f32,
	sky_amount: f32,
	sky_distance: f32,
	cell_pixels: u32,
	slices: u32,
	memory: f32,
	layout: Option<LayoutId>,
	/// Group 0 of a view with no light field.
	empty: Option<LayoutId>,
	defaults: Option<Defaults>,
	work: Option<Work>,
	steps: Steps,
}

impl Default for VolumetricFog {
	fn default() -> Self {
		Self {
			color: [1.0; 3],
			density: 0.02,
			height_falloff: 0.1,
			base_height: 0.0,
			anisotropy: 0.5,
			distance: 64.0,
			ambient: 1.0,
			sky_amount: 0.5,
			sky_distance: 2000.0,
			cell_pixels: 12,
			slices: 64,
			memory: 0.95,
			layout: None,
			empty: None,
			defaults: None,
			work: None,
			steps: Steps::default(),
		}
	}
}

fn layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
	let buffer = |ty| wgpu::BindingType::Buffer {
		ty,
		has_dynamic_offset: false,
		min_binding_size: None,
	};
	let uniform = buffer(wgpu::BufferBindingType::Uniform);
	let storage = buffer(wgpu::BufferBindingType::Storage { read_only: true });
	let depth = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Depth,
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	};
	let volume = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Float { filterable: true },
		view_dimension: wgpu::TextureViewDimension::D3,
		multisampled: false,
	};
	let written = wgpu::BindingType::StorageTexture {
		access: wgpu::StorageTextureAccess::WriteOnly,
		format: FORMAT,
		view_dimension: wgpu::TextureViewDimension::D3,
	};
	let compare = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison);
	let filter = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
	(0..)
		.zip([
			uniform, uniform, uniform, storage, storage, depth, compare, depth, storage, storage, depth, volume,
			filter, written,
		])
		.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		})
		.collect()
}

impl RenderPass for VolumetricFog {
	#[allow(clippy::too_many_lines)] // the parameters are long to write down
	fn describe() -> PassDesc {
		PassDesc::new("zenith.volumetric_fog", "Volumetric Fog", PassCategory::Lighting)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("shadow_map", SlotKind::Depth).optional())
			.input(InputDesc::read("light_shadows", SlotKind::Depth).optional())
			.input(InputDesc::read("light_grid", SlotKind::Buffer).optional())
			.input(InputDesc::read("environment_light", SlotKind::data(data::ENVIRONMENT_LIGHT)).optional())
			.input(InputDesc::read("light_field", SlotKind::data(data::LIGHT_FIELD)).optional())
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::color("color", [1.0; 4])
					.tooltip("The share of the light the fog gives back (linear): white is mist, a brown is dust"),
			)
			.param(
				ParamDesc::float("density", 0.02)
					.range(0.0, 2.0)
					.tooltip("How thick the fog is at the base height, per meter"),
			)
			.param(
				ParamDesc::float("height_falloff", 0.1)
					.range(0.0, 4.0)
					.tooltip("How fast the fog thins out upward, per meter; 0 is the same at every height"),
			)
			.param(
				ParamDesc::float("base_height", 0.0)
					.range(-10000.0, 10000.0)
					.tooltip("The height (world y) the density is given for"),
			)
			.param(ParamDesc::float("anisotropy", 0.5).range(-0.9, 0.9).tooltip(
				"How much the light goes on forward: with more, the fog is brightest when you look toward the light",
			))
			.param(ParamDesc::float("distance", 64.0).range(4.0, 1000.0).tooltip(
				"How far there are shafts of light in the fog, in meters; past it the fog goes on as it is there",
			))
			.param(
				ParamDesc::float("ambient", 1.0)
					.range(0.0, 16.0)
					.tooltip("How strong the light from all sides is in the fog"),
			)
			.param(
				ParamDesc::float("sky_fog", 0.5)
					.range(0.0, 1.0)
					.tooltip("How much the sky is fogged past the distance: the haze at the horizon"),
			)
			.param(
				ParamDesc::float("sky_distance", 2000.0)
					.range(1.0, 100_000.0)
					.tooltip("How far away the sky is taken to be"),
			)
			.param(
				ParamDesc::int("cell_pixels", 12)
					.range(4.0, 64.0)
					.tooltip("The side of a cell on the screen: less is finer, and costs more"),
			)
			.param(
				ParamDesc::int("slices", 64)
					.range(16.0, 256.0)
					.tooltip("The cells along the way to the distance"),
			)
			.param(ParamDesc::float("memory", 0.95).range(0.0, 0.99).tooltip(
				"The share of the last frame in a cell: more is calmer, and slower to follow a light that moves",
			))
	}

	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped first
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, default: f32, low, high| params.float(name).unwrap_or(default).clamp(low, high);
		let int = |name, default: i64, low, high| params.int(name).unwrap_or(default).clamp(low, high) as u32;
		let [r, g, b, _] = params.vec4("color").unwrap_or([1.0; 4]);
		self.color = [r, g, b].map(|share| share.clamp(0.0, 1.0));
		self.density = float("density", 0.02, 0.0, 100.0);
		self.height_falloff = float("height_falloff", 0.1, 0.0, 100.0);
		self.base_height = params.float("base_height").unwrap_or(0.0);
		self.anisotropy = float("anisotropy", 0.5, -0.9, 0.9);
		self.distance = float("distance", 64.0, 4.0, 1000.0);
		self.ambient = float("ambient", 1.0, 0.0, 16.0);
		self.sky_amount = float("sky_fog", 0.5, 0.0, 1.0);
		self.sky_distance = float("sky_distance", 2000.0, 1.0, 100_000.0);
		self.cell_pixels = int("cell_pixels", 12, 4, 64);
		self.slices = int("slices", 64, 16, 256);
		self.memory = float("memory", 0.95, 0.0, 0.99);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::VOLUMETRIC_FOG).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::VOLUMETRIC_FOG)));
		}
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.empty = Some(ctx.cache.layout(&[]));
		// Never looked at: a view with no shadow map has no cascades either.
		let depth = ctx.device.create_texture(&wgpu::TextureDescriptor {
			label: Some("Zenith No Shadows"),
			size: wgpu::Extent3d::default(),
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: DEPTH_FORMAT,
			usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
			view_formats: &[],
		});
		self.defaults = Some(Defaults {
			depth: depth.create_view(&wgpu::TextureViewDescriptor::default()),
			zeros: ctx.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith No Fog Lights"),
				size: HARMONICS_BYTES.max(size_of::<ShadowTile>() as u64),
				usage: wgpu::BufferUsages::STORAGE,
				mapped_at_creation: false,
			}),
		});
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
		let Some(work) = &self.work else {
			return Ok(());
		};
		let [x, y, z] = work.size;
		let cache = ctx.cache;
		if let (Some(scatter), Some(integrate)) = (
			cache.get_compute_pipeline(work.scatter),
			cache.get_compute_pipeline(work.integrate),
		) {
			let mut pass = ctx.begin_compute_pass("volumetric fog");
			pass.set_pipeline(scatter);
			pass.set_bind_group(0, &work.field, &[]);
			pass.set_bind_group(1, &work.scatter_group, &[]);
			pass.dispatch_workgroups(x.div_ceil(4), y.div_ceil(4), z.div_ceil(4));
			pass.set_pipeline(integrate);
			pass.set_bind_group(1, &work.integrate_group, &[]);
			pass.dispatch_workgroups(x.div_ceil(8), y.div_ceil(8), 1);
		}
		self.steps.run(ctx, "volumetric fog")
	}
}

impl VolumetricFog {
	#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // small numbers
	#[allow(clippy::too_many_lines)] // the groups are long to write down
	fn prepare_work(&self, ctx: &mut PrepareContext<'_>, steps: &mut Steps) -> Option<Work> {
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let lights = ctx.data::<LightsData>("lights").cloned()?;
		let hdr = ctx.texture("hdr").cloned()?;
		let depth = ctx.texture("depth").cloned()?;
		let (width, height) = ctx.texture_size("hdr")?;
		let defaults = self.defaults.as_ref()?;
		let (layout_id, empty_id) = (self.layout?, self.empty?);
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let empty = ctx.cache.get_layout(empty_id).cloned()?;
		let device = ctx.device;

		let mut fog = FogUniform {
			reach: [FIRST, self.distance, (self.distance / FIRST).ln_1p(), 0.0],
			medium: [
				self.density,
				self.height_falloff,
				(f64::from(self.base_height) - camera.position.y) as f32,
				self.anisotropy,
			],
			color: [self.color[0], self.color[1], self.color[2], self.ambient],
			ambient: lights.uniform.ambient,
			..FogUniform::default()
		};
		fog.ambient[3] = 0.0;

		// What lights the fog.
		let sky = ctx.data::<EnvironmentLightData>("environment_light").cloned();
		if let Some(sky) = &sky {
			if !sky.flat_ambient {
				fog.ambient = [0.0; 4];
			}
			fog.ambient[3] = sky.diffuse;
		}
		let harmonics = sky.as_ref().map_or(&defaults.zeros, |sky| &sky.harmonics).clone();
		let shadow = match (
			ctx.texture("shadow_map").cloned(),
			ctx.note::<ShadowInfo>("shadow_map").copied(),
		) {
			(Some(map), Some(info)) => {
				fog.sun = info;
				map
			}
			_ => defaults.depth.clone(),
		};
		let (atlas, tiles) = match (
			ctx.texture("light_shadows").cloned(),
			ctx.note::<LightShadowInfo>("light_shadows").cloned(),
		) {
			(Some(atlas), Some(info)) => {
				fog.lamp_shadows = info.params;
				fog.cluster[3] = info.light_size;
				(atlas, info.tiles)
			}
			_ => (defaults.depth.clone(), defaults.zeros.clone()),
		};
		let grid = ctx
			.buffer("light_grid")
			.filter(|grid| cluster::grid_fits(grid.size(), lights.count))
			.cloned();
		if grid.is_some() {
			let (near, far) = (camera.uniform.viewport[2], camera.uniform.viewport[3]);
			fog.cluster[0] = cluster::depth_range(near, far).0;
			fog.cluster[1] = cluster::slice_scale(near, far);
			fog.cluster[2] = 1.0;
		}
		let grid = grid.unwrap_or_else(|| defaults.zeros.clone());
		let field = ctx.data::<LightFieldData>("light_field").cloned();

		// The cells, and those of the last frame.
		let size = [
			width.div_ceil(self.cell_pixels).max(1),
			height.div_ceil(self.cell_pixels).max(1),
			self.slices,
		];
		let view_matrix = Mat4::from_cols_array_2d(&camera.uniform.view);
		let view_proj = Mat4::from_cols_array_2d(&camera.uniform.proj) * view_matrix;
		let state = ctx.view_state::<ViewFog>();
		if state.volumes.as_ref().is_none_or(|volumes| volumes.size != size) {
			state.volumes = Some(Volumes::new(device, size));
			state.filled = 0;
		}
		state.frame = state.frame.wrapping_add(1);
		if let Some((position, before, before_view)) = state.before {
			fog.before = before.to_cols_array_2d();
			fog.before_depth = (-before_view.row(2)).to_array();
			// The first frames count the same, until there are as many as the
			// memory holds.
			let filled = f32::from(state.filled);
			let share = self.memory.min(filled / (filled + 1.0));
			fog.moved = (camera.position - position).as_vec3().extend(share).to_array();
		}
		state.before = Some((camera.position, view_proj, view_matrix));
		state.filled = state.filled.saturating_add(1);
		fog.cells = Vec4::new(
			size[0] as f32,
			size[1] as f32,
			size[2] as f32,
			(state.frame % 4096) as f32,
		)
		.to_array();
		let flip = state.frame as usize % 2;
		let volumes = state.volumes.as_ref()?;
		let (now, last, sum) = (
			volumes.cells[flip].clone(),
			volumes.cells[1 - flip].clone(),
			volumes.sum.clone(),
		);
		let uniform = state
			.uniform
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Volumetric Fog"),
					size: size_of::<FogUniform>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&uniform, 0, bytemuck::bytes_of(&fog));

		let shader = ctx.cache.named_shader(shaders::VOLUMETRIC_FOG)?;
		let field_layout = field.as_ref().map_or(empty_id, |field| field.layout);
		let mut pipeline = |entry| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![field_layout, layout_id],
			})
		};
		let scatter = pipeline(if field.is_some() { "scatter_field" } else { "scatter" });
		let integrate = pipeline("integrate");
		let compare = ctx.cache.sampler(&SamplerKey {
			mipmap_filter: wgpu::MipmapFilterMode::Nearest,
			compare: Some(crate::depth::COMPARE),
			..SamplerKey::LINEAR_CLAMP
		});
		let linear = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let view = wgpu::BindingResource::TextureView;
		let mut group = |from: &wgpu::TextureView, to: &wgpu::TextureView| {
			ctx.bind_group(
				&layout,
				&entries([
					uniform.as_entire_binding(),
					camera.buffer.as_entire_binding(),
					lights.buffer.as_entire_binding(),
					lights.lights.as_entire_binding(),
					grid.as_entire_binding(),
					view(&shadow),
					wgpu::BindingResource::Sampler(&compare),
					view(&atlas),
					tiles.as_entire_binding(),
					harmonics.as_entire_binding(),
					view(&depth),
					wgpu::BindingResource::TextureView(from),
					wgpu::BindingResource::Sampler(&linear),
					wgpu::BindingResource::TextureView(to),
				]),
			)
		};
		let scatter_group = group(&last, &now);
		let integrate_group = group(&now, &sum);
		let field = field.map_or_else(|| ctx.bind_group(&empty, &[]), |field| field.group);

		let numbers = [
			[fog.reach[0], fog.reach[1], fog.reach[2], size[2] as f32],
			fog.medium,
			[self.sky_amount, self.sky_distance, 0.0, 0.0],
		];
		steps
			.add(
				ctx,
				&StepDesc {
					shader: shaders::VOLUMETRIC_FOG,
					entry: "apply",
					format: FORMAT,
					inputs: &[
						In::Color(&hdr),
						In::Depth(&depth),
						In::Volume(&sum),
						In::Volume(&now),
						In::Uniform(&camera.buffer),
					],
					params: &numbers,
					additive: false,
				},
				Target::Slot("color"),
			)
			.then_some(Work {
				scatter,
				integrate,
				field,
				scatter_group,
				integrate_group,
				size,
			})
	}
}
