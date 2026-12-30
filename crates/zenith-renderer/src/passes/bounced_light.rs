//! `zenith.bounced_light`: the light from all sides on each pixel, for the pass
//! that shades.
//!
//! It reads the probes of `zenith.light_probes`, and sends a few short rays
//! through the depth for what is finer than they are: the light that near
//! things on the screen give each other. Link the depth and the normal of the
//! pre-pass; for the rays also the velocity and `zenith.last_frame`; and the
//! output of `zenith.ao`, if there is one, so that a corner is not darkened
//! twice. The output goes to `zenith.opaque` and `zenith.transparent`, where it
//! takes the place of the light of the sky.

use zenith_error::{ZResult, ZenithError};

use super::{
	ao::{AoInfo, one_sample},
	depth_prepass::{NORMAL_FORMAT, VELOCITY_FORMAT},
	fullscreen::{In, PARAMS, Scratch, StepDesc, Steps, Target},
	inputs::CameraData,
	last_frame::LastFrameData,
	light_probes::{LightFieldData, WRITTEN, entries},
};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, pass::data,
	},
	shaders,
};

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The output: `BouncedLight` of `common.wesl`, packed.
pub const BOUNCED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Uint;
/// How often the light of the near things is blurred, each time twice as wide.
const BLURS: usize = 3;

/// The three textures of half the size the compute step writes.
struct Halves {
	size: (u32, u32),
	light: wgpu::TextureView,
	sides: wgpu::TextureView,
	near: wgpu::TextureView,
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewLight {
	halves: Option<Halves>,
	/// The mean of the rays: that of the last frame, and that of this one.
	kept: [Scratch; 2],
	blurred: [Scratch; 2],
	numbers: Option<wgpu::Buffer>,
	/// One sample a pixel of a multisampled G-buffer.
	depth: Scratch,
	normal: Scratch,
	velocity: Scratch,
	frame: u32,
	/// `kept` was written the frame before.
	has_history: bool,
}

/// The step that is not drawn.
struct Gather {
	pipeline: ComputePipelineId,
	field: wgpu::BindGroup,
	group: wgpu::BindGroup,
	size: (u32, u32),
}

pub struct BouncedLight {
	intensity: f32,
	near_intensity: f32,
	near_radius: f32,
	near_rays: i64,
	near_steps: i64,
	max_brightness: f32,
	layout: Option<LayoutId>,
	black: Option<wgpu::TextureView>,
	// The pass of one view is prepared and recorded before the next view's.
	gather: Option<Gather>,
	steps: Steps,
	/// The steps that come before the compute step.
	before: usize,
}

impl Default for BouncedLight {
	fn default() -> Self {
		Self {
			intensity: 1.0,
			near_intensity: 1.0,
			near_radius: 0.9,
			near_rays: 2,
			near_steps: 10,
			max_brightness: 8.0,
			layout: None,
			black: None,
			gather: None,
			steps: Steps::default(),
			before: 0,
		}
	}
}

fn layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
	let uniform = wgpu::BindingType::Buffer {
		ty: wgpu::BufferBindingType::Uniform,
		has_dynamic_offset: false,
		min_binding_size: None,
	};
	let read = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Float { filterable: false },
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	};
	(0..)
		.zip([uniform, uniform, read, read, read, read, WRITTEN, WRITTEN, WRITTEN])
		.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		})
		.collect()
}

fn texture(
	device: &wgpu::Device,
	label: &str,
	(width, height): (u32, u32),
	usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
	device
		.create_texture(&wgpu::TextureDescriptor {
			label: Some(label),
			size: wgpu::Extent3d {
				width,
				height,
				depth_or_array_layers: 1,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: HDR,
			usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
			view_formats: &[],
		})
		.create_view(&wgpu::TextureViewDescriptor::default())
}

/// A step that draws a picture of half the size.
const fn half_step<'a>(entry: &'static str, inputs: &'a [In<'a>], params: &'a [[f32; 4]]) -> StepDesc<'a> {
	StepDesc {
		shader: shaders::BOUNCED_LIGHT,
		entry,
		format: HDR,
		inputs,
		params,
		additive: false,
	}
}

