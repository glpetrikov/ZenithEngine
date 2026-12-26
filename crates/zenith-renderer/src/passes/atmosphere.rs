//! `zenith.atmosphere`: a sky that is made from the sun: blue at noon, red when
//! it goes down (after S. Hillaire, 2020).
//!
//! The node makes a few small tables on the GPU ([`AtmosphereData`]): how much
//! light gets through the air, the light that is scattered in it again and
//! again, and the sky as the eye sees it. The first two change with the
//! settings, the last one with the sun and the height of the camera; when
//! nothing changes nothing is done. Link the output to `zenith.sky`, which
//! draws it, to `zenith.environment_light`, which lights the world with it, and
//! to `zenith.aerial_perspective`, which puts the air before what is far away.
//! There it takes the place of the picture of the `Environment`.
//!
//! The sun is the directional light that casts the shadow, or the first one.
//! The air takes a part of its light on the way down: like the jitter of
//! `zenith.taa`, that is written into the lights of the view, and all passes of
//! the frame see it. A view with no directional light has no atmosphere, and
//! neither has a 2D camera.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use zenith_error::{ZResult, ZenithError};

use super::{
	inputs::{CameraData, LightsData},
	light_probes::{WRITTEN, entries},
};
use crate::{
	cache::{ComputeKey, ComputePipelineId, LayoutId, SamplerKey},
	graph::{
		ExecContext, InitContext, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, pass::data,
	},
	reflection::ReflectionProbes,
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WAY_OUT: (u32, u32) = (256, 64);
const SCATTER: (u32, u32) = (32, 32);
const SKY: (u32, u32) = (256, 128);
const PICTURE: (u32, u32) = (512, 256);

/// `Air` of `air.wesl`. Lengths are in kilometers.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct AirUniform {
	pub planet: [f32; 4],
	pub rayleigh: [f32; 4],
	pub mie: [f32; 4],
	pub ozone: [f32; 4],
	pub ground: [f32; 4],
	pub sun: [f32; 4],
	pub light: [f32; 4],
}

impl AirUniform {
	/// The share of the light from the side `up` (the y of the way to it) that
	/// gets to the height `h`: what the table of the shader has, for the
	/// lights, which the processor writes.
	pub fn way_out(&self, h: f64, up: f64) -> Vec3 {
		const STEPS: u32 = 64;
		let [radius, top, ..] = self.planet.map(f64::from);
		let over = |h: f64| h * 2.0_f64.mul_add(radius, h);
		let (r, up) = (radius + h, up.clamp(-1.0, 1.0));
		let horizon = -over(h).max(0.0).sqrt() / r;
		let risen = ((up - horizon) / 0.0094 + 0.5).clamp(0.0, 1.0);
		let risen = risen * risen * 2.0_f64.mul_add(-risen, 3.0);
		if risen <= 0.0 {
			return Vec3::ZERO;
		}
		let b = r * up;
		let reach = b.mul_add(b, over(top) - over(h)).max(0.0).sqrt() - b;
		let step = reach / f64::from(STEPS);
		let mut depth = [0.0_f64; 3];
		for i in 0..STEPS {
			let t = (f64::from(i) + 0.5) * step;
			let past = t.mul_add(2.0_f64.mul_add(b, t), over(h));
			let there = (past / (radius.mul_add(radius, past).sqrt() + radius)).max(0.0);
			let clean = (-there / f64::from(self.rayleigh[3])).exp();
			let dust = f64::from(self.mie[1]) * (-there / f64::from(self.mie[2])).exp();
			let ozone = (1.0 - (there - 25.0).abs() / 15.0).max(0.0);
			for (channel, depth) in depth.iter_mut().enumerate() {
				let gas = f64::from(self.ozone[channel]).mul_add(ozone, dust);
				*depth = f64::from(self.rayleigh[channel])
					.mul_add(clean, gas)
					.mul_add(step, *depth);
			}
		}
		#[allow(clippy::cast_possible_truncation)] // a share
		Vec3::from_array(depth.map(|depth| ((-depth).exp() * risen) as f32))
	}
}

/// The data `atmosphere`: the tables of a view.
#[derive(Clone, Debug)]
pub struct AtmosphereData {
	pub air: AirUniform,
	/// The same for the shaders.
	pub uniform: wgpu::Buffer,
	/// The light that is left on the way out of the air, by the height and the
	/// angle.
	pub way_out: wgpu::TextureView,
	/// The light that was scattered more than once.
	pub scattered: wgpu::TextureView,
	/// The sky as the eye sees it.
	pub sky: wgpu::TextureView,
	/// The sky as an equirectangular picture, without the disc of the sun.
	pub picture: wgpu::TextureView,
	/// Another number when the picture is another one.
	pub picture_version: u64,
	/// The air takes its part of the light of the sun.
	pub dims_sun: bool,
}

