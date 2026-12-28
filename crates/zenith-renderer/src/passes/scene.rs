//! What the passes that draw meshes share: group 0 (the camera, the lights,
//! the environment, the shadow map) and the way a list of batches is drawn.
//!
//! WebGPU allows four bind groups, so what a graph gives a pass is put
//! together here, in one: a pass that is not given the lights, the
//! environment or the shadow map gets a neutral stand-in for it, and the one
//! shader serves every case.

use std::ops::Range;

use bevy_ecs::entity::Entity;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::{
	ao::AoInfo,
	bounced_light::BOUNCED_FORMAT,
	contact_shadows::ContactShadowInfo,
	decals::DecalsData,
	environment_light::EnvironmentLightData,
	inputs::{CameraData, EnvironmentData, IndirectDraws, LightsData, MeshesData},
	light_shadows::LightShadowInfo,
	reflections::{ProbeUniform, mirrors},
	scene_color::{GlassDepth, SceneColorData},
	shadow::ShadowInfo,
	shadow_tiles::ShadowTile,
};
use crate::{
	assets::{AssetId, json::BlendMode},
	cache::{GpuMesh, GpuSubMesh, LayoutId, PipelineId, PipelineKey, SamplerKey, ShaderId},
	graph::{ExecContext, InitContext, PassAction, PrepareContext},
	prepare::{CameraUniform, Fade, GpuLight, InstanceData, LightsUniform},
	reflection::{MOST, ReflectionProbes},
	shaders,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The layout of group 0 of the passes that draw meshes.
///
/// `in_front`: that of what light goes through, which looks at the reflection
/// probes itself.
pub fn scene_layout_entries(in_front: bool) -> Vec<wgpu::BindGroupLayoutEntry> {
	let uniform = |binding, size: usize| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(size as u64),
		},
		count: None,
	};
	let color = |binding| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Texture {
			sample_type: wgpu::TextureSampleType::Float { filterable: true },
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: false,
		},
		count: None,
	};
	let storage = |binding, element: u64| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only: true },
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(element),
		},
		count: None,
	};
	let mut entries = vec![
		uniform(0, size_of::<CameraUniform>()),
		uniform(1, size_of::<LightsUniform>()),
		uniform(2, size_of::<SceneUniform>()),
		color(3),
		wgpu::BindGroupLayoutEntry {
			binding: 4,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 5,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Depth,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 6,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
			count: None,
		},
		storage(7, size_of::<GpuLight>() as u64),
		storage(8, 4),
		wgpu::BindGroupLayoutEntry {
			binding: 9,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Depth,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		},
		storage(10, size_of::<ShadowTile>() as u64),
		storage(11, HARMONICS_SIZE),
		color(12),
		color(13),
		// The picture behind a glass, or the decals: what is see-through has
		// none.
		wgpu::BindGroupLayoutEntry {
			binding: 14,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: true },
				view_dimension: wgpu::TextureViewDimension::D2Array,
				multisampled: false,
			},
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 15,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Uint,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		},
		// With the eight of a material these are the 16 textures every device
		// has.
		color(16),
		// The table of the area lights: a buffer, as there is no texture left.
		storage(17, shaders::AREA_LIGHT_TABLE.len() as u64),
	];
	if in_front {
		if let wgpu::BindingType::Texture { view_dimension, .. } = &mut entries[16].ty {
			*view_dimension = wgpu::TextureViewDimension::D2Array;
		}
		entries.push(uniform(18, PROBES_SIZE));
	}
	entries
}

/// The boxes of the reflection probes.
const PROBES_SIZE: usize = size_of::<[ProbeUniform; MOST]>();

/// Nine colors: the harmonics of [`EnvironmentLightData`].
const HARMONICS_SIZE: u64 = 9 * 16;

/// `Scene` of `standard.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct SceneUniform {
	/// The shadow of the sun; all zeros: there is none.
	pub sun: ShadowInfo,
	/// The strength of the reflections of the environment, 1 if there is a
	/// picture and 2 if there is one made ready ([`EnvironmentLightData`]), the
	/// strength of its light on matte surfaces, the last mip level of the
	/// picture.
	pub params: [f32; 4],
	/// The flat ambient light.
	pub ambient: [f32; 4],
	/// The near plane, the slices per unit of ln(distance), 1 if there is a
	/// grid of lights, 1 if there are reflections (for what light goes through:
	/// how many reflection probes there are).
	pub cluster: [f32; 4],
	/// The size of the texture drawn into, 1 if there are contact shadows, 1 if
	/// there is bounced light.
	pub render: [f32; 4],
	/// The shadows of the point and spot lights: how many lights the squares
	/// are for (0: none), the filter, the samples, the bias in texels.
	pub light_shadows: [f32; 4],
	/// The radius of the point and spot lights; the strength and the power of
	/// the ambient occlusion (a strength of 0: there is none); the levels of
	/// the picture seen through a glass (0: there is none, -1: there are decals
	/// in its place).
	pub lamps: [f32; 4],
}