impl RenderPass for BouncedLight {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.bounced_light", "Bounced Light", PassCategory::Lighting)
			.input(InputDesc::read("light_field", SlotKind::data(data::LIGHT_FIELD)))
			.input(InputDesc::read("depth", SlotKind::Depth))
			.input(InputDesc::read("normal", SlotKind::Color))
			.input(InputDesc::read("velocity", SlotKind::Color).optional())
			.input(InputDesc::read("last_frame", SlotKind::data(data::LAST_FRAME)).optional())
			.input(InputDesc::read("ao", SlotKind::Color).optional())
			.output(OutputDesc::create(
				"bounced_light",
				SlotKind::Color,
				TextureDesc::view(BOUNCED_FORMAT),
			))
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 8.0)
					.tooltip("How strong the light from all sides is; 1 is what comes out of the lights"),
			)
			.param(ParamDesc::float("near_intensity", 1.0).range(0.0, 8.0).tooltip(
				"How strong the light is that near things on the screen give each other; 0 turns the rays off",
			))
			.param(
				ParamDesc::float("near_radius", 0.9)
					.range(0.05, 8.0)
					.tooltip("How far those rays go in meters: as far as the ambient occlusion"),
			)
			.param(
				ParamDesc::int("near_rays", 2)
					.range(1.0, 16.0)
					.tooltip("The rays for each pixel of the picture of half the size"),
			)
			.param(
				ParamDesc::int("near_steps", 10)
					.range(4.0, 32.0)
					.tooltip("The looks at the depth along a ray"),
			)
			.param(
				ParamDesc::float("max_brightness", 8.0)
					.range(0.5, 1000.0)
					.tooltip("The brightest light a ray brings back: a small bright thing would leave spots"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, default: f32, low, high| params.float(name).unwrap_or(default).clamp(low, high);
		self.intensity = float("intensity", 1.0, 0.0, 8.0);
		self.near_intensity = float("near_intensity", 1.0, 0.0, 8.0);
		self.near_radius = float("near_radius", 0.9, 0.05, 8.0);
		self.max_brightness = float("max_brightness", 8.0, 0.5, 1000.0);
		self.near_rays = params.int("near_rays").unwrap_or(2).clamp(1, 16);
		self.near_steps = params.int("near_steps").unwrap_or(10).clamp(4, 32);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::BOUNCED_LIGHT).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::BOUNCED_LIGHT)));
		}
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.black = Some(texture(
			ctx.device,
			"Zenith Black",
			(1, 1),
			wgpu::TextureUsages::empty(),
		));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		self.gather = self.prepare_steps(ctx, &mut steps);
		self.steps = steps;
		if self.gather.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let Some(gather) = &self.gather else {
			return Ok(());
		};
		self.steps.run_range(ctx, "bounced light one sample", 0..self.before)?;
		if let Some(pipeline) = ctx.cache.get_compute_pipeline(gather.pipeline) {
			let mut pass = ctx.begin_compute_pass("bounced light gather");
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &gather.field, &[]);
			pass.set_bind_group(1, &gather.group, &[]);
			pass.dispatch_workgroups(gather.size.0.div_ceil(8), gather.size.1.div_ceil(8), 1);
		}
		self.steps
			.run_range(ctx, "bounced light", self.before..self.steps.len())
	}
}

