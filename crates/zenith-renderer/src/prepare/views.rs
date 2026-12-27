//! `prepare_views`: the matrices and the uniform buffer of every view.
//!
//! The position of a view is a `DVec3`; the GPU never sees it. Everything is
//! drawn relative to the camera ([`InstanceData`](super::InstanceData) holds
//! the model matrix relative to it), so the view matrix has no translation.
//!
//! Each view has a buffer of its own: `queue.write_buffer` takes effect before
//! any command of the frame runs, so one buffer for all the views would give
//! every one of them the data of the last.

use std::{collections::HashMap, mem};

use bevy_ecs::{
	resource::Resource,
	system::{Res, ResMut},
};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Quat};

use crate::{
	extract::{ExtractedView, ExtractedViews, ViewTarget},
	graph::{ViewKey, viewport_pixels},
	renderer::Renderer,
	targets::RenderTargets,
};

/// A view as the shaders read it (the `camera` slot of the graph).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct CameraUniform {
	/// World (relative to the camera) to view space.
	pub view: [[f32; 4]; 4],
	pub proj: [[f32; 4]; 4],
	pub view_proj: [[f32; 4]; 4],
	pub inv_view_proj: [[f32; 4]; 4],
	/// The size of the viewport in pixels, then near and far.
	pub viewport: [f32; 4],
	/// The matrix of the last frame of this view: world (relative to the camera
	/// of the last frame) to clip space. The same as `view_proj` for a view
	/// that is new.
	pub prev_view_proj: [[f32; 4]; 4],
	/// How far the picture is moved by the jitter of temporal anti-aliasing, in
	/// clip space: x and y of this frame, z and w of the last. Zero when there
	/// is no jitter. `view_proj` already has it; `prev_view_proj` and
	/// `inv_view_proj` do not.
	pub jitter: [f32; 4],
	/// The place of the camera in the world, less whole kilometers of 1024
	/// meters ([`ORIGIN_STEP`]): for patterns that lie still in the world. The
	/// last is what is added to the level a texture is read at: under 0 while
	/// the picture is scaled up from fewer pixels (`zenith.upscale`).
	pub origin: [f32; 4],
}

/// The place of the camera is counted in the shaders from a corner of
/// a grid of this many meters.
pub const ORIGIN_STEP: f64 = 1024.0;

impl CameraUniform {
	/// The uniform with the picture moved by `jitter` (clip space, x and y)
	/// after `last_jitter`.
	#[must_use]
	pub fn jittered(&self, jitter: [f32; 2], last_jitter: [f32; 2]) -> Self {
		let moved = Mat4::from_translation(glam::Vec3::new(jitter[0], jitter[1], 0.0))
			* Mat4::from_cols_array_2d(&self.view_proj);
		Self {
			view_proj: moved.to_cols_array_2d(),
			jitter: [jitter[0], jitter[1], last_jitter[0], last_jitter[1]],
			..*self
		}
	}

	/// The uniform with `bias` added to the level the textures are read at.
	#[must_use]
	pub const fn with_texture_bias(mut self, bias: f32) -> Self {
		self.origin[3] = bias;
		self
	}
}

/// A view of the frame, ready.
pub struct PreparedView {
	pub key: ViewKey,
	pub position: DVec3,
	/// Where the camera was the frame before.
	pub prev_position: DVec3,
	pub rotation: Quat,
	/// The size of the viewport in pixels.
	pub size: (u32, u32),
	pub uniform: CameraUniform,
	pub buffer: wgpu::Buffer,
}

/// The views of the frame, by key.
#[derive(Resource, Default)]
pub struct PreparedViews {
	views: HashMap<ViewKey, PreparedView>,
}

impl PreparedViews {
	pub fn get(&self, key: ViewKey) -> Option<&PreparedView> {
		self.views.get(&key)
	}

	pub fn len(&self) -> usize {
		self.views.len()
	}

	pub fn is_empty(&self) -> bool {
		self.views.is_empty()
	}
}

/// The size of what `target` draws into, if it exists and has one.
pub fn target_size(target: ViewTarget, renderer: &Renderer, targets: Option<&RenderTargets>) -> Option<(u32, u32)> {
	match target {
		ViewTarget::Window => renderer.surface_size(),
		ViewTarget::Target(_) | ViewTarget::Texture { .. } => targets?.resolve(target).map(|target| target.size),
	}
}

/// The uniform of `view` for a viewport of `size` pixels.
pub fn camera_uniform(view: &ExtractedView, size: (u32, u32), prev_view_proj: Option<Mat4>) -> CameraUniform {
	let view_matrix = Mat4::from_quat(view.rotation.inverse());
	let proj = view.projection.reversed_matrix(size);
	let view_proj = proj * view_matrix;
	let origin = view.position.to_array().map(|at| at.rem_euclid(ORIGIN_STEP) as f32);
	CameraUniform {
		origin: [origin[0], origin[1], origin[2], 0.0],
		view: view_matrix.to_cols_array_2d(),
		proj: proj.to_cols_array_2d(),
		view_proj: view_proj.to_cols_array_2d(),
		inv_view_proj: view_proj.inverse().to_cols_array_2d(),
		prev_view_proj: prev_view_proj.unwrap_or(view_proj).to_cols_array_2d(),
		jitter: [0.0; 4],
		viewport: [
			size.0 as f32,
			size.1 as f32,
			view.projection.near(),
			view.projection.far(),
		],
	}
}

/// Makes a [`PreparedView`] of every extracted view that has a place to draw
/// into. The buffer of a view lives on from frame to frame.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn prepare_views(
	extracted: Res<ExtractedViews>,
	renderer: Res<Renderer>,
	targets: Option<Res<RenderTargets>>,
	mut prepared: ResMut<PreparedViews>,
) {
	let mut old = mem::take(&mut prepared.views);
	for view in &extracted.0 {
		let Some(target_size) = target_size(view.target, &renderer, targets.as_deref()) else {
			continue;
		};
		let [_, _, width, height] = viewport_pixels(target_size, view.viewport);
		let key = view.key();
		let last = old.remove(&key);
		let (prev_position, prev_view_proj) = last.as_ref().map_or((view.position, None), |last| {
			(last.position, Some(Mat4::from_cols_array_2d(&last.uniform.view_proj)))
		});
		let uniform = camera_uniform(view, (width, height), prev_view_proj);
		let buffer = last.map_or_else(
			|| {
				renderer.device().create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Camera"),
					size: size_of::<CameraUniform>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			},
			|view| view.buffer,
		);
		renderer.queue().write_buffer(&buffer, 0, bytemuck::bytes_of(&uniform));
		prepared.views.insert(
			key,
			PreparedView {
				key,
				position: view.position,
				prev_position,
				rotation: view.rotation,
				size: (width, height),
				uniform,
				buffer,
			},
		);
	}
}