/// The stand-ins for what a graph does not give.
struct Defaults {
	environment: wgpu::TextureView,
	/// The same as an array.
	no_layers: wgpu::TextureView,
	/// No bounced light.
	bounced: wgpu::TextureView,
	shadow: wgpu::TextureView,
	lights: wgpu::Buffer,
	/// A storage buffer with no light, and a grid with no list.
	no_point_lights: wgpu::Buffer,
	no_grid: wgpu::Buffer,
	no_tiles: wgpu::Buffer,
	no_harmonics: wgpu::Buffer,
	/// The table of the area lights: it is the same for all.
	lobes: wgpu::Buffer,
}

/// What a view keeps between frames: its own scene buffer, and that of the
/// reflection probes.
#[derive(Default)]
struct ViewScene {
	scene: Option<wgpu::Buffer>,
	probes: Option<wgpu::Buffer>,
}

/// Group 0, made again every frame for every view.
#[derive(Default)]
pub struct SceneBindings {
	/// See [`scene_layout_entries`].
	in_front: bool,
	layout: Option<LayoutId>,
	defaults: Option<Defaults>,
	pub group: Option<wgpu::BindGroup>,
}

const fn one_pixel(format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::TextureDescriptor<'static> {
	wgpu::TextureDescriptor {
		label: Some("Zenith Stand-in"),
		size: wgpu::Extent3d {
			width: 1,
			height: 1,
			depth_or_array_layers: 1,
		},
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format,
		usage,
		view_formats: &[],
	}
}

impl SceneBindings {
	pub const fn layout(&self) -> Option<LayoutId> {
		self.layout
	}