/// Takes from the directional lights of the view what the air takes.
pub(super) fn dim_the_sun(ctx: &PrepareContext<'_>, data: &AtmosphereData) {
	let Some(lights) = ctx.data::<LightsData>("lights").filter(|_| data.dims_sun) else {
		return;
	};
	let mut uniform = lights.uniform;
	for light in uniform.directional.iter_mut().take(uniform.counts[0] as usize) {
		let share = data
			.air
			.way_out(f64::from(data.air.planet[2]), -f64::from(light.direction[1]));
		for (color, share) in light.color.iter_mut().zip(share.to_array()) {
			*color *= share;
		}
	}
	ctx.queue.write_buffer(&lights.buffer, 0, bytemuck::bytes_of(&uniform));
}

/// The textures of a view.
struct Tables {
	uniform: wgpu::Buffer,
	way_out: wgpu::TextureView,
	scattered: wgpu::TextureView,
	sky: wgpu::TextureView,
	picture: wgpu::TextureView,
}

impl Tables {
	fn new(device: &wgpu::Device) -> Self {
		let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
		Self {
			uniform: device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Air"),
				size: size_of::<AirUniform>() as u64,
				usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}),
			way_out: table(device, "Zenith Air Way Out", WAY_OUT, usage),
			scattered: table(device, "Zenith Air Scattered", SCATTER, usage),
			sky: table(device, "Zenith Air Sky", SKY, usage),
			picture: table(device, "Zenith Air Picture", PICTURE, usage),
		}
	}
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewAir {
	tables: Option<Tables>,
	/// The air the tables are of, that of the picture, and the pipelines they
	/// were made with.
	sky_of: Option<AirUniform>,
	picture_of: Option<AirUniform>,
	pipelines: Option<[ComputePipelineId; 4]>,
	version: u64,
}

/// A table that is written in this frame.
struct Step {
	pipeline: ComputePipelineId,
	group: wgpu::BindGroup,
	size: (u32, u32),
}

pub struct Atmosphere {
	/// Kilometers.
	planet_radius: f32,
	height: f32,
	rayleigh: f32,
	mie: f32,
	mie_anisotropy: f32,
	ozone: f32,
	ground: [f32; 3],
	/// The height of the sea in the world, in meters.
	sea_level: f64,
	/// Degrees.
	sun_size: f32,
	sun_brightness: f32,
	intensity: f32,
	dims_sun: bool,
	layout: Option<LayoutId>,
	black: Option<wgpu::TextureView>,
	steps: Vec<Step>,
}

impl Default for Atmosphere {
	fn default() -> Self {
		Self {
			planet_radius: 6360.0,
			height: 100.0,
			rayleigh: 1.0,
			mie: 1.0,
			mie_anisotropy: 0.8,
			ozone: 1.0,
			ground: [0.3; 3],
			sea_level: 0.0,
			sun_size: 0.53,
			sun_brightness: 30.0,
			intensity: 1.0,
			dims_sun: true,
			layout: None,
			black: None,
			steps: Vec::new(),
		}
	}
}

const fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 6] {
	const fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
		wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::COMPUTE,
			ty,
			count: None,
		}
	}
	const READ: wgpu::BindingType = wgpu::BindingType::Texture {
		sample_type: wgpu::TextureSampleType::Float { filterable: true },
		view_dimension: wgpu::TextureViewDimension::D2,
		multisampled: false,
	};
	[
		entry(
			0,
			wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: false,
				min_binding_size: None,
			},
		),
		entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
		entry(2, READ),
		entry(3, READ),
		entry(4, READ),
		entry(5, WRITTEN),
	]
}

