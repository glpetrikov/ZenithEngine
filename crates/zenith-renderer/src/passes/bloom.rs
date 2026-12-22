//! `zenith.bloom`: the glow of bright light around it, and the lens effects
//! (ghosts, halo, anamorphic streaks, stars) made of the same bright pass.
//!
//! The bright part of the HDR picture is brought down a chain of textures (each
//! half the size of the one before), blurred on the way up, and added back into
//! the picture. Everything is in HDR, so the tone mapper that comes after
//! shapes the glow too.
//!
//! A star is the light that the blades of an aperture bend: rays out of every
//! bright point. A ray is made of a few steps with four samples each, and each
//! step reads the one before it four times as far apart, so a ray of 256
//! texels costs 16 samples and has no gaps.

use zenith_error::{ZResult, ZenithError};

use super::fullscreen::{In, Scratch, StepDesc, Steps, Target};
use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind,
	},
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MAX_LEVELS: usize = 8;
/// The samples of a step of a ray, and how much longer every step is.
const STAR_SAMPLES: u32 = 4;
const MAX_STAR_STEPS: u32 = 4;

#[derive(Default)]
struct BloomTextures {
	levels: Vec<Scratch>,
	flare: Scratch,
	/// The steps of a ray, by turns.
	ray: [Scratch; 2],
	star: Scratch,
}

pub struct Bloom {
	threshold: f32,
	knee: f32,
	intensity: f32,
	levels: usize,
	radius: f32,
	flare_intensity: f32,
	ghosts: u32,
	ghost_spacing: f32,
	halo_width: f32,
	ghost_strength: f32,
	halo_strength: f32,
	chromatic: f32,
	streak_intensity: f32,
	streak_length: f32,
	star_intensity: f32,
	star_rays: u32,
	star_length: f32,
	star_rotation: f32,
	steps: Steps,
}

impl Default for Bloom {
	fn default() -> Self {
		Self {
			threshold: 1.0,
			knee: 0.5,
			intensity: 0.15,
			levels: 6,
			radius: 1.0,
			flare_intensity: 0.0,
			ghosts: 4,
			ghost_spacing: 0.35,
			halo_width: 0.4,
			ghost_strength: 1.0,
			halo_strength: 1.0,
			chromatic: 2.0,
			streak_intensity: 0.0,
			streak_length: 24.0,
			star_intensity: 0.0,
			star_rays: 6,
			star_length: 0.25,
			star_rotation: 0.0,
			steps: Steps::default(),
		}
	}
}

/// A step of a ray of the stars.
struct StarStep {
	/// The number of the step in its ray.
	index: usize,
	first: bool,
	last: bool,
	/// From one sample to the next, in texels.
	offset: [f32; 2],
	/// What is left of the light after one offset.
	fade: f32,
	scale: f32,
}