	pub fn init(&mut self, ctx: &mut InitContext<'_>) {
		self.layout = Some(ctx.cache.layout(&scene_layout_entries(self.in_front)));
		// A new texture reads as zeros: a black environment.
		let environment = ctx.device.create_texture(&one_pixel(
			wgpu::TextureFormat::Rgba16Float,
			wgpu::TextureUsages::TEXTURE_BINDING,
		));
		let bounced = ctx
			.device
			.create_texture(&one_pixel(BOUNCED_FORMAT, wgpu::TextureUsages::TEXTURE_BINDING));
		let shadow = ctx.device.create_texture(&one_pixel(
			DEPTH_FORMAT,
			wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
		));
		let shadow_view = shadow.create_view(&wgpu::TextureViewDescriptor::default());
		// A depth texture cannot be filled by a copy: a pass clears it.
		let mut encoder = ctx
			.device
			.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
		encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("Zenith No Shadow"),
			color_attachments: &[],
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
				view: &shadow_view,
				depth_ops: Some(wgpu::Operations {
					load: wgpu::LoadOp::Clear(crate::depth::CLEAR),
					store: wgpu::StoreOp::Store,
				}),
				stencil_ops: None,
			}),
			occlusion_query_set: None,
			timestamp_writes: None,
			multiview_mask: None,
		});
		ctx.queue.submit([encoder.finish()]);
		let lights = ctx.device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Zenith No Lights"),
			size: size_of::<LightsUniform>() as u64,
			usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
			mapped_at_creation: false,
		});
		ctx.queue
			.write_buffer(&lights, 0, bytemuck::bytes_of(&LightsUniform::default()));
		let storage = |label| {
			ctx.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size: HARMONICS_SIZE.max(size_of::<ShadowTile>() as u64),
				usage: wgpu::BufferUsages::STORAGE,
				mapped_at_creation: false,
			})
		};
		self.defaults = Some(Defaults {
			environment: environment.create_view(&wgpu::TextureViewDescriptor::default()),
			no_layers: environment.create_view(&wgpu::TextureViewDescriptor {
				dimension: Some(wgpu::TextureViewDimension::D2Array),
				..wgpu::TextureViewDescriptor::default()
			}),
			bounced: bounced.create_view(&wgpu::TextureViewDescriptor::default()),
			shadow: shadow_view,
			lights,
			no_point_lights: storage("Zenith No Point Lights"),
			no_grid: storage("Zenith No Light Grid"),
			no_tiles: storage("Zenith No Light Shadows"),
			no_harmonics: storage("Zenith No Sky Light"),
			lobes: ctx.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some("Zenith Area Lights"),
				contents: shaders::AREA_LIGHT_TABLE,
				usage: wgpu::BufferUsages::STORAGE,
			}),
		});
	}

	/// Puts group 0 together from the slots `camera`, `lights`,
	/// `environment` and `shadow_map`. `false`: there is no camera.
	#[allow(clippy::cast_precision_loss)] // mip levels and sizes are small
	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> bool {
		self.group = None;
		let (Some(layout_id), Some(defaults)) = (self.layout, &self.defaults) else {
			return false;
		};
		let Some(camera) = ctx.data::<CameraData>("camera").cloned() else {
			return false;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return false;
		};
		let lights_data = ctx.data::<LightsData>("lights").cloned();
		let lights = lights_data.as_ref().map(|lights| lights.buffer.clone());
		let point_lights = lights_data.as_ref().map(|lights| lights.lights.clone());
		let grid = ctx.buffer("light_grid").cloned();
		let render = ctx
			.texture_size("color")
			.or_else(|| ctx.texture_size("depth"))
			.unwrap_or((1, 1));
		let environment = ctx.data::<EnvironmentData>("environment").cloned();
		let shadow = ctx.texture("shadow_map").cloned();
		let shadow_info = ctx.note::<ShadowInfo>("shadow_map").copied();

		let sky_light = ctx.data::<EnvironmentLightData>("environment_light").cloned();
		let mut scene = SceneUniform {
			ambient: lights_data.as_ref().map_or([0.0; 4], |lights| lights.uniform.ambient),
			..SceneUniform::default()
		};
		let env_view = put_sky(&mut scene, sky_light.as_ref(), environment.as_ref());
		// A grid with no room for the lights of the view was not filled: every
		// light is looked at then.
		let count = lights_data.as_ref().map_or(0, |lights| lights.count);
		let grid = grid.filter(|grid| crate::prepare::cluster::grid_fits(grid.size(), count));
		if grid.is_some() && point_lights.is_some() {
			let camera = camera.uniform;
			let (near, far) = (camera.viewport[2], camera.viewport[3]);
			scene.cluster = [
				crate::prepare::cluster::depth_range(near, far).0,
				crate::prepare::cluster::slice_scale(near, far),
				1.0,
				0.0,
			];
		}
		let contact = ctx
			.note::<ContactShadowInfo>("contact_shadows")
			.and_then(|_| ctx.texture("contact_shadows"))
			.cloned();
		let has_contact = if contact.is_some() { 1.0 } else { 0.0 };
		let contact = contact.unwrap_or_else(|| defaults.environment.clone());
		let bounced = ctx.texture("bounced_light").cloned();
		let mut probes = [ProbeUniform::default(); MOST];
		let mirrored = if self.in_front {
			let found = ctx.world.get_resource::<ReflectionProbes>();
			let (pictures, boxes, count) =
				mirrors(found, ctx.device, camera.position).unwrap_or_else(|| (defaults.no_layers.clone(), probes, 0));
			probes = boxes;
			scene.cluster[3] = count as f32;
			pictures
		} else if let Some(mirrored) = ctx.texture("reflections") {
			scene.cluster[3] = 1.0;
			mirrored.clone()
		} else {
			defaults.environment.clone()
		};
		let has_bounced = if bounced.is_some() { 1.0 } else { 0.0 };
		let bounced = bounced.unwrap_or_else(|| defaults.bounced.clone());
		scene.render = [render.0 as f32, render.1 as f32, has_contact, has_bounced];
		let open = match (ctx.note::<AoInfo>("ao").copied(), ctx.texture("ao")) {
			(Some(info), Some(view)) => {
				scene.lamps = [0.0, info.intensity, info.power, 0.0];
				view.clone()
			}
			_ => defaults.environment.clone(),
		};
		let shadow_view = match (&shadow, shadow_info) {
			(Some(view), Some(info)) => {
				scene.sun = info;
				view.clone()
			}
			_ => defaults.shadow.clone(),
		};
		let (atlas_view, tiles) = match (
			ctx.texture("light_shadows").cloned(),
			ctx.note::<LightShadowInfo>("light_shadows").cloned(),
		) {
			(Some(view), Some(info)) => {
				scene.light_shadows = info.params;
				scene.lamps[0] = info.light_size;
				(view, info.tiles)
			}
			_ => (defaults.shadow.clone(), defaults.no_tiles.clone()),
		};
		let layers = if let Some(picture) = ctx.data::<SceneColorData>("scene_color") {
			scene.lamps[3] = picture.levels as f32;
			picture.texture.clone()
		} else if let Some(decals) = ctx.data::<DecalsData>("decals") {
			scene.lamps[3] = -1.0;
			decals.texture.clone()
		} else {
			defaults.no_layers.clone()
		};
		let device = ctx.device;
		let kept = ctx.view_state::<ViewScene>();
		let uniform = |label, size: usize| {
			device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size: size as u64,
				usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			})
		};
		let scene_buffer = kept
			.scene
			.get_or_insert_with(|| uniform("Zenith Scene", size_of::<SceneUniform>()))
			.clone();
		let probe_buffer = self.in_front.then(|| {
			kept.probes
				.get_or_insert_with(|| uniform("Zenith Mirrored Probes", PROBES_SIZE))
				.clone()
		});
		ctx.queue.write_buffer(&scene_buffer, 0, bytemuck::bytes_of(&scene));
		if let Some(buffer) = &probe_buffer {
			ctx.queue.write_buffer(buffer, 0, bytemuck::cast_slice(&probes));
		}

		let env_sampler = ctx.cache.sampler(&SamplerKey {
			address_mode: wgpu::AddressMode::Repeat,
			..SamplerKey::LINEAR_CLAMP
		});
		let shadow_sampler = ctx.cache.sampler(&SamplerKey {
			mipmap_filter: wgpu::MipmapFilterMode::Nearest,
			compare: Some(crate::depth::COMPARE),
			..SamplerKey::LINEAR_CLAMP
		});
		let lights = lights.as_ref().unwrap_or(&defaults.lights);
		let (point_lights, grid) = match (point_lights, grid) {
			(Some(point_lights), Some(grid)) => (point_lights, grid),
			(point_lights, _) => (
				point_lights.unwrap_or_else(|| defaults.no_point_lights.clone()),
				defaults.no_grid.clone(),
			),
		};
		let env_view = env_view.as_ref().unwrap_or(&defaults.environment);
		let mut entries = vec![
			entry(0, camera.buffer.as_entire_binding()),
			entry(1, lights.as_entire_binding()),
			entry(2, scene_buffer.as_entire_binding()),
			entry(3, wgpu::BindingResource::TextureView(env_view)),
			entry(4, wgpu::BindingResource::Sampler(&env_sampler)),
			entry(5, wgpu::BindingResource::TextureView(&shadow_view)),
			entry(6, wgpu::BindingResource::Sampler(&shadow_sampler)),
			entry(7, point_lights.as_entire_binding()),
			entry(8, grid.as_entire_binding()),
			entry(9, wgpu::BindingResource::TextureView(&atlas_view)),
			entry(10, tiles.as_entire_binding()),
			entry(
				11,
				sky_light
					.as_ref()
					.map_or(&defaults.no_harmonics, |light| &light.harmonics)
					.as_entire_binding(),
			),
			entry(12, wgpu::BindingResource::TextureView(&contact)),
			entry(13, wgpu::BindingResource::TextureView(&open)),
			entry(14, wgpu::BindingResource::TextureView(&layers)),
			entry(15, wgpu::BindingResource::TextureView(&bounced)),
			entry(16, wgpu::BindingResource::TextureView(&mirrored)),
			entry(17, defaults.lobes.as_entire_binding()),
		];
		if let Some(buffer) = &probe_buffer {
			entries.push(entry(18, buffer.as_entire_binding()));
		}
		self.group = Some(ctx.bind_group(&layout, &entries));
		true
	}
}

const fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
	wgpu::BindGroupEntry { binding, resource }
}

/// What `prepare` decided to draw, for `exec`.
struct DrawItem {
	pipeline: PipelineId,
	/// The place of the batch in the list.
	batch: usize,
	mesh: AssetId,
	/// The part of the mesh ([`GpuMesh::part`]).
	submeshes: Range<u32>,
	/// See [`MeshBatch::posed`](crate::prepare::MeshBatch).
	posed: Option<Entity>,
	material: AssetId,
	instances: Range<u32>,
}

/// The shader of a material: `standard` is `Zenith/standard`. One that the
/// engine does not have is drawn with the standard one.
fn shader_name(material: &str) -> String {
	if material.contains('/') {
		material.to_owned()
	} else {
		format!("Zenith/{material}")
	}
}

/// A pass that draws the batches of the `meshes` slot with the standard
/// lighting: `zenith.opaque` and `zenith.transparent`.
#[derive(Default)]
pub struct MeshDraw {
	scene: SceneBindings,
	/// Blend and do not write depth.
	blended: bool,
	/// The depth it is drawn with if there is glass.
	glass: GlassDepth,
	// The pass of one view is prepared and recorded before the next view's.
	items: Vec<DrawItem>,
}

impl MeshDraw {
	pub fn new(blended: bool) -> Self {
		Self {
			blended,
			scene: SceneBindings {
				in_front: blended,
				..SceneBindings::default()
			},
			..Self::default()
		}
	}

