//! `zenith.reflections`: what glossy surfaces mirror, for the pass that shades.
//!
//! Rays go through the depth of the picture and take the color of the last
//! frame where they hit (screen-space reflections); what the screen does not
//! have comes from the pictures of the [reflection
//! probes](crate::components::ReflectionProbe), and what they do not cover
//! stays the sky. All of it is one texture for `zenith.opaque`, so the
//! materials keep to the 16 textures every device has.
//!
//! Link the depth, the gloss and the velocity of the pre-pass and
//! `zenith.last_frame`; without the last two there are only the probes. The
//! node also puts the pictures of the probes together when their views were
//! drawn.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Vec3};
use zenith_error::{ZResult, ZenithError};

use super::{
	ao::one_sample,
	decals::DecalsData,
	depth_prepass::{NORMAL_FORMAT, VELOCITY_FORMAT},
	environment_light::{
		Bench, COPY_LEVELS, ROUGH_LEVELS, SIZE, Step, layout_entries, level_view, run_steps, sky_texture,
	},
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	inputs::CameraData,
	last_frame::LastFrameData,
};
use crate::{
	cache::{ComputeKey, LayoutId, SamplerKey},
	extract::ViewSource,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	reflection::{FACES, FoundProbe, MOST, ReflectionProbes, axes, face_turn},
	shaders,
	targets::RenderTargets,
};

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How often the rays are blurred, each time twice as wide.
const BLURS: usize = 3;

/// `Probe` of `mirror_probes.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(super) struct ProbeUniform {
	place: [f32; 4],
	axes: [[f32; 4]; 3],
	middle: [f32; 4],
	half_size: [f32; 4],
}

impl ProbeUniform {
	#[allow(clippy::cast_precision_loss)] // sixteen layers
	fn new(layer: usize, found: &FoundProbe, camera: DVec3) -> Self {
		let probe = &found.probe;
		Self {
			place: (found.position - camera)
				.as_vec3()
				.extend(probe.intensity.max(0.0))
				.to_array(),
			axes: axes(found).map(|axis| axis.extend(0.0).to_array()),
			middle: Vec3::from(probe.offset).extend(probe.blend.max(0.0)).to_array(),
			half_size: (Vec3::from(probe.size).max(Vec3::ZERO) * 0.5)
				.extend(layer as f32)
				.to_array(),
		}
	}
}

/// `Params` of `probe_picture.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PictureUniform {
	size: [f32; 4],
	views: [[[f32; 4]; 3]; 6],
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewReflections {
	/// The mean of the rays: that of the last frame, and that of this one.
	kept: [Scratch; 2],
	traced: Scratch,
	blurred: [Scratch; 2],
	/// One sample a pixel of a multisampled G-buffer.
	depth: Scratch,
	gloss: Scratch,
	/// The same with the decals.
	covered: Scratch,
	velocity: Scratch,
	probes: Option<wgpu::Buffer>,
	frame: u32,
	/// `kept` was written the frame before.
	has_history: bool,
}

/// The stand-ins for what is not there.
struct Defaults {
	picture: wgpu::TextureView,
	pictures: wgpu::TextureView,
}

pub struct Reflections {
	intensity: f32,
	distance: f32,
	steps_a_ray: i64,
	thickness: f32,
	max_roughness: f32,
	max_brightness: f32,
	half_size: bool,
	probes: bool,
	picture_layout: Option<LayoutId>,
	blur_layout: Option<LayoutId>,
	defaults: Option<Defaults>,
	// The pass of one view is prepared and recorded before the next view's.
	steps: Steps,
	/// The work for the picture of a probe, if one was drawn.
	picture: Vec<Step>,
}

impl Default for Reflections {
	fn default() -> Self {
		Self {
			intensity: 1.0,
			distance: 30.0,
			steps_a_ray: 48,
			thickness: 0.25,
			max_roughness: 0.6,
			max_brightness: 16.0,
			half_size: true,
			probes: true,
			picture_layout: None,
			blur_layout: None,
			defaults: None,
			steps: Steps::default(),
			picture: Vec::new(),
		}
	}
}

