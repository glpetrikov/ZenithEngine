//! What the passes share that go on with the picture of the last frame:
//! `zenith.taa` and `zenith.upscale`.

use super::fullscreen::{In, Scratch, StepDesc, Steps, Target};
use crate::{
	graph::{InitContext, PrepareContext},
	prepare::PreparedViews,
	shaders,
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The `index`-th number of the Halton sequence of `base`, in 0..1.
pub(super) fn halton(mut index: u32, base: u32) -> f32 {
	let mut result = 0.0;
	let mut fraction = 1.0 / base as f32;
	while index > 0 {
		result = ((index % base) as f32).mul_add(fraction, result);
		index /= base;
		fraction /= base as f32;
	}
	result
}

/// The jitter of a view: where in the pixels the scene is looked at.
#[derive(Default)]
pub(super) struct Jitter {
	frame: u32,
	last: [f32; 2],
}

impl Jitter {
	/// Moves the camera of the view by a part of a pixel, the next of `count`
	/// places, `strength` times as far as a pixel is wide, and says by how
	/// much (in pixels, x to the right and y down). All passes of the frame
	/// draw with that camera, and read their textures `bias` levels off.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	pub(super) fn next(
		&mut self,
		ctx: &PrepareContext<'_>,
		(width, height): (u32, u32),
		count: u32,
		strength: f32,
		bias: f32,
	) -> [f32; 2] {
		let index = self.frame % count.max(1) + 1;
		self.frame = self.frame.wrapping_add(1);
		let pixels = [(halton(index, 2) - 0.5) * strength, (halton(index, 3) - 0.5) * strength];
		self.go_to(ctx, (width, height), pixels, bias);
		pixels
	}

	/// The same by `pixels`.
	#[allow(clippy::cast_precision_loss)] // sizes of a picture are small
	pub(super) fn go_to(&mut self, ctx: &PrepareContext<'_>, (width, height): (u32, u32), pixels: [f32; 2], bias: f32) {
		// A pixel is 2 / size in clip space, and y goes up.
		let jitter = [pixels[0] * 2.0 / width as f32, -pixels[1] * 2.0 / height as f32];
		let last = std::mem::replace(&mut self.last, jitter);
		if let Some(view) = ctx
			.world
			.get_resource::<PreparedViews>()
			.and_then(|views| views.get(ctx.view.key))
		{
			let uniform = view.uniform.jittered(jitter, last).with_texture_bias(bias);
			ctx.queue.write_buffer(&view.buffer, 0, bytemuck::bytes_of(&uniform));
		}
	}
}

/// The input `motion` if nothing is linked to it: one empty pixel.
pub(super) fn no_motion(ctx: &InitContext<'_>) -> wgpu::TextureView {
	let texture = ctx.device.create_texture(&wgpu::TextureDescriptor {
		label: Some("Zenith No Motion"),
		size: wgpu::Extent3d::default(),
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: FORMAT,
		usage: wgpu::TextureUsages::TEXTURE_BINDING,
		view_formats: &[],
	});
	texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The pixel that says how bright the picture is.
#[derive(Default)]
struct Gray(Scratch);

/// Adds the step that finds what makes the middle of `picture` gray, and gives
/// the pixel it is in.
pub(super) fn add_brightness(
	ctx: &mut PrepareContext<'_>,
	steps: &mut Steps,
	picture: &wgpu::TextureView,
) -> Option<wgpu::TextureView> {
	let device = ctx.device;
	let gray = ctx.view_state::<Gray>().0.view(device, FORMAT, (1, 1));
	steps
		.add(
			ctx,
			&StepDesc {
				shader: shaders::BRIGHTNESS,
				entry: "fs_main",
				format: FORMAT,
				inputs: &[In::Color(picture)],
				params: &[],
				additive: false,
			},
			Target::View(gray.clone(), true),
		)
		.then_some(gray)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	#[allow(clippy::cast_precision_loss)] // 18
	fn the_places_of_the_jitter_are_spread_evenly() {
		for count in [8, 18, 32] {
			let mean = |base| (1..=count).map(|i| halton(i, base)).sum::<f32>() / count as f32;
			assert!((mean(2) - 0.5).abs() < 0.07, "{}", mean(2));
			assert!((mean(3) - 0.5).abs() < 0.07, "{}", mean(3));
		}
	}
}