	/// # Errors
	/// There is no standard shader.
	pub fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		self.scene.init(ctx);
		self.glass.init(ctx);
		if ctx.cache.named_shader(shaders::STANDARD).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::STANDARD)));
		}
		Ok(())
	}

	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.items.clear();
		self.glass.clear();
		let (Some(meshes), Some(scene_layout)) = (ctx.data::<MeshesData>("meshes").cloned(), self.scene.layout())
		else {
			return PassAction::Skip;
		};
		if !self.scene.prepare(ctx) {
			return PassAction::Skip;
		}
		let Some(color_format) = ctx.texture_format("color") else {
			return PassAction::Skip;
		};
		let samples = ctx.texture_samples("color").unwrap_or(1);
		// The depth was drawn by the pre-pass: draw what is as near, and leave
		// it.
		let prepassed = !self.blended && ctx.is_loaded("depth");
		// The picture behind the glass is there only if there is glass in
		// sight.
		let with_glass = self.blended && ctx.data::<SceneColorData>("scene_color").is_some() && self.glass.prepare(ctx);
		let material_layout = ctx.cache.material_layout();
		// Equal materials are next to each other: the shader is looked for
		// once.
		let mut last: Option<(AssetId, bool, ShaderId)> = None;
		for (index, batch) in meshes.list.batches.iter().enumerate() {
			let Some(material) = ctx.cache.material(batch.material) else {
				continue;
			};
			if ctx.cache.mesh(batch.mesh).is_none() {
				continue;
			}
			let double_sided = material.double_sided;
			let writes_depth = if self.blended {
				with_glass && material.is_glass()
			} else {
				!prepassed
			};
			let blend = self.blended || material.blend == BlendMode::Blend;
			let fades = batch.fade != Fade::Whole;
			let shader = match last {
				Some((of, faded, shader)) if of == batch.material && faded == fades => shader,
				_ => {
					let (name, mut features) = (shader_name(&material.shader), material.features.clone());
					if fades {
						features.push(("fade", true));
					}
					if self.blended {
						features.push(("in_front", true));
					}
					let shader = ctx
						.cache
						.named_shader_with(&name, &features)
						.or_else(|| ctx.cache.named_shader_with(shaders::STANDARD, &features));
					let Some(shader) = shader else {
						continue;
					};
					last = Some((batch.material, fades, shader));
					shader
				}
			};
			let key = PipelineKey {
				layouts: vec![scene_layout, material_layout],
				vertex_buffers: vec![GpuMesh::LAYOUT, InstanceData::LAYOUT],
				targets: vec![Some(wgpu::ColorTargetState {
					format: color_format,
					blend: blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
					write_mask: wgpu::ColorWrites::ALL,
				})],
				depth_stencil: Some(wgpu::DepthStencilState {
					format: DEPTH_FORMAT,
					depth_write_enabled: Some(writes_depth),
					depth_compare: Some(if prepassed {
						crate::depth::COMPARE
					} else {
						crate::depth::COMPARE_STRICT
					}),
					stencil: wgpu::StencilState::default(),
					bias: wgpu::DepthBiasState::default(),
				}),
				primitive: wgpu::PrimitiveState {
					cull_mode: (!double_sided).then_some(wgpu::Face::Back),
					..wgpu::PrimitiveState::default()
				},
				multisample: wgpu::MultisampleState {
					count: samples,
					..wgpu::MultisampleState::default()
				},
				..PipelineKey::new(shader, color_format)
			};
			let pipeline = ctx.cache.pipeline(&key);
			self.items.push(DrawItem {
				pipeline,
				batch: index,
				mesh: batch.mesh,
				submeshes: batch.submeshes.clone(),
				posed: batch.posed,
				material: batch.material,
				instances: batch.instances.clone(),
			});
		}
		PassAction::Run
	}

	/// Draws into the slots `color` and `depth`.
	///
	/// # Errors
	/// A slot is not bound.
	pub fn exec(&self, ctx: &mut ExecContext<'_>, label: &str, clear: [f32; 4]) -> ZResult<()> {
		let cache = ctx.cache;
		let meshes = ctx.data::<MeshesData>("meshes");
		let instances = meshes.and_then(|meshes| meshes.instances.as_ref());
		let indirect = meshes.and_then(|meshes| meshes.indirect.as_ref());
		let [r, g, b, a] = clear.map(f64::from);
		self.glass.exec(ctx);
		let depth = self.glass.view().map_or_else(
			|| ctx.depth_attachment("depth"),
			|view| Some(GlassDepth::attachment(view, wgpu::LoadOp::Load)),
		);
		let mut pass = depth
			.and_then(|depth| ctx.begin_render_pass_with(label, &[("color", wgpu::Color { r, g, b, a })], Some(depth)))
			.ok_or_else(|| ZenithError::Other(format!("{label}: the color or the depth is not bound")))?;
		let (Some(group), Some(instances)) = (&self.scene.group, instances) else {
			return Ok(());
		};
		pass.set_bind_group(0, group, &[]);
		for item in &self.items {
			let (Some(pipeline), Some(mesh), Some(material)) = (
				cache.get_pipeline(item.pipeline),
				cache.mesh(item.mesh),
				cache.material(item.material),
			) else {
				continue;
			};
			pass.set_pipeline(pipeline);
			pass.set_bind_group(1, &material.bind_group, &[]);
			cache.bind_mesh(&mut pass, mesh, item.posed);
			draw_batch(
				&mut pass,
				mesh.drawn(&item.submeshes),
				instances,
				item.batch,
				&item.instances,
				indirect,
			);
		}
		Ok(())
	}
}