fn picture_layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
	let texture = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Float { filterable: true },
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	};
	let mut types = vec![
		wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
	];
	types.extend([texture; 6]);
	types.push(wgpu::BindingType::StorageTexture {
		access: wgpu::StorageTextureAccess::WriteOnly,
		format: HDR,
		view_dimension: wgpu::TextureViewDimension::D2,
	});
	(0..)
		.zip(types)
		.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		})
		.collect()
}

/// The pictures of the probes: a layer each, a level for each roughness.
fn pictures(device: &wgpu::Device, (width, height): (u32, u32), layers: u32, levels: u32) -> wgpu::Texture {
	device.create_texture(&wgpu::TextureDescriptor {
		label: Some("Zenith Reflection Probes"),
		size: wgpu::Extent3d {
			width,
			height,
			depth_or_array_layers: layers,
		},
		mip_level_count: levels,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: HDR,
		usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
		view_formats: &[],
	})
}

/// What a shader needs to look at the probes that have a picture, from
/// `camera`: the pictures, the boxes and how many there are. `None`: there is
/// no probe.
pub(super) fn mirrors(
	probes: Option<&ReflectionProbes>,
	device: &wgpu::Device,
	camera: DVec3,
) -> Option<(wgpu::TextureView, [ProbeUniform; MOST], usize)> {
	let probes = probes?;
	let known = probes.ready();
	if known.is_empty() {
		return None;
	}
	let mut uniform = [ProbeUniform::default(); MOST];
	for (to, (layer, found)) in uniform.iter_mut().zip(&known) {
		*to = ProbeUniform::new(*layer, found, camera);
	}
	Some((all_layers(&pictures_of(probes, device)), uniform, known.len()))
}

fn all_layers(texture: &wgpu::Texture) -> wgpu::TextureView {
	texture.create_view(&wgpu::TextureViewDescriptor {
		dimension: Some(wgpu::TextureViewDimension::D2Array),
		..wgpu::TextureViewDescriptor::default()
	})
}

/// The texture of the pictures, made the first time a probe has one.
fn pictures_of(probes: &ReflectionProbes, device: &wgpu::Device) -> wgpu::Texture {
	#[allow(clippy::cast_possible_truncation)] // sixteen
	probes.pictures(|| pictures(device, SIZE, MOST as u32, ROUGH_LEVELS))
}

