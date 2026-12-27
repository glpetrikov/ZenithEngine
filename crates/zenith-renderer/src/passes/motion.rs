//! `zenith.motion`: how the things one sees through moved.
//!
//! They write no depth and no velocity, as what is behind them is seen too. A
//! pass that goes on with the picture of the last frame would take that of the
//! wall for the pixel of the smoke in front of it, and the smoke would leave a
//! trail. This pass draws them into a picture of its own for `zenith.taa` and
//! `zenith.upscale`:
//!
//! - x and y: how far the pixel moved since the last frame, in 0..1 units of
//!   the picture, times how much it is covered;
//! - z: how much it changes by itself, whatever it covers (a flame), 0 to 1:
//!   that much of the last frame is forgotten;
//! - w: how much of the pixel is covered.
//!
//! What is laid over something else is mixed like a color that is multiplied by
//! its alpha, so what comes after (the particles) can draw into it too.

use zenith_error::{ZResult, ZenithError};

use super::{
	depth_prepass::{PrepassDraw, PrepassItems},
	inputs::{CameraData, MeshesData},
};
use crate::{
	cache::LayoutId,
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind, TextureDesc, pass::data,
	},
	prepare::CameraUniform,
	shaders,
};

/// The format of `motion`.
pub const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[derive(Default)]
pub struct Motion {
	layout: Option<LayoutId>,
	group: Option<wgpu::BindGroup>,
	items: PrepassItems,
}

impl RenderPass for Motion {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.motion", "Motion of the Transparent", PassCategory::Geometry)
			.input(InputDesc::read("meshes", SlotKind::data(data::MESHES)))
			// With one sample: `resolved_depth`.
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::create(
				"motion",
				SlotKind::Color,
				TextureDesc::view(MOTION_FORMAT),
			))
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::DEPTH_PREPASS).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DEPTH_PREPASS)));
		}
		self.layout = Some(ctx.cache.layout(&[
			wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: wgpu::BufferSize::new(size_of::<CameraUniform>() as u64),
				},
				count: None,
			},
			wgpu::BindGroupLayoutEntry {
				binding: 1,
				visibility: wgpu::ShaderStages::FRAGMENT,
				ty: wgpu::BindingType::Texture {
					sample_type: wgpu::TextureSampleType::Depth,
					view_dimension: wgpu::TextureViewDimension::D2,
					multisampled: false,
				},
				count: None,
			},
		]));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.items.clear();
		self.group = None;
		// Without a list the picture is still cleared.
		let (Some(meshes), Some(camera), Some(depth), Some(layout_id)) = (
			ctx.data::<MeshesData>("meshes").cloned(),
			ctx.data::<CameraData>("camera").cloned(),
			ctx.texture("depth").cloned(),
			self.layout,
		) else {
			return PassAction::Run;
		};
		let Some(layout) = ctx.cache.get_layout(layout_id).cloned() else {
			return PassAction::Run;
		};
		if ctx.texture_samples("depth") != Some(1) {
			return PassAction::Run;
		}
		self.items.prepare(
			ctx,
			&meshes,
			&PrepassDraw {
				layout: layout_id,
				entry: "fs_motion",
				targets: vec![Some(wgpu::ColorTargetState {
					format: MOTION_FORMAT,
					blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
					write_mask: wgpu::ColorWrites::ALL,
				})],
				depth_stencil: None,
				samples: 1,
				moves: true,
			},
		);
		if !self.items.is_empty() {
			self.group = Some(ctx.bind_group(
				&layout,
				&[
					wgpu::BindGroupEntry {
						binding: 0,
						resource: camera.buffer.as_entire_binding(),
					},
					wgpu::BindGroupEntry {
						binding: 1,
						resource: wgpu::BindingResource::TextureView(&depth),
					},
				],
			));
		}
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let meshes = ctx.data::<MeshesData>("meshes");
		let mut pass = ctx
			.begin_render_pass("motion", &[("motion", wgpu::Color::TRANSPARENT)], None)
			.ok_or_else(|| ZenithError::Other("motion: the texture is not bound".into()))?;
		if let (Some(group), Some(meshes)) = (&self.group, meshes) {
			pass.set_bind_group(0, group, &[]);
			self.items.draw(cache, &mut pass, meshes);
		}
		Ok(())
	}
}
