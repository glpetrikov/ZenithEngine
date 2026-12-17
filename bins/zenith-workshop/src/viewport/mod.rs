//! The viewport: the engine's renderer draws the world into an offscreen
//! texture, the texture is read back and GPUI shows it as an image.

mod gpu;
mod readback;
mod scene;

use std::{cell::Cell, rc::Rc, sync::Arc};

use bevy_ecs::schedule::Schedule;
use gpui::{Context, Corners, IntoElement, Render, RenderImage, Window, canvas, div, prelude::*};
use readback::Readback;
use zenith_renderer::{
	targets::{RenderTargetId, RenderTargets},
	wgpu,
};

/// What the viewport has once a GPU was found.
struct Gpu {
	device: wgpu::Device,
	queue: wgpu::Queue,
	world: zenith_world::World,
	schedule: Schedule,
	target: RenderTargetId,
	readback: Readback,
}

pub struct Viewport {
	gpu: Option<Gpu>,
	/// The picture shown now.
	image: Option<Arc<RenderImage>>,
	/// The size of the panel in device pixels, as the last layout saw it.
	size: Rc<Cell<(u32, u32)>>,
}

impl Viewport {
	pub fn new() -> Self {
		let gpu = gpu::open().map(|(device, queue)| {
			let (mut world, target) = scene::world(&device, &queue, (1, 1));
			scene::add_sample(&mut world);
			Gpu {
				device,
				queue,
				world,
				schedule: zenith_renderer::schedule(),
				target,
				readback: Readback::default(),
			}
		});
		if gpu.is_none() {
			eprintln!("no GPU for the viewport: it stays empty");
		}
		Self {
			gpu,
			image: None,
			size: Rc::new(Cell::new((0, 0))),
		}
	}
	/// Draws a frame at the size the panel had, and takes the newest picture
	/// that came back from the GPU.
	fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let Some(gpu) = &mut self.gpu else {
			return;
		};
		let (width, height) = self.size.get();
		if width == 0 || height == 0 {
			// Not laid out yet, or hidden.
			return;
		}
		let ecs = gpu.world.world_mut();
		ecs.resource_mut::<RenderTargets>()
			.resize(&gpu.device, gpu.target, (width, height));
		gpu.schedule.run(ecs);
		if let Some(target) = ecs.resource::<RenderTargets>().get(gpu.target) {
			gpu.readback.copy(&gpu.device, &gpu.queue, &target.texture);
		}
		if let Some(image) = gpu.readback.take(&gpu.device)
			&& let Some(old) = self.image.replace(image)
		{
			// Each picture takes space in GPUI's atlas until it is dropped.
			cx.drop_image(old, Some(window));
		}
	}
}
impl Render for Viewport {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		self.frame(window, cx);
		if self.gpu.is_some() {
			// Draw again on the next frame: the world can change at any time.
			window.request_animation_frame();
		}
		let size = self.size.clone();
		let image = self.image.clone();
		div().size_full().child(
			canvas(
				move |bounds, window, _| {
					let device = bounds.size.to_device_pixels(window.scale_factor());
					let width = u32::try_from(device.width.0).unwrap_or(0);
					let height = u32::try_from(device.height.0).unwrap_or(0);
					size.set((width, height));
				},
				move |bounds, (), window, _| {
					let Some(image) = image else {
						return;
					};
					if let Err(error) = window.paint_image(bounds, bounds, Corners::default(), image, 0, false) {
						eprintln!("the viewport image cannot be painted: {error}");
					}
				},
			)
			.size_full(),
		)
	}
}
