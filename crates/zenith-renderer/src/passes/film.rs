//! `zenith.film`: one frame of a film out of many pictures.
//!
//! The recorder (`zenith-film`) puts it in front of the tone mapping of the
//! graph it films with, and says in [`FilmTakes`] which picture of the frame a
//! view draws now. The pass looks at another place inside the pixels in each
//! (so the edges are smooth) and gives the mean of the pictures so far, in
//! linear light. The time goes on between them: that is the motion blur.
//!
//! **Tiles.** A picture larger than a texture of the GPU can be is drawn as
//! `tiles` x `tiles` smaller ones. They are not cut out of the large one: each
//! has the whole view and looks at another pixel in every square of `tiles` x
//! `tiles`, so the bloom, the vignette and the exposure are the same in all of
//! them and there is no seam that could show.
//!
//! A view that is in no [`FilmTakes`] goes through unchanged.

use std::{
	collections::HashMap,
	sync::{Mutex, PoisonError},
};

use bevy_ecs::resource::Resource;
use zenith_error::{ZResult, ZenithError};

use super::{
	auto_exposure::{ExposureData, buffer_of_one},
	fullscreen::{In, Scratch, StepDesc, Steps, Target},
	temporal::{Jitter, halton},
};
use crate::{
	extract::ViewSource,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, ParamDesc, ParamMap, PassAction, PassCategory, PassDesc,
		PrepareContext, RenderPass, SlotKind, TextureDesc, ViewKey, pass::data,
	},
	shaders,
	units::{REFERENCE_EV100, exposure_at},
};

/// The sum of the pictures: a thousand of them would not fit a half float.
const SUM: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How far from the middle of a pixel a picture looks at most, in pixels. More
/// than half: what is between two pixels counts for both of them.
const REACH: f32 = 0.75;

/// Which picture of a frame a view draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Take {
	/// Its number, from 0; 0 begins a new frame.
	pub sample: u32,
	/// How many pictures a frame has.
	pub samples: u32,
	/// How many tiles there are a side, and which one this is.
	pub tiles: u32,
	pub tile: (u32, u32),
	/// It is only drawn so that the passes that remember settle.
	pub rehearsal: bool,
}

impl Take {
	/// A picture nobody sees, of a film with that many `samples` and `tiles`.
	pub const fn rehearsal(samples: u32, tiles: u32) -> Self {
		Self {
			sample: 0,
			samples,
			tiles,
			tile: (0, 0),
			rehearsal: true,
		}
	}

	/// A frame that is one picture is what the view shows anyway.
	const fn is_plain(self) -> bool {
		self.samples <= 1 && self.tiles <= 1
	}

	/// Where in the pixels of its texture it looks, from their middle, in
	/// pixels, x to the right and y down.
	#[allow(clippy::cast_precision_loss)] // small
	fn place(self) -> [f32; 2] {
		if self.is_plain() {
			return [0.0; 2];
		}
		let tiles = self.tiles.max(1) as f32;
		let inside = |base| {
			if self.samples <= 1 {
				return 0.0;
			}
			// Close to the middle more often than far from it.
			let at = halton(self.sample + 1, base).mul_add(2.0, -1.0);
			at.signum() * (1.0 - (1.0 - at.abs()).sqrt()) * REACH
		};
		let along = |tile: u32, base| (tile as f32 + 0.5 + inside(base)) / tiles - 0.5;
		[along(self.tile.0, 2), along(self.tile.1, 3)]
	}
}

/// The takes of the views of the frame. A view without one is no film.
#[derive(Resource, Default, Debug)]
pub struct FilmTakes(pub HashMap<ViewSource, Take>);

impl FilmTakes {
	fn of(&self, key: ViewKey) -> Option<Take> {
		self.0
			.iter()
			.find(|(source, _)| source.key() == key)
			.map(|(_, take)| *take)
	}
}