fn table(device: &wgpu::Device, label: &str, size: (u32, u32), usage: wgpu::TextureUsages) -> wgpu::TextureView {
	device
		.create_texture(&wgpu::TextureDescriptor {
			label: Some(label),
			size: wgpu::Extent3d {
				width: size.0,
				height: size.1,
				depth_or_array_layers: 1,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: FORMAT,
			usage,
			view_formats: &[],
		})
		.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Whether the settings of the air are the same, whatever the sun and the
/// height of the eye.
fn same_air(a: &AirUniform, b: &AirUniform) -> bool {
	let settings = |air: &AirUniform| {
		(
			[air.planet[0], air.planet[1]],
			air.rayleigh,
			air.mie,
			air.ozone,
			[air.ground[0], air.ground[1], air.ground[2]],
		)
	};
	settings(a) == settings(b)
}

/// Whether the picture of `a` will do for `b`: what is lit by it is not made
/// anew for each hair the sun goes on.
fn picture_will_do(a: &AirUniform, b: &AirUniform) -> bool {
	/// A fifth of a degree.
	const TURN: f32 = 0.0035;
	let way = |air: &AirUniform| Vec3::from_slice(&air.sun[..3]);
	let light = |air: &AirUniform| Vec3::from_slice(&air.light[..3]);
	let heights = (a.planet[2], b.planet[2]);
	same_air(a, b)
		&& way(a).distance(way(b)) < TURN
		&& light(a).distance(light(b)) <= 0.01 * light(a).length()
		&& (heights.0 - heights.1).abs() < 0.05f32.mul_add(heights.0, 0.05)
}

/// Whether the sun stands and shines about the same, wherever the eye is.
pub(crate) fn same_day(a: &AirUniform, b: &AirUniform) -> bool {
	let mut there = *b;
	there.planet[2] = a.planet[2];
	picture_will_do(a, &there)
}

impl RenderPass for Atmosphere {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.atmosphere", "Atmosphere", PassCategory::Lighting)
			.output(OutputDesc::data("atmosphere", data::ATMOSPHERE))
			.param(
				ParamDesc::float("rayleigh", 1.0)
					.range(0.0, 10.0)
					.tooltip("How thick the clean air is: it makes the blue, and the red of the evening"),
			)
			.param(
				ParamDesc::float("mie", 1.0)
					.range(0.0, 50.0)
					.tooltip("How much dust and mist there is: the white around the sun and at the horizon"),
			)
			.param(
				ParamDesc::float("mie_anisotropy", 0.8)
					.range(0.0, 0.95)
					.tooltip("How narrow the glow around the sun is"),
			)
			.param(
				ParamDesc::float("ozone", 1.0)
					.range(0.0, 10.0)
					.tooltip("How much ozone there is: the deep blue after the sun is down"),
			)
			.param(ParamDesc::color("ground", [0.3, 0.3, 0.3, 1.0]).tooltip(
				"The color of the planet (linear): it lights the air from below, and is seen under the horizon",
			))
			.param(
				ParamDesc::float("sea_level", 0.0)
					.range(-100_000.0, 100_000.0)
					.tooltip("The height (world y, in meters) of the ground of the planet"),
			)
			.param(
				ParamDesc::float("planet_radius", 6360.0)
					.range(10.0, 100_000.0)
					.tooltip("In kilometers"),
			)
			.param(
				ParamDesc::float("height", 100.0)
					.range(5.0, 1000.0)
					.tooltip("How high the air goes, in kilometers"),
			)
			.param(
				ParamDesc::float("sun_size", 0.53)
					.range(0.05, 20.0)
					.tooltip("The disc of the sun in the sky, in degrees"),
			)
			.param(
				ParamDesc::float("sun_brightness", 30.0)
					.range(0.0, 1000.0)
					.tooltip("How much brighter the disc is than the light of the sun; 0: there is no disc"),
			)
			.param(
				ParamDesc::float("intensity", 1.0)
					.range(0.0, 64.0)
					.tooltip("A multiplier of the sky, not of the light of the sun"),
			)
			.param(ParamDesc::bool("dim_sun", true).tooltip(
				"The air takes its part of the light of the sun: it gets red and weak at the horizon, and goes out under it",
			))
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name, default: f32, low, high| params.float(name).unwrap_or(default).clamp(low, high);
		self.rayleigh = float("rayleigh", 1.0, 0.0, 10.0);
		self.mie = float("mie", 1.0, 0.0, 50.0);
		self.mie_anisotropy = float("mie_anisotropy", 0.8, 0.0, 0.95);
		self.ozone = float("ozone", 1.0, 0.0, 10.0);
		let [r, g, b, _] = params.vec4("ground").unwrap_or([0.3; 4]);
		self.ground = [r, g, b].map(|share| share.clamp(0.0, 1.0));
		self.sea_level = f64::from(params.float("sea_level").unwrap_or(0.0));
		self.planet_radius = float("planet_radius", 6360.0, 10.0, 100_000.0);
		self.height = float("height", 100.0, 5.0, 1000.0);
		self.sun_size = float("sun_size", 0.53, 0.05, 20.0);
		self.sun_brightness = float("sun_brightness", 30.0, 0.0, 1000.0);
		self.intensity = float("intensity", 1.0, 0.0, 64.0);
		self.dims_sun = params.bool("dim_sun").unwrap_or(true);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::ATMOSPHERE).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::ATMOSPHERE)));
		}
		self.layout = Some(ctx.cache.layout(&layout_entries()));
		self.black = Some(table(
			ctx.device,
			"Zenith No Air",
			(1, 1),
			wgpu::TextureUsages::TEXTURE_BINDING,
		));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let Some(data) = self.prepare_tables(ctx) else {
			return PassAction::Skip;
		};
		dim_the_sun(ctx, &data);
		if let Some(probes) = ctx.world.get_resource::<ReflectionProbes>() {
			probes.share_atmosphere(data.clone());
		}
		ctx.set_data("atmosphere", data);
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		if self.steps.is_empty() {
			return Ok(());
		}
		let cache = ctx.cache;
		let mut pass = ctx.begin_compute_pass("atmosphere");
		for step in &self.steps {
			let Some(pipeline) = cache.get_compute_pipeline(step.pipeline) else {
				continue;
			};
			pass.set_pipeline(pipeline);
			pass.set_bind_group(0, &step.group, &[]);
			pass.dispatch_workgroups(step.size.0.div_ceil(8), step.size.1.div_ceil(8), 1);
		}
		Ok(())
	}
}

