//! The viewport: the engine's renderer draws the world into an offscreen
//! texture, the texture is read back and GPUI shows it as an image.

mod camera;
mod gizmo;
mod gpu;
mod input;
mod mode_bar;
mod readback;
mod scene;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

use bevy_ecs::{entity::Entity as EcsEntity, prelude::IntoScheduleConfigs, schedule::Schedule};
use glam::{DVec2, DVec3, Vec3};
use gpui::{
	App, Bounds, Context, Corners, DispatchPhase, Entity, FocusHandle, Hitbox, HitboxBehavior, IntoElement,
	KeyDownEvent, KeyUpEvent, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
	MouseUpEvent, Pixels, Point, Render, RenderImage, ScrollEvent, Window, canvas, div, prelude::*,
};
use readback::Readback;
use zenith_components::Transform;
use zenith_input::{InputEvent, ZKeyCode, ZMouseButton};
use zenith_renderer::{
	GpuCache, RenderSet,
	extract::ExtractedMeshes,
	passes::editor::GizmoLines,
	pick::{Outlined, PickQuery, PickRequest, PickResult},
	targets::{RenderTargetId, RenderTargets},
	wgpu,
};
use zenith_world::Time;

use crate::{
	selection::{self, Selection},
	undo::{self, Command},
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
	/// Keys reach the viewport only while it has the focus.
	focus: FocusHandle,
	/// The modifiers GPUI reported last, to see which changed.
	modifiers: Modifiers,
	last_frame: Instant,

	/// Where the left button went down, while it is held.
	press: Option<Point<Pixels>>,

	/// The gizmo tool: move, rotate or scale.
	mode: gizmo::Mode,
	/// The handle being dragged, and whose it is.
	drag: Option<(EcsEntity, gizmo::Drag)>,
	/// The cursor over the panel, in device pixels.
	cursor: Option<DVec2>,
}
impl Viewport {
	pub fn new(cx: &mut Context<Self>) -> Self {
		let gpu = gpu::open().map(|(device, queue)| {
			let (mut world, target) = scene::world(&device, &queue, (1, 1));
			scene::open_sample(&mut world);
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
			mode: gizmo::Mode::default(),
			drag: None,
			cursor: None,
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

	/// What the gizmo needs from the editor camera, at the size of the panel.
	fn view(&self) -> Option<gizmo::View> {
		let gpu = self.gpu.as_ref()?;
		let (width, height) = self.size.get();
		if width == 0 || height == 0 {
			return None;
		}
		let camera = gpu.world.world().get_resource::<camera::EditorCamera>()?;
		Some(gizmo::View {
			position: camera.position(),
			rotation: camera.rotation().as_dquat(),
			// The editor camera uses the default projection.
			fov_y: 60f64.to_radians(),
			size: DVec2::new(f64::from(width), f64::from(height)),
		})
	}

	//// The selected entity and what the gizmo needs to know about it.
	fn target(&self, cx: &App) -> Option<(EcsEntity, gizmo::Target)> {
		let entity = cx.global::<Selection>().0?;
		let world = self.gpu.as_ref()?.world.world();
		let transform = world.get::<Transform>(entity)?.clone();
		Some((
			entity,
			gizmo::Target {
				transform,
				middle: middle_of(world, entity).unwrap_or_default(),
			},
		))
	}

	/// The gizmo of the selection for this frame.
	fn gizmo_lines(&self, cx: &App) -> GizmoLines {
		let mut lines = GizmoLines::default();
		if let (Some(view), Some((_, target))) = (self.view(), self.target(cx)) {
			let hot = match &self.drag {
				Some((_, drag)) => Some(drag.handle),
				None => self
					.cursor
					.and_then(|cursor| gizmo::hit(&view, &target, self.mode, cursor)),
			};
			gizmo::draw(&mut lines, &view, &target, self.mode, hot);
		}
		lines
	}

	/// Grabs the gizmo handle under `cursor`, if there is one.
	fn begin_drag(&mut self, cursor: DVec2, cx: &App) -> bool {
		let (Some(view), Some((entity, target))) = (self.view(), self.target(cx)) else {
			return false;
		};
		let Some(handle) = gizmo::hit(&view, &target, self.mode, cursor) else {
			return false;
		};
		self.drag = gizmo::Drag::begin(&view, &target, handle, cursor).map(|drag| (entity, drag));
		self.drag.is_some()
	}

	/// W, E and R pick the gizmo, as in Unity, unless the camera is flying.
	fn switch_mode(&mut self, key: ZKeyCode) {
		let Some(gpu) = &self.gpu else { return };
		if gpu.world.input().is_mouse_pressed(ZMouseButton::Right) {
			return;
		}
		match key {
			ZKeyCode::W => self.mode = gizmo::Mode::Move,
			ZKeyCode::E => self.mode = gizmo::Mode::Rotate,
			ZKeyCode::R => self.mode = gizmo::Mode::Scale,
			ZKeyCode::T => self.mode = gizmo::Mode::All,
			_ => {}
		}
	}

	/// Moves the dragged handle to `cursor`.
	fn update_drag(&mut self, cursor: DVec2) {
		let Some(view) = self.view() else { return };
		let Some((entity, drag)) = &mut self.drag else { return };
		let Some(transform) = drag.update(&view, cursor) else {
			return;
		};
		if let Some(gpu) = &mut self.gpu
			&& let Some(mut current) = gpu.world.world_mut().get_mut::<Transform>(*entity)
		{
			*current = transform;
		}
	}

	/// Lets go of the handle: the whole drag becomes one undo step.
	fn end_drag(&mut self, cx: &mut Context<Self>) {
		let Some((entity, drag)) = self.drag.take() else { return };
		let Some(gpu) = &self.gpu else { return };
		let Some(to) = gpu.world.world().get::<Transform>(entity).cloned() else {
			return;
		};
		if to != drag.start.transform {
			let viewport = cx.entity();
			undo::record(
				Box::new(SetTransform {
					viewport,
					entity,
					from: drag.start.transform,
					to,
				}),
				cx,
			);
		}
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
		let gizmo_lines = self.gizmo_lines(cx);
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
		*ecs.resource_mut::<GizmoLines>() = gizmo_lines;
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
			.relative()
			.size_full()
			.track_focus(&self.focus)
			.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
				// A held key repeats; the input needs only the first press.
				if !event.is_held
					&& let Some(key) = input::key(&event.keystroke)
				{
					this.switch_mode(key);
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
						// Knows about whatever lies above the viewport.
						window.insert_hitbox(bounds, HitboxBehavior::Normal)
					},
					move |bounds, hitbox, window, _| {
						listen(bounds, &hitbox, &this, &focus, window);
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
			.child(mode_bar::mode_bar(self.mode, cx))
	}
}

/// The middle of the entity's model, in the space of the model.
fn middle_of(world: &bevy_ecs::world::World, entity: EcsEntity) -> Option<DVec3> {
	let meshes = world.get_resource::<ExtractedMeshes>()?;
	let mesh = meshes.0.iter().find(|mesh| mesh.entity == entity)?;
	let (min, max) = world.get_resource::<GpuCache>()?.mesh(mesh.mesh)?.bounds;
	Some((Vec3::from(min) + Vec3::from(max)).as_dvec3() * 0.5)
}

/// Mouse events for the viewport. They are taken from the whole window, so a
/// drag that leaves the panel keeps turning the camera; presses and the wheel
/// count only inside the panel.
fn listen(
	bounds: Bounds<Pixels>,
	hitbox: &Hitbox,
	viewport: &Entity<Viewport>,
	focus: &FocusHandle,
	window: &mut Window,
) {
	let scale = window.scale_factor();
	let (this, focus) = (viewport.clone(), focus.clone());
	let over = hitbox.clone();
	window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
		if phase != DispatchPhase::Bubble || !over.is_hovered(window) {
			return;
		}
		focus.focus(window, cx);
		let click = event.button == MouseButton::Left && !event.modifiers.alt;
		let local = local_pixel(event.position, bounds, scale);
		this.update(cx, |this, cx| {
			// A click on a gizmo handle drags it instead of picking.
			let grabbed = click && this.begin_drag(local, cx);
			this.press = (click && !grabbed).then_some(event.position);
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
		this.update(cx, |this, cx| {
			if event.button == MouseButton::Left {
				this.end_drag(cx);
			}
			if event.button == MouseButton::Left
				&& let Some(start) = this.press.take()
				&& (event.position - start).magnitude() < 4.0
			{
				let local = event.position - bounds.origin;
				#[allow(clippy::cast_sign_loss)]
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
			let local = local_pixel(event.position, bounds, scale);
			let inside = bounds.contains(&event.position);
			this.update(cx, |this, _| {
				this.cursor = inside.then_some(local);
				if this.drag.is_some() {
					this.update_drag(local);
				}
				this.send(InputEvent::MouseMoved(position));
			});
		}
	});
	let this = viewport.clone();
	let over = hitbox.clone();
	window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
		if phase == DispatchPhase::Bubble && over.should_handle_scroll(window) {
			this.update(cx, |this, _| this.send(InputEvent::Scroll(input::scroll(event))));
		}
	});
}

/// A position in the window as device pixels from the corner of the panel.
fn local_pixel(position: Point<Pixels>, bounds: Bounds<Pixels>, scale: f32) -> DVec2 {
	let local = position - bounds.origin;
	DVec2::new(
		f64::from(f32::from(local.x) * scale),
		f64::from(f32::from(local.y) * scale),
	)
}

/// A change of an entity's transform, as one undo step.
struct SetTransform {
	viewport: Entity<Viewport>,
	entity: EcsEntity,
	from: Transform,
	to: Transform,
}

impl SetTransform {
	fn set(&self, transform: &Transform, cx: &mut App) {
		let (entity, transform) = (self.entity, transform.clone());
		self.viewport.update(cx, |viewport, _| {
			if let Some(world) = viewport.world_mut()
				&& let Some(mut current) = world.world_mut().get_mut::<Transform>(entity)
			{
				*current = transform;
			}
		});
	}
}

impl Command for SetTransform {
	fn name(&self) -> String {
		"Transform".to_string()
	}

	fn apply(&mut self, cx: &mut App) {
		self.set(&self.to, cx);
	}

	fn revert(&mut self, cx: &mut App) {
		self.set(&self.from, cx);
	}
}