impl RenderPass for Reflections {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.reflections", "Reflections", PassCategory::Lighting)
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("gloss", SlotKind::Color))
			// What lies on the surfaces makes them rougher or smoother.
			.input(InputDesc::read("decals", SlotKind::data(data::DECALS)).optional())
			.input(InputDesc::read("velocity", SlotKind::Color).optional())
			.input(InputDesc::read("last_frame", SlotKind::data(data::LAST_FRAME)).optional())
			.output(OutputDesc::create(
				"reflections",
				SlotKind::Color,
				TextureDesc::view(HDR),
			))
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 1.0)
					.tooltip("How much the reflections of the screen count against the probes; 0 sends no rays"),
			)
			.param(
				ParamDesc::float("distance", 30.0)
					.range(0.1, 1000.0)
					.tooltip("How far a ray goes, in meters"),
			)
			.param(
				ParamDesc::int("steps", 48)
					.range(8.0, 256.0)
					.tooltip("The most looks at the depth along a ray: more find thinner things"),
			)
			.param(
				ParamDesc::float("thickness", 0.25)
					.range(0.01, 10.0)
					.tooltip("How thick a thing is taken to be, in meters: the screen has only its front"),
			)
			.param(
				ParamDesc::float("max_roughness", 0.6)
					.range(0.0, 1.0)
					.tooltip("Rougher surfaces mirror only the probes"),
			)
			.param(
				ParamDesc::float("max_brightness", 16.0)
					.range(0.5, 1000.0)
					.tooltip("The brightest light a ray brings back: a small bright thing would leave spots"),
			)
			.param(ParamDesc::bool("half_size", true).tooltip("A ray for every fourth pixel only"))
			.param(ParamDesc::bool("probes", true).tooltip("Use the reflection probes of the world"))
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, default: f32, low, high| params.float(name).unwrap_or(default).clamp(low, high);
		self.intensity = float("intensity", 1.0, 0.0, 1.0);
		self.distance = float("distance", 30.0, 0.1, 1000.0);
		self.thickness = float("thickness", 0.25, 0.01, 10.0);
		self.max_roughness = float("max_roughness", 0.6, 0.0, 1.0);
		self.max_brightness = float("max_brightness", 16.0, 0.5, 1000.0);
		self.steps_a_ray = params.int("steps").unwrap_or(48).clamp(8, 256);
		self.half_size = params.bool("half_size").unwrap_or(true);
		self.probes = params.bool("probes").unwrap_or(true);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		for name in [shaders::REFLECTIONS, shaders::PROBE_PICTURE, shaders::ENVIRONMENT] {
			if ctx.cache.named_shader(name).is_none() {
				return Err(ZenithError::Other(format!("no shader {name}")));
			}
		}
		self.picture_layout = Some(ctx.cache.layout(&picture_layout_entries()));
		self.blur_layout = Some(ctx.cache.layout(&layout_entries()));
		let stand_in = pictures(ctx.device, (1, 1), 1, 1);
		self.defaults = Some(Defaults {
			picture: stand_in.create_view(&wgpu::TextureViewDescriptor::default()),
			pictures: all_layers(&stand_in),
		});
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let world = ctx.world;
		let probes = world.get_resource::<ReflectionProbes>().filter(|_| self.probes);
		self.picture.clear();
		// The views of a probe mirror the pictures that are there already, so
		// what shines in the second picture has the room in it, too.
		if let Some(probes) = probes
			&& ctx.view.key != ViewSource::Probe.key()
		{
			probes.ask();
			if let Some(at) = probes.take_finished()
				&& let Some(steps) = self.plan_picture(ctx, probes, at)
			{
				self.picture = steps;
				probes.set_ready(at);
			}
		}
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		let ok = self.plan(ctx, &mut steps, probes);
		self.steps = steps;
		if ok.is_some() {
			PassAction::Run
		} else {
			self.steps.clear();
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		run_steps(ctx, "reflection probe", &self.picture);
		self.steps.run(ctx, "reflections")
	}
}