impl Bloom {
	/// Adds the steps that draw the rays of `source`, of `size` texels, into
	/// `star`.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn add_star(
		&self,
		ctx: &mut PrepareContext<'_>,
		steps: &mut Steps,
		source: &wgpu::TextureView,
		ray: &[wgpu::TextureView; 2],
		star: &wgpu::TextureView,
		size: (u32, u32),
	) -> bool {
		let mut ok = true;
		for (i, step) in self.star_steps(size.1).into_iter().enumerate() {
			let from = if step.first { source } else { &ray[(step.index + 1) % 2] };
			let to = if step.last {
				// The first ray clears what is there, the others add to it.
				Target::View(star.clone(), i == step.index)
			} else {
				Target::View(ray[step.index % 2].clone(), true)
			};
			let mut params = [[0.0; 4]; 5];
			params[4] = [
				step.offset[0] / size.0 as f32,
				step.offset[1] / size.1 as f32,
				step.fade,
				step.scale,
			];
			ok &= steps.add(
				ctx,
				&StepDesc {
					shader: shaders::BLOOM,
					entry: "star",
					format: FORMAT,
					inputs: &[In::Color(from)],
					params: &params,
					additive: step.last,
				},
				to,
			);
		}
		ok
	}

	/// The steps of all rays, for a picture of `height` texels.
	#[allow(clippy::cast_precision_loss)] // small numbers
	fn star_steps(&self, height: u32) -> Vec<StarStep> {
		let longest = STAR_SAMPLES.pow(MAX_STAR_STEPS) as f32;
		let length = (self.star_length * height as f32).clamp(1.0, longest);
		// A hundredth of the light is left at the end.
		let fade_per_texel = (0.01_f32.ln() / length).exp();
		let mut count = 1;
		while count < MAX_STAR_STEPS && (STAR_SAMPLES.pow(count) as f32) < length {
			count += 1;
		}
		let mut steps = Vec::new();
		for ray in 0..self.star_rays {
			let turn = ray as f32 / self.star_rays as f32 * std::f32::consts::TAU;
			// From the ray that goes up; y goes down in a texture.
			let (x, y) = (self.star_rotation.to_radians() + turn).sin_cos();
			for index in 0..count {
				let spacing = STAR_SAMPLES.pow(index) as f32;
				let last = index + 1 == count;
				steps.push(StarStep {
					index: index as usize,
					first: index == 0,
					last,
					offset: [-x * spacing, -y * spacing],
					fade: fade_per_texel.powf(spacing),
					scale: if last {
						self.star_intensity / self.star_rays as f32
					} else {
						1.0
					},
				});
			}
		}
		steps
	}
}