impl BouncedLight {
	#[allow(clippy::cast_precision_loss)] // small numbers
	fn prepare_steps(&mut self, ctx: &mut PrepareContext<'_>, steps: &mut Steps) -> Option<Gather> {
		let field = ctx.data::<LightFieldData>("light_field").cloned()?;
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let (width, height) = ctx.texture_size("depth")?;
		let device = ctx.device;
		let mut kept = std::mem::take(ctx.view_state::<ViewLight>());

		let depth = one_sample(ctx, steps, "depth", wgpu::TextureFormat::R32Float, &mut kept.depth);
		let normal = one_sample(ctx, steps, "normal", NORMAL_FORMAT, &mut kept.normal);
		let last = ctx
			.data::<LastFrameData>("last_frame")
			.filter(|last| last.is_kept() && self.near_intensity > 0.0)
			.map(|last| last.color.clone())
			.filter(|last| last.texture().size().width == width && last.texture().size().height == height);
		let velocity = if last.is_some() {
			one_sample(ctx, steps, "velocity", VELOCITY_FORMAT, &mut kept.velocity)
		} else {
			None
		};
		self.before = steps.len();

		let size = (width.div_ceil(2), height.div_ceil(2));
		if kept.halves.as_ref().is_none_or(|halves| halves.size != size) {
			let usage = wgpu::TextureUsages::STORAGE_BINDING;
			kept.halves = Some(Halves {
				size,
				light: texture(device, "Zenith Bounced Light", size, usage),
				sides: texture(device, "Zenith Bounced Light Sides", size, usage),
				near: texture(device, "Zenith Near Light", size, usage),
			});
			kept.has_history = false;
		}
		let near_rays = match (&last, &velocity) {
			(Some(_), Some(_)) if !field.relit => self.near_intensity,
			_ => 0.0,
		};
		let ao = match (ctx.note::<AoInfo>("ao").copied(), ctx.texture("ao").cloned()) {
			(Some(info), Some(view)) => Some((info, view)),
			_ => None,
		};
		kept.frame = kept.frame.wrapping_add(1);
		let numbers = |blur: usize| {
			[
				[
					self.near_radius,
					self.near_rays as f32,
					self.near_steps as f32,
					near_rays,
				],
				[
					(kept.frame % 4096) as f32,
					self.intensity,
					(1_u32 << blur) as f32,
					f32::from(u8::from(kept.has_history)),
				],
				[
					f32::from(u8::from(ao.is_some())),
					ao.as_ref().map_or(0.0, |(info, _)| info.intensity),
					ao.as_ref().map_or(1.0, |(info, _)| info.power),
					self.max_brightness,
				],
				// Right after a change of the light what is remembered is
				// wrong.
				[
					match (field.relit, field.changed) {
						(true, _) => 1.0,
						(false, true) => 0.4,
						(false, false) => 0.06,
					},
					0.0,
					0.0,
					0.0,
				],
			]
		};
		let black = self.black.clone()?;
		let made = (|| {
			let (depth, normal) = (depth?, normal?);
			let halves = kept.halves.as_ref()?;
			let buffer = kept
				.numbers
				.get_or_insert_with(|| {
					device.create_buffer(&wgpu::BufferDescriptor {
						label: Some("Zenith Bounced Light Parameters"),
						size: (PARAMS * 16) as u64,
						usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
						mapped_at_creation: false,
					})
				})
				.clone();
			ctx.queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&numbers(0)));
			let layout_id = self.layout?;
			let layout = ctx.cache.get_layout(layout_id).cloned()?;
			let shader = ctx.cache.named_shader(shaders::BOUNCED_LIGHT)?;
			let pipeline = ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry: "gather",
				layouts: vec![field.layout, layout_id],
			});
			let view = wgpu::BindingResource::TextureView;
			let group = ctx.bind_group(
				&layout,
				&entries([
					buffer.as_entire_binding(),
					camera.buffer.as_entire_binding(),
					view(&depth),
					view(&normal),
					view(velocity.as_ref().unwrap_or(&black)),
					view(last.as_ref().unwrap_or(&black)),
					view(&halves.light),
					view(&halves.sides),
					view(&halves.near),
				]),
			);

			let mut near = halves.near.clone();
			if let (true, Some(velocity)) = (near_rays > 0.0, &velocity) {
				let flip = kept.frame as usize % 2;
				let now = kept.kept[flip].view(device, HDR, size);
				let before = kept.kept[1 - flip].view(device, HDR, size);
				let ok = steps.add(
					ctx,
					&half_step(
						"near_keep",
						&[
							In::Color(&near),
							In::Color(&halves.sides),
							In::Color(&normal),
							In::Color(velocity),
							In::Color(&before),
						],
						&numbers(0),
					),
					Target::View(now.clone(), false),
				);
				near = now;
				for blur in 0..BLURS {
					let to = kept.blurred[blur % 2].view(device, HDR, size);
					let ok = steps.add(
						ctx,
						&half_step(
							"near_blur",
							&[In::Color(&near), In::Color(&halves.sides), In::Color(&normal)],
							&numbers(blur),
						),
						Target::View(to.clone(), false),
					);
					if !ok {
						return None;
					}
					near = to;
				}
				if !ok {
					return None;
				}
			}
			let open = ao.as_ref().map_or(&black, |(_, view)| view);
			steps
				.add(
					ctx,
					&StepDesc {
						shader: shaders::BOUNCED_LIGHT,
						entry: "join",
						format: BOUNCED_FORMAT,
						inputs: &[
							In::Color(&near),
							In::Color(&halves.sides),
							In::Color(&normal),
							In::Color(&halves.light),
							In::Color(open),
							In::Unfiltered(&depth),
							In::Uniform(&camera.buffer),
						],
						params: &numbers(0),
						additive: false,
					},
					Target::Slot("bounced_light"),
				)
				.then_some(Gather {
					pipeline,
					field: field.group.clone(),
					group,
					size,
				})
		})();
		kept.has_history = made.is_some() && near_rays > 0.0;
		*ctx.view_state::<ViewLight>() = kept;
		made
	}
}