/// The means as floats, exposed but not tone mapped, for those who ask.
#[derive(Resource, Default)]
pub struct FilmNegatives {
	/// Make them.
	pub wanted: bool,
	pictures: Mutex<HashMap<ViewKey, wgpu::Texture>>,
}

impl FilmNegatives {
	/// The one of the last frame of `view` (`Rgba16Float`).
	pub fn get(&self, view: ViewSource) -> Option<wgpu::Texture> {
		self.pictures
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.get(&view.key())
			.cloned()
	}

	fn set(&self, key: ViewKey, texture: wgpu::Texture) {
		self.pictures
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.insert(key, texture);
	}
}

/// What a view keeps: a sum for each tile, and room for the next one.
#[derive(Default)]
struct Sums {
	jitter: Jitter,
	tiles: Vec<Scratch>,
	spare: Scratch,
	negative: Option<wgpu::Texture>,
	/// An exposure of 1, for a graph that measures none.
	one: Option<wgpu::Buffer>,
}

pub struct Film {
	exposure: f32,
	ev100: f32,
	steps: Steps,
}

impl Default for Film {
	fn default() -> Self {
		Self {
			exposure: 1.0,
			ev100: REFERENCE_EV100,
			steps: Steps::default(),
		}
	}
}

impl RenderPass for Film {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.film", "Film", PassCategory::Post)
			.input(InputDesc::read("hdr", SlotKind::Color))
			.input(InputDesc::read("exposure", SlotKind::data(data::EXPOSURE)).optional())
			.output(OutputDesc::create("color", SlotKind::Color, TextureDesc::HDR))
			.param(
				ParamDesc::float("ev100", REFERENCE_EV100)
					.range(-10.0, 24.0)
					.tooltip("That of the tone mapping after it, for the files with floats"),
			)
			.param(
				ParamDesc::float("exposure", 1.0)
					.range(0.0, 64.0)
					.tooltip("That of the tone mapping after it, for the files with floats"),
			)
	}

	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		self.exposure = params.float("exposure").unwrap_or(1.0);
		self.ev100 = params.float("ev100").unwrap_or(REFERENCE_EV100);
		Ok(())
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::FILM).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::FILM)));
		}
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let mut steps = std::mem::take(&mut self.steps);
		steps.clear();
		let ready = self.prepare_steps(ctx, &mut steps);
		self.steps = steps;
		if ready.is_some() {
			PassAction::Run
		} else {
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		self.steps.run(ctx, "film")
	}
}