impl Atmosphere {
	/// The air of the view, if it has a sun.
	#[allow(clippy::cast_possible_truncation)] // kilometers
	fn air(&self, camera: &CameraData, lights: &LightsData) -> Option<AirUniform> {
		// What the air of the earth does to red, green and blue light.
		const RAYLEIGH: [f32; 3] = [5.802e-3, 13.558e-3, 33.1e-3];
		const OZONE: [f32; 3] = [0.650e-3, 1.881e-3, 0.085e-3];
		const MIE: [f32; 2] = [3.996e-3, 4.440e-3];

		let suns = &lights.uniform.directional[..lights.uniform.counts[0] as usize];
		let sun = suns
			.iter()
			.find(|light| light.color[3] > 0.5)
			.or_else(|| suns.first())?;
		let [x, y, z, _] = sun.direction;
		let to_sun = -Vec3::new(x, y, z).normalize_or(Vec3::NEG_Y);
		let light = Vec3::from_slice(&sun.color[..3]) * self.intensity;
		let height = ((camera.position.y - self.sea_level) / 1000.0) as f32;
		let clean = RAYLEIGH.map(|share| share * self.rayleigh);
		let ozone = OZONE.map(|share| share * self.ozone);
		Some(AirUniform {
			// Not in the ground, and not out of the air: from space there is
			// nothing to see here.
			planet: [
				self.planet_radius,
				self.height,
				height.clamp(0.001, self.height * 0.99),
				0.0,
			],
			rayleigh: [clean[0], clean[1], clean[2], 8.0],
			mie: [MIE[0] * self.mie, MIE[1] * self.mie, 1.2, self.mie_anisotropy],
			ozone: [ozone[0], ozone[1], ozone[2], 0.0],
			ground: [
				self.ground[0],
				self.ground[1],
				self.ground[2],
				(self.sun_size * 0.5).to_radians().cos(),
			],
			sun: [to_sun.x, to_sun.y, to_sun.z, self.sun_brightness],
			light: [light.x, light.y, light.z, 0.0],
		})
	}