impl RenderPass for Bloom {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.bloom", "Bloom", PassCategory::Post)
			.input(InputDesc::write("hdr", SlotKind::Color))
			.output(OutputDesc::pass_through("hdr", SlotKind::Color, "hdr"))
			.param(
				ParamDesc::float("threshold", 1.0)
					.range(0.0, 64.0)
					.tooltip("Light below this brightness does not glow"),
			)
			.param(
				ParamDesc::float("knee", 0.5)
					.range(0.0, 1.0)
					.tooltip("How soft the threshold is"),
			)
			.param(
				ParamDesc::float("intensity", 0.15)
					.range(0.0, 8.0)
					.tooltip("How much of the glow is added"),
			)
			.param(
				ParamDesc::int("levels", 6)
					.range(1.0, 8.0)
					.tooltip("The steps down, each half the size: more is a wider glow"),
			)
			.param(
				ParamDesc::float("radius", 1.0)
					.range(0.25, 4.0)
					.tooltip("The width of the blur of every step"),
			)
			.param(
				ParamDesc::float("flare_intensity", 0.0)
					.range(0.0, 8.0)
					.tooltip("Lens flare (ghosts and halo); 0 is off"),
			)
			.param(ParamDesc::int("ghosts", 4).range(0.0, 8.0).tooltip("How many ghosts"))
			.param(
				ParamDesc::float("ghost_spacing", 0.35)
					.range(0.0, 1.0)
					.tooltip("How far apart the ghosts are"),
			)
			.param(
				ParamDesc::float("halo_width", 0.4)
					.range(0.0, 1.0)
					.tooltip("The radius of the halo"),
			)
			.param(ParamDesc::float("ghost_strength", 1.0).range(0.0, 4.0))
			.param(ParamDesc::float("halo_strength", 1.0).range(0.0, 4.0))
			.param(
				ParamDesc::float("chromatic", 2.0)
					.range(0.0, 16.0)
					.tooltip("The colors of a ghost are shifted apart by this many pixels"),
			)
			.param(
				ParamDesc::float("streak_intensity", 0.0)
					.range(0.0, 8.0)
					.tooltip("Anamorphic streaks along x; 0 is off"),
			)
			.param(
				ParamDesc::float("streak_length", 24.0)
					.range(1.0, 128.0)
					.tooltip("The length of a streak, in pixels of the quarter-size picture"),
			)
			.param(
				ParamDesc::float("star_intensity", 0.0)
					.range(0.0, 8.0)
					.tooltip("Rays out of bright points, shared by all rays; 0 is off"),
			)
			.param(
				ParamDesc::int("star_rays", 6)
					.range(2.0, 8.0)
					.tooltip("The rays of a star: an aperture of 6 blades makes 6"),
			)
			.param(
				ParamDesc::float("star_length", 0.25)
					.range(0.01, 1.0)
					.tooltip("How long a ray is, as a share of the height of the picture"),
			)
			.param(
				ParamDesc::float("star_rotation", 0.0)
					.range(-180.0, 180.0)
					.tooltip("Turns the star, in degrees; at 0 one ray goes up"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let float = |name: &str, default: f32| params.float(name).unwrap_or(default);
		let int = |name: &str, default: i64| params.int(name).unwrap_or(default);
		self.threshold = float("threshold", 1.0).max(0.0);
		self.knee = float("knee", 0.5).clamp(0.0, 1.0);
		self.intensity = float("intensity", 0.15).max(0.0);
		self.levels = usize::try_from(int("levels", 6)).unwrap_or(1).clamp(1, MAX_LEVELS);
		self.radius = float("radius", 1.0).clamp(0.25, 4.0);
		self.flare_intensity = float("flare_intensity", 0.0).max(0.0);
		self.ghosts = u32::try_from(int("ghosts", 4)).unwrap_or(0).min(8);
		self.ghost_spacing = float("ghost_spacing", 0.35);
		self.halo_width = float("halo_width", 0.4);
		self.ghost_strength = float("ghost_strength", 1.0).max(0.0);
		self.halo_strength = float("halo_strength", 1.0).max(0.0);
		self.chromatic = float("chromatic", 2.0).max(0.0);
		self.streak_intensity = float("streak_intensity", 0.0).max(0.0);
		self.streak_length = float("streak_length", 24.0).max(1.0);
		self.star_intensity = float("star_intensity", 0.0).max(0.0);
		self.star_rays = u32::try_from(int("star_rays", 6)).unwrap_or(2).clamp(2, 8);
		self.star_length = float("star_length", 0.25).clamp(0.0, 1.0);
		self.star_rotation = float("star_rotation", 0.0);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::BLOOM).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::BLOOM)));
		}
		Ok(())
	}

	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.steps.clear();
		let effects = [
			self.intensity,
			self.flare_intensity,
			self.streak_intensity,
			self.star_intensity,
		];
		if effects.iter().all(|&strength| strength <= 0.0) {
			return PassAction::Skip;
		}
		let (Some(hdr), Some((width, height)), Some(format)) = (
			ctx.texture("hdr").cloned(),
			ctx.texture_size("hdr"),
			ctx.texture_format("hdr"),
		) else {
			return PassAction::Skip;
		};
		let device = ctx.device;
		// The levels, each half the one before, down to a few pixels.
		let mut sizes = Vec::new();
		let (mut w, mut h) = ((width / 2).max(1), (height / 2).max(1));
		for _ in 0..self.levels {
			sizes.push((w, h));
			if w <= 2 || h <= 2 {
				break;
			}
			(w, h) = ((w / 2).max(1), (h / 2).max(1));
		}
		let textures = ctx.view_state::<BloomTextures>();
		textures.levels.resize_with(sizes.len(), Scratch::default);
		let levels: Vec<wgpu::TextureView> = textures
			.levels
			.iter_mut()
			.zip(&sizes)
			.map(|(scratch, &size)| scratch.view(device, FORMAT, size))
			.collect();
		let flare_size = sizes.get(1).copied().unwrap_or(sizes[0]);
		let flare = textures.flare.view(device, FORMAT, flare_size);
		let star = (self.star_intensity > 0.0).then(|| {
			let [a, b] = &mut textures.ray;
			let ray = [a, b].map(|scratch| scratch.view(device, FORMAT, flare_size));
			(ray, textures.star.view(device, FORMAT, flare_size))
		});

		let texel = |size: (u32, u32)| [1.0 / size.0 as f32, 1.0 / size.1 as f32];
		let shader = shaders::BLOOM;
		let mut ok = true;
		let mut add = |ctx: &mut PrepareContext<'_>, steps: &mut Steps, desc: StepDesc<'_>, target: Target| {
			ok &= steps.add(ctx, &desc, target);
		};
		let mut steps = std::mem::take(&mut self.steps);
		let numbers = |source: (u32, u32), scale: f32| -> Vec<[f32; 4]> {
			let [x, y] = texel(source);
			vec![
				[self.threshold, self.knee, 0.0, self.radius],
				[x, y, scale, 0.0],
				[self.ghosts as f32, self.ghost_spacing, self.halo_width, self.chromatic],
				[
					self.ghost_strength * self.flare_intensity,
					self.halo_strength * self.flare_intensity,
					self.streak_intensity,
					self.streak_length,
				],
			]
		};
		// The bright pass.
		add(
			ctx,
			&mut steps,
			StepDesc {
				shader,
				entry: "prefilter",
				format: FORMAT,
				inputs: &[In::Color(&hdr)],
				params: &numbers((width, height), 1.0),
				additive: false,
			},
			Target::View(levels[0].clone(), false),
		);
		// Down.
		for i in 1..levels.len() {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "down",
					format: FORMAT,
					inputs: &[In::Color(&levels[i - 1])],
					params: &numbers(sizes[i - 1], 1.0),
					additive: false,
				},
				Target::View(levels[i].clone(), false),
			);
		}
		// The rays of the stars, from the first step down before the steps up
		// put the glow in it: a glow has no sharp rays.
		let star_ok = star.as_ref().is_none_or(|(ray, star)| {
			let source = levels.get(1).unwrap_or(&levels[0]);
			self.add_star(ctx, &mut steps, source, ray, star, flare_size)
		});
		// Up, adding.
		for i in (1..levels.len()).rev() {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "up",
					format: FORMAT,
					inputs: &[In::Color(&levels[i])],
					params: &numbers(sizes[i], 1.0),
					additive: true,
				},
				Target::View(levels[i - 1].clone(), false),
			);
		}
		// The lens effects, from the first step down (the picture a quarter of
		// the size).
		let lens_source = levels.get(1).unwrap_or(&levels[0]).clone();
		let lens_size = sizes.get(1).copied().unwrap_or(sizes[0]);
		let lens = self.flare_intensity > 0.0 || self.streak_intensity > 0.0;
		if lens {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "flare",
					format: FORMAT,
					inputs: &[In::Color(&lens_source)],
					params: &numbers(lens_size, 1.0),
					additive: false,
				},
				Target::View(flare.clone(), true),
			);
			if self.streak_intensity > 0.0 {
				add(
					ctx,
					&mut steps,
					StepDesc {
						shader,
						entry: "streak",
						format: FORMAT,
						inputs: &[In::Color(&lens_source)],
						params: &numbers(lens_size, 1.0),
						additive: true,
					},
					Target::View(flare.clone(), false),
				);
			}
		}
		// Into the picture.
		if self.intensity > 0.0 {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "scale",
					format,
					inputs: &[In::Color(&levels[0])],
					params: &numbers(sizes[0], self.intensity),
					additive: true,
				},
				Target::Slot("hdr"),
			);
		}
		if lens {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "scale",
					format,
					inputs: &[In::Color(&flare)],
					params: &numbers(lens_size, 1.0),
					additive: true,
				},
				Target::Slot("hdr"),
			);
		}
		if let Some((_, star)) = &star {
			add(
				ctx,
				&mut steps,
				StepDesc {
					shader,
					entry: "scale",
					format,
					inputs: &[In::Color(star)],
					params: &numbers(flare_size, 1.0),
					additive: true,
				},
				Target::Slot("hdr"),
			);
		}
		self.steps = steps;
		if ok && star_ok {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "bloom")
	}
}