impl Film {
	#[allow(clippy::cast_precision_loss)] // small numbers
	fn prepare_steps(&self, ctx: &mut PrepareContext<'_>, steps: &mut Steps) -> Option<()> {
		let hdr = ctx.texture("hdr").cloned()?;
		let size = ctx.texture_size("hdr")?;
		let measured = ctx.data::<ExposureData>("exposure").map(|exposure| exposure.0.clone());
		let take = ctx
			.world
			.get_resource::<FilmTakes>()
			.and_then(|takes| takes.of(ctx.view.key));
		let wanted = ctx
			.world
			.get_resource::<FilmNegatives>()
			.is_some_and(|negatives| negatives.wanted);
		let device = ctx.device;

		let mut kept = std::mem::take(ctx.view_state::<Sums>());
		let mut picture = hdr;
		let mut in_sum = 1;
		let by_hand = if measured.is_some() {
			1.0
		} else {
			exposure_at(self.ev100)
		};
		let light = self.exposure * by_hand;
		let one = kept.one.get_or_insert_with(|| buffer_of_one(device)).clone();
		let exposure = measured.unwrap_or(one);
		let mut ok = true;
		if let Some(take) = take.filter(|take| !take.is_plain()) {
			// The scene goes the other way than the eye.
			let place = take.place();
			let bias = -(take.tiles.max(1) as f32).log2();
			kept.jitter.go_to(ctx, size, [-place[0], -place[1]], bias);
			if !take.rehearsal {
				let tile = (take.tile.1 * take.tiles.max(1) + take.tile.0) as usize;
				while kept.tiles.len() <= tile {
					kept.tiles.push(Scratch::default());
				}
				let goes_on = take.sample > 0 && kept.tiles[tile].is_kept(size);
				let next = kept.spare.view(device, SUM, size);
				let before = if goes_on {
					kept.tiles[tile].view(device, SUM, size)
				} else {
					picture.clone()
				};
				ok &= steps.add(
					ctx,
					&StepDesc {
						shader: shaders::FILM,
						entry: "add",
						format: SUM,
						inputs: &[
							In::Unfiltered(&picture),
							In::Storage(&exposure),
							In::Unfiltered(&before),
						],
						params: &[[f32::from(u8::from(goes_on)), 0.0, 0.0, 0.0]],
						additive: false,
					},
					Target::View(next.clone(), true),
				);
				let Sums { tiles, spare, .. } = &mut kept;
				std::mem::swap(&mut tiles[tile], spare);
				picture = next;
				in_sum = if goes_on { take.sample + 1 } else { 1 };
			}
		}
		let numbers = [[0.0, 1.0 / in_sum as f32, light, 0.0]];
		let inputs = [In::Unfiltered(&picture), In::Storage(&exposure)];
		let mean = StepDesc {
			shader: shaders::FILM,
			entry: "mean",
			format: FORMAT,
			inputs: &inputs,
			params: &numbers,
			additive: false,
		};
		ok &= steps.add(ctx, &mean, Target::Slot("color"));
		if wanted && take.is_some_and(|take| !take.rehearsal) {
			let negative = kept
				.negative
				.take()
				.filter(|negative| (negative.width(), negative.height()) == size)
				.unwrap_or_else(|| new_negative(device, size));
			let view = negative.create_view(&wgpu::TextureViewDescriptor::default());
			let exposed = StepDesc {
				entry: "exposed",
				..mean
			};
			ok &= steps.add(ctx, &exposed, Target::View(view, true));
			if let Some(negatives) = ctx.world.get_resource::<FilmNegatives>() {
				negatives.set(ctx.view.key, negative.clone());
			}
			kept.negative = Some(negative);
		}
		*ctx.view_state::<Sums>() = kept;
		ok.then_some(())
	}
}

fn new_negative(device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
	device.create_texture(&wgpu::TextureDescriptor {
		label: Some("Zenith Film Negative"),
		size: wgpu::Extent3d {
			width: size.0,
			height: size.1,
			depth_or_array_layers: 1,
		},
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: FORMAT,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
		view_formats: &[],
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	fn take(sample: u32, samples: u32, tiles: u32, tile: (u32, u32)) -> Take {
		Take {
			sample,
			samples,
			tiles,
			tile,
			rehearsal: false,
		}
	}

	#[test]
	fn the_tiles_look_at_the_middles_of_the_pixels_of_the_large_picture() {
		assert_eq!(take(0, 1, 1, (0, 0)).place(), [0.0, 0.0]);
		assert_eq!(take(0, 1, 2, (0, 1)).place(), [-0.25, 0.25]);
		assert_eq!(take(0, 1, 4, (3, 0)).place(), [0.375, -0.375]);
	}

	#[test]
	fn the_samples_are_spread_around_the_middle() {
		let places: Vec<[f32; 2]> = (0..64).map(|i| take(i, 64, 1, (0, 0)).place()).collect();
		for axis in 0..2 {
			let mean = places.iter().map(|place| place[axis]).sum::<f32>() / 64.0;
			assert!(mean.abs() < 0.03, "{mean}");
			assert!(places.iter().all(|place| place[axis].abs() <= REACH));
			assert!(places.iter().any(|place| place[axis] > 0.4), "they go beyond the pixel");
		}
	}
}
