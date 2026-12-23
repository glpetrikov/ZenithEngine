//! The viewport: the engine's renderer draws the world into an offscreen
//! texture, the texture is read back and GPUI shows it as an image.

mod camera;
mod gpu;
mod input;
mod readback;
mod scene;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

use bevy_ecs::{prelude::IntoScheduleConfigs, schedule::Schedule};
use gpui::{
	Bounds, Context, Corners, DispatchPhase, Entity, FocusHandle, IntoElement, KeyDownEvent, KeyUpEvent, Modifiers,
	ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
	RenderImage, ScrollEvent, Window, canvas, div, prelude::*,
};
use readback::Readback;
use zenith_input::InputEvent;
use zenith_renderer::{
	RenderSet,
	pick::{Outlined, PickQuery, PickRequest, PickResult},
	targets::{DisplayScale, RenderTargetId, RenderTargets},
	wgpu,
};
use zenith_world::Time;

use crate::{selection, selection::Selection};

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
	/// Keys reach the viewport only while it has the focus.
	focus: FocusHandle,
	/// The modifiers GPUI reported last, to see which changed.
	modifiers: Modifiers,
	last_frame: Instant,

	/// Where the left button went down, while it is held.
	press: Option<Point<Pixels>>,
}
impl Viewport {
	pub fn new(cx: &mut Context<Self>) -> Self {
		let gpu = gpu::open().map(|(device, queue)| {
			let (mut world, target) = scene::world(&device, &queue, (1, 1));
			scene::add_sample(&mut world);
			world.world_mut().insert_resource(camera::EditorCamera::default());
			let mut schedule = zenith_renderer::schedule();
			// The camera moves before the renderer takes the views.
			schedule.add_systems(camera::editor_camera.before(RenderSet::Extract));
			Gpu {
				device,
				queue,
				world,
				schedule,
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
			focus: cx.focus_handle(),
			modifiers: Modifiers::default(),
			last_frame: Instant::now(),
			press: None,
		}
	}

	/// Asks the renderer which entity is under `pixel` of the viewport picture.
	fn pick(&mut self, pixel: (u32, u32)) {
		if let Some(gpu) = &mut self.gpu {
			gpu.world.world_mut().resource_mut::<PickRequest>().0 = Some(PickQuery {
				host: scene::CAMERA,
				pixel,
			});
		}
	}

	/// Takes the answer of the renderer, if it came, and selects it.
	fn take_pick(&mut self, cx: &mut Context<Self>) {
		let Some(gpu) = &mut self.gpu else { return };
		if let Some(hit) = gpu.world.world_mut().resource_mut::<PickResult>().0.take() {
			selection::select(hit, cx);
		}
	}

	/// The world the viewport shows, once a GPU was found.
	pub fn world(&self) -> Option<&zenith_world::World> {
		self.gpu.as_ref().map(|gpu| &gpu.world)
	}

	pub fn world_mut(&mut self) -> Option<&mut zenith_world::World> {
		self.gpu.as_mut().map(|gpu| &mut gpu.world)
	}

	/// Gives an input event to the world of the viewport.
	fn send(&mut self, event: InputEvent) {
		if let Some(gpu) = &mut self.gpu {
			gpu.world.input_mut().apply(event);
		}
	}
	/// Draws a frame at the size the panel had, and takes the newest picture
	/// that came back from the GPU.
	fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let now = Instant::now();
		// Clamped, so a long pause does not throw the camera across the world.
		let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
		self.last_frame = now;
		let Some(gpu) = &mut self.gpu else {
			return;
		};
		let (width, height) = self.size.get();
		if width == 0 || height == 0 {
			// Not laid out yet, or hidden.
			return;
		}
		let ecs = gpu.world.world_mut();
		ecs.resource_mut::<Time>().advance(dt);
		ecs.resource_mut::<RenderTargets>()
			.resize(&gpu.device, gpu.target, (width, height));
		let selected = cx.global::<Selection>().0;
		ecs.resource_mut::<Outlined>().0 = selected.into_iter().collect();
		ecs.insert_resource(DisplayScale(window.scale_factor()));
		gpu.schedule.run(ecs);
		if let Some(target) = ecs.resource::<RenderTargets>().get(gpu.target) {
			gpu.readback.copy(&gpu.device, &gpu.queue, &target.texture);
		}
		// What lasts only a frame (mouse movement, the wheel) is over now.
		gpu.world.input_mut().end_frame(dt);
		if let Some(image) = gpu.readback.take(&gpu.device)
			&& let Some(old) = self.image.replace(image)
		{
			// Each picture takes space in GPUI's atlas until it is dropped.
			cx.drop_image(old, Some(window));
		}

		self.take_pick(cx);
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
		let this = cx.entity();
		let focus = self.focus.clone();
		div()
			.size_full()
			.track_focus(&self.focus)
			.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
				// A held key repeats; the input needs only the first press.
				if !event.is_held
					&& let Some(key) = input::key(&event.keystroke)
				{
					this.send(InputEvent::KeyDown(key));
				}
			}))
			.on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
				if let Some(key) = input::key(&event.keystroke) {
					this.send(InputEvent::KeyUp(key));
				}
			}))
			.on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, _| {
				for change in input::modifier_events(this.modifiers, event.modifiers) {
					this.send(change);
				}
				this.modifiers = event.modifiers;
			}))
			.child(
				canvas(
					move |bounds, window, _| {
						let device = bounds.size.to_device_pixels(window.scale_factor());
						let width = u32::try_from(device.width.0).unwrap_or(0);
						let height = u32::try_from(device.height.0).unwrap_or(0);
						size.set((width, height));
					},
					move |bounds, (), window, _| {
						listen(bounds, &this, &focus, window);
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
/// Mouse events for the viewport. They are taken from the whole window, so a
/// drag that leaves the panel keeps turning the camera; presses and the wheel
/// count only inside the panel.
fn listen(bounds: Bounds<Pixels>, viewport: &Entity<Viewport>, focus: &FocusHandle, window: &mut Window) {
	let scale = window.scale_factor();
	let (this, focus) = (viewport.clone(), focus.clone());
	window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
		if phase != DispatchPhase::Bubble || !bounds.contains(&event.position) {
			return;
		}
		focus.focus(window, cx);
		let click = event.button == MouseButton::Left && !event.modifiers.alt;
		this.update(cx, |this, _| {
			this.press = click.then_some(event.position);
			if let Some(button) = input::mouse_button(event.button) {
				this.send(InputEvent::MouseDown(button));
			}
		});
	});
	let this = viewport.clone();
	window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
		if phase != DispatchPhase::Bubble {
			return;
		}
		this.update(cx, |this, _| {
			if event.button == MouseButton::Left
				&& let Some(start) = this.press.take()
				&& (event.position - start).magnitude() < 4.0
			{
				let local = event.position - bounds.origin;
				this.pick(((f32::from(local.x) * scale) as u32, (f32::from(local.y) * scale) as u32));
			}
			if let Some(button) = input::mouse_button(event.button) {
				this.send(InputEvent::MouseUp(button));
			}
		});
	});
	let this = viewport.clone();
	window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
		if phase == DispatchPhase::Bubble {
			let position = input::position(event.position, scale);
			this.update(cx, |this, _| this.send(InputEvent::MouseMoved(position)));
		}
	});
	let this = viewport.clone();
	window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
		if phase == DispatchPhase::Bubble && bounds.contains(&event.position) {
			this.update(cx, |this, _| this.send(InputEvent::Scroll(input::scroll(event))));
		}
	});
}