/// Draws `submeshes`, those of one batch: with the commands the occlusion pass
/// filled in if there are, with the plain list if not.
///
/// `instances` is the buffer of the plain list, and `range` the place of the
/// batch in it; the packed buffer of the occlusion pass has the batch at the
/// same place.
pub fn draw_batch(
	pass: &mut wgpu::RenderPass<'_>,
	submeshes: &[GpuSubMesh],
	instances: &wgpu::Buffer,
	batch: usize,
	range: &Range<u32>,
	indirect: Option<&IndirectDraws>,
) {
	let first = indirect
		.and_then(|indirect| indirect.first_command.get(batch).map(|first| (indirect, *first)))
		.filter(|(_, first)| *first != u32::MAX);
	if let Some((indirect, first)) = first {
		let from = u64::from(range.start) * size_of::<InstanceData>() as u64;
		pass.set_vertex_buffer(1, indirect.instances.slice(from..));
		for index in 0..submeshes.len() {
			let at = (u64::from(first) + index as u64) * super::occlusion::COMMAND_SIZE;
			pass.draw_indexed_indirect(&indirect.commands, at);
		}
	} else {
		pass.set_vertex_buffer(1, instances.slice(..));
		for submesh in submeshes {
			pass.draw_indexed(submesh.indices.clone(), submesh.base_vertex, range.clone());
		}
	}
}

/// Writes the light of the sky into `scene`: the blurred one of
/// `zenith.environment_light`, or the picture of the sky as it is. Returns the
/// picture, if there is one.
#[allow(clippy::cast_precision_loss)] // a few mip levels
fn put_sky(
	scene: &mut SceneUniform,
	light: Option<&EnvironmentLightData>,
	environment: Option<&EnvironmentData>,
) -> Option<wgpu::TextureView> {
	if let Some(light) = light {
		scene.params = [light.glossy, 2.0, light.diffuse, light.levels.saturating_sub(1) as f32];
		if !light.flat_ambient {
			scene.ambient = [0.0; 4];
		}
		return Some(light.specular.clone());
	}
	let environment = environment?;
	let view = environment.texture.clone()?;
	scene.params = [
		environment.intensity,
		1.0,
		environment.intensity,
		environment.mip_levels.saturating_sub(1) as f32,
	];
	Some(view)
}