impl Reflections {
	/// The dispatches that make the picture of the probe in the slot `at` from
	/// its six views. `None`: they are not there.
	#[allow(clippy::cast_precision_loss)] // sizes of pictures
	fn plan_picture(&self, ctx: &mut PrepareContext<'_>, probes: &ReflectionProbes, at: usize) -> Option<Vec<Step>> {
		use wgpu::util::DeviceExt;

		let targets = ctx.world.get_resource::<RenderTargets>()?;
		let faces = FACES.map(|id| targets.texture_target(id).and_then(|id| targets.get(id)));
		let device = ctx.device;
		let layouts = [self.picture_layout?, self.blur_layout?];
		let [picture_layout, blur_layout] = layouts.map(|id| ctx.cache.get_layout(id).cloned());
		let (picture_layout, blur_layout) = (picture_layout?, blur_layout?);
		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let around = ctx.cache.sampler(&SamplerKey {
			address_mode: wgpu::AddressMode::Repeat,
			..SamplerKey::LINEAR_CLAMP
		});
		let mut pipeline = |name, entry, layout| {
			let shader = ctx.cache.named_shader(name)?;
			let id = ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout],
			});
			ctx.cache.get_compute_pipeline(id).map(|_| id)
		};
		let join = pipeline(shaders::PROBE_PICTURE, "join_views", layouts[0])?;
		let halve = pipeline(shaders::ENVIRONMENT, "halve", layouts[1])?;
		let prefilter = pipeline(shaders::ENVIRONMENT, "prefilter", layouts[1])?;

		let copy = sky_texture(device, "Zenith Probe Copy", COPY_LEVELS);
		let numbers = PictureUniform {
			size: [SIZE.0 as f32, SIZE.1 as f32, 64.0, 0.0],
			views: std::array::from_fn(|face| {
				let turn = face_turn(face);
				[Vec3::X, Vec3::Y, Vec3::NEG_Z].map(|axis| (turn * axis).extend(0.0).to_array())
			}),
		};
		let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Probe Views"),
			contents: bytemuck::bytes_of(&numbers),
			usage: wgpu::BufferUsages::UNIFORM,
		});
		let level = level_view(&copy, 0);
		let mut resources = vec![params.as_entire_binding(), wgpu::BindingResource::Sampler(&sampler)];
		for face in &faces {
			resources.push(wgpu::BindingResource::TextureView(&(*face)?.view));
		}
		resources.push(wgpu::BindingResource::TextureView(&level));
		let entries: Vec<_> = (0..)
			.zip(resources)
			.map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
			.collect();
		let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("Zenith Probe Views"),
			layout: &picture_layout,
			entries: &entries,
		});
		let mut steps = vec![Step {
			pipeline: join,
			group,
			size: SIZE,
		}];
		// The blur has a buffer for the harmonics of the sky, which it does not
		// touch.
		let unused = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Zenith Probe Unused"),
			size: 9 * 16,
			usage: wgpu::BufferUsages::STORAGE,
			mapped_at_creation: false,
		});
		let whole = pictures_of(probes, device);
		let levels: Vec<_> = (0..ROUGH_LEVELS)
			.map(|level| {
				whole.create_view(&wgpu::TextureViewDescriptor {
					dimension: Some(wgpu::TextureViewDimension::D2),
					base_mip_level: level,
					mip_level_count: Some(1),
					base_array_layer: u32::try_from(at).unwrap_or(0),
					array_layer_count: Some(1),
					..wgpu::TextureViewDescriptor::default()
				})
			})
			.collect();
		let bench = Bench {
			layout: &blur_layout,
			sampler: &around,
			harmonics: &unused,
		};
		steps.extend(bench.blur(device, [halve, prefilter], &copy, &levels));
		Some(steps)
	}

	#[allow(clippy::cast_precision_loss)] // small numbers
	fn plan(&self, ctx: &mut PrepareContext<'_>, steps: &mut Steps, probes: Option<&ReflectionProbes>) -> Option<()> {
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let (width, height) = ctx.texture_size("depth")?;
		let defaults = self.defaults.as_ref()?;
		let device = ctx.device;
		let mut kept = std::mem::take(ctx.view_state::<ViewReflections>());

		let mirrors = mirrors(probes, device, camera.position);
		let known = mirrors.as_ref().map_or(0, |(_, _, known)| *known);
		let (probe_pictures, uniform, _) =
			mirrors.unwrap_or_else(|| (defaults.pictures.clone(), [ProbeUniform::default(); MOST], 0));
		let probe_buffer = kept
			.probes
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Reflection Probes"),
					size: size_of_val(&uniform) as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&probe_buffer, 0, bytemuck::cast_slice(&uniform));

		let depth = one_sample(ctx, steps, "depth", wgpu::TextureFormat::R32Float, &mut kept.depth);
		let gloss = one_sample(ctx, steps, "gloss", NORMAL_FORMAT, &mut kept.gloss);
		let decals = ctx.data::<DecalsData>("decals").cloned();
		let gloss = match (gloss, decals) {
			(Some(gloss), Some(decals)) => {
				let covered = kept.covered.view(device, NORMAL_FORMAT, (width, height));
				let step = StepDesc {
					shader: shaders::REFLECTIONS,
					entry: "cover",
					format: NORMAL_FORMAT,
					inputs: &[
						In::Color(&gloss),
						In::ColorArray(&decals.texture),
						In::Uniform(&camera.buffer),
					],
					params: &[],
					additive: false,
				};
				if steps.add(ctx, &step, Target::View(covered.clone(), false)) {
					Some(covered)
				} else {
					Some(gloss)
				}
			}
			(gloss, _) => gloss,
		};
		let last = ctx
			.data::<LastFrameData>("last_frame")
			.filter(|last| last.is_kept() && self.intensity > 0.0)
			.map(|last| last.color.clone())
			.filter(|last| last.texture().size().width == width && last.texture().size().height == height);
		let velocity = if last.is_some() {
			one_sample(ctx, steps, "velocity", VELOCITY_FORMAT, &mut kept.velocity)
		} else {
			None
		};
		let scale = if self.half_size { 2 } else { 1 };
		let size = (width.div_ceil(scale), height.div_ceil(scale));
		let has_history = kept.has_history && kept.kept.iter().all(|kept| kept.is_kept(size));
		kept.has_history = false;
		kept.frame = kept.frame.wrapping_add(1);
		let intensity = if velocity.is_some() { self.intensity } else { 0.0 };
		let numbers = |blur: usize| {
			[
				[
					self.distance,
					self.steps_a_ray as f32,
					self.thickness,
					self.max_roughness,
				],
				[
					(kept.frame % 4096) as f32,
					(1_u32 << blur) as f32,
					f32::from(u8::from(has_history)),
					scale as f32,
				],
				[intensity, self.max_brightness, known as f32, (ROUGH_LEVELS - 1) as f32],
			]
		};
		let made = (|| {
			let (depth, gloss) = (depth?, gloss?);
			let nothing = &defaults.picture;
			let velocity = velocity.as_ref();
			let mut add = |entry, picture: &wgpu::TextureView, more: &[In<'_>], blur, target| {
				let mut inputs = vec![
					In::Unfiltered(&depth),
					In::Color(&gloss),
					In::Color(velocity.unwrap_or(nothing)),
					In::Color(picture),
					In::Uniform(&camera.buffer),
				];
				inputs.extend_from_slice(more);
				let step = StepDesc {
					shader: shaders::REFLECTIONS,
					entry,
					format: HDR,
					inputs: &inputs,
					params: &numbers(blur),
					additive: false,
				};
				steps.add(ctx, &step, target).then_some(())
			};
			let mut picture = nothing.clone();
			if let (Some(last), true) = (&last, intensity > 0.0) {
				let traced = kept.traced.view(device, HDR, size);
				add("trace", last, &[], 0, Target::View(traced.clone(), false))?;
				let flip = kept.frame as usize % 2;
				let now = kept.kept[flip].view(device, HDR, size);
				let before = kept.kept[1 - flip].view(device, HDR, size);
				add(
					"keep",
					&traced,
					&[In::Color(&before)],
					0,
					Target::View(now.clone(), false),
				)?;
				picture = now;
				for blur in 0..BLURS {
					let to = kept.blurred[blur % 2].view(device, HDR, size);
					add("blur", &picture, &[], blur, Target::View(to.clone(), false))?;
					picture = to;
				}
			}
			add(
				"join",
				&picture,
				&[In::ColorArray(&probe_pictures), In::Uniform(&probe_buffer)],
				0,
				Target::Slot("reflections"),
			)
		})();
		kept.has_history = made.is_some() && intensity > 0.0;
		*ctx.view_state::<ViewReflections>() = kept;
		made
	}
}

#[cfg(test)]
mod tests {
	use bevy_ecs::entity::Entity;
	use glam::Quat;

	use super::*;
	use crate::components::ReflectionProbe;

	#[test]
	fn a_probe_far_from_the_origin_keeps_its_place() {
		let camera = DVec3::new(1.0e7, 0.0, 0.0);
		let found = FoundProbe {
			entity: Entity::PLACEHOLDER,
			position: camera + DVec3::new(0.25, 1.0, 0.0),
			turn: Quat::IDENTITY,
			probe: ReflectionProbe {
				size: [4.0, 2.0, 6.0],
				offset: [0.0, 0.5, 0.0],
				..ReflectionProbe::default()
			},
		};
		let uniform = ProbeUniform::new(3, &found, camera);
		assert_eq!(uniform.place, [0.25, 1.0, 0.0, 1.0]);
		assert_eq!(uniform.half_size, [2.0, 1.0, 3.0, 3.0]);
		assert_eq!(uniform.middle, [0.0, 0.5, 0.0, 0.3]);
	}
}