	fn prepare_tables(&mut self, ctx: &mut PrepareContext<'_>) -> Option<AtmosphereData> {
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let lights = ctx.data::<LightsData>("lights").cloned()?;
		// A 2D camera keeps the color it is cleared to.
		if camera.uniform.proj[3][3] > 0.5 {
			return None;
		}
		let air = self.air(&camera, &lights)?;
		let layout_id = self.layout?;
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let shader = ctx.cache.named_shader(shaders::ATMOSPHERE)?;
		let pipelines = ["way_out", "scatter", "sky", "picture"].map(|entry| {
			ctx.cache.compute_pipeline(&ComputeKey {
				shader,
				entry,
				layouts: vec![layout_id],
			})
		});
		if pipelines.iter().any(|id| ctx.cache.get_compute_pipeline(*id).is_none()) {
			return None;
		}
		let device = ctx.device;
		let state = ctx.view_state::<ViewAir>();
		let tables = state.tables.get_or_insert_with(|| Tables::new(device));
		if state.pipelines != Some(pipelines) {
			state.pipelines = Some(pipelines);
			state.sky_of = None;
			state.picture_of = None;
		}
		let new_air = state.sky_of.as_ref().is_none_or(|before| !same_air(before, &air));
		let new_sky = state.sky_of != Some(air);
		let new_picture = state
			.picture_of
			.as_ref()
			.is_none_or(|before| !picture_will_do(before, &air));
		state.sky_of = Some(air);
		if new_picture {
			state.picture_of = Some(air);
			state.version += 1;
		}
		let data = AtmosphereData {
			air,
			uniform: tables.uniform.clone(),
			way_out: tables.way_out.clone(),
			scattered: tables.scattered.clone(),
			sky: tables.sky.clone(),
			picture: tables.picture.clone(),
			picture_version: state.version,
			dims_sun: self.dims_sun,
		};
		if !new_sky {
			return Some(data);
		}

		ctx.queue.write_buffer(&data.uniform, 0, bytemuck::bytes_of(&air));
		let sampler = ctx.cache.sampler(&SamplerKey::LINEAR_CLAMP);
		let black = self.black.as_ref()?;
		let mut add = |at: usize, reads: [&wgpu::TextureView; 3], to: &wgpu::TextureView, size| {
			let [a, b, c] = reads.map(wgpu::BindingResource::TextureView);
			let group = ctx.bind_group(
				&layout,
				&entries([
					data.uniform.as_entire_binding(),
					wgpu::BindingResource::Sampler(&sampler),
					a,
					b,
					c,
					wgpu::BindingResource::TextureView(to),
				]),
			);
			self.steps.push(Step {
				pipeline: pipelines[at],
				group,
				size,
			});
		};
		if new_air {
			add(0, [black; 3], &data.way_out, WAY_OUT);
			add(1, [&data.way_out, black, black], &data.scattered, SCATTER);
		}
		add(2, [&data.way_out, &data.scattered, black], &data.sky, SKY);
		if new_picture {
			add(3, [black, black, &data.sky], &data.picture, PICTURE);
		}
		Some(data)
	}
}

/// `zenith.shared_atmosphere`: the atmosphere of the camera that is drawn, for
/// the pictures of the reflection probes. When there is none, their sky is that
/// of the `Environment`.
#[derive(Default)]
pub struct SharedAtmosphere;

impl RenderPass for SharedAtmosphere {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.shared_atmosphere", "Shared Atmosphere", PassCategory::Input)
			.output(OutputDesc::data("atmosphere", data::ATMOSPHERE))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let Some(data) = ctx
			.world
			.get_resource::<ReflectionProbes>()
			.and_then(ReflectionProbes::shared_atmosphere)
		else {
			return PassAction::Skip;
		};
		dim_the_sun(ctx, &data);
		ctx.set_data("atmosphere", data);
		PassAction::Run
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn earth() -> AirUniform {
		AirUniform {
			planet: [6360.0, 100.0, 0.001, 0.0],
			rayleigh: [5.802e-3, 13.558e-3, 33.1e-3, 8.0],
			mie: [3.996e-3, 4.44e-3, 1.2, 0.8],
			ozone: [0.65e-3, 1.881e-3, 0.085e-3, 0.0],
			ground: [0.3, 0.3, 0.3, 1.0],
			sun: [0.0, 1.0, 0.0, 30.0],
			light: [1.0; 4],
		}
	}

	#[test]
	fn the_sun_overhead_loses_what_the_whole_height_of_the_air_takes() {
		// The thickness is the share at the ground times the height it falls by
		// e in; the ozone is a triangle 15 km wide on each side.
		let right = [0.0, 1.0, 2.0].map(|channel: f32| {
			#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0, 1, 2
			let channel = channel as usize;
			let air = earth();
			let gas = air.rayleigh[channel].mul_add(8.0, air.ozone[channel] * 15.0);
			(-air.mie[1].mul_add(1.2, gas)).exp()
		});
		let share = earth().way_out(0.001, 1.0);
		assert!(
			share.distance(Vec3::from_array(right)) < 0.004,
			"{share} is not {right:?}"
		);
	}

	#[test]
	fn the_sun_gets_red_at_the_horizon_and_goes_out_under_it() {
		let air = earth();
		let low = air.way_out(0.001, 2.0_f64.to_radians().sin());
		assert!(low.x > 4.0 * low.z, "it is red: {low}");
		assert!(low.x < 0.7, "and weak: {low}");
		assert_eq!(air.way_out(0.001, -0.05), Vec3::ZERO);
		// From high up the horizon is lower.
		assert!(air.way_out(10.0, -0.05).x > 0.0);
	}
}
