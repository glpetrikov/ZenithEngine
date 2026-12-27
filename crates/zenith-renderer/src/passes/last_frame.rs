//! `zenith.last_frame`: the picture of the last frame.
//!
//! Some passes look at the picture before it is drawn: the light that near
//! things give each other (`zenith.bounced_light`). They read that of the last
//! frame. This node gives it, and `zenith.resolve`, linked to it too, puts the
//! new picture in when it is done.

use std::sync::{
	Arc,
	atomic::{AtomicBool, Ordering},
};

use zenith_error::ZResult;

use crate::{
	RenderSettings,
	graph::{ExecContext, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext, RenderPass, pass::data},
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The data `last_frame`.
#[derive(Clone, Debug)]
pub struct LastFrameData {
	/// As large as the picture, before the tone mapping. Black if there was no
	/// frame before.
	pub color: wgpu::TextureView,
	kept: Arc<AtomicBool>,
}

impl LastFrameData {
	/// Whether there was a frame before.
	pub fn is_kept(&self) -> bool {
		self.kept.load(Ordering::Acquire)
	}

	/// Records the copy of `picture`, for the next frame. One of another size
	/// is not kept.
	pub(super) fn keep(&self, encoder: &mut wgpu::CommandEncoder, picture: &wgpu::TextureView) {
		let (from, to) = (picture.texture(), self.color.texture());
		if from.size() == to.size() && from.format() == to.format() {
			encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), to.size());
			self.kept.store(true, Ordering::Release);
		}
	}
}

#[derive(Default)]
struct Kept(Option<LastFrameData>);

#[derive(Default)]
pub struct LastFrame;

impl RenderPass for LastFrame {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.last_frame", "Last Frame", PassCategory::Input)
			.output(OutputDesc::data("last_frame", data::LAST_FRAME))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		// The picture is kept as large as the scene is drawn.
		let size = ctx.view.size();
		let (width, height) = ctx
			.world
			.get_resource::<RenderSettings>()
			.map_or(size, |settings| settings.scene_size(size));
		let device = ctx.device;
		let kept = &mut ctx.view_state::<Kept>().0;
		let same = kept.as_ref().is_some_and(|kept| {
			let size = kept.color.texture().size();
			(size.width, size.height) == (width, height)
		});
		if !same {
			let texture = device.create_texture(&wgpu::TextureDescriptor {
				label: Some("Zenith Last Frame"),
				size: wgpu::Extent3d {
					width,
					height,
					depth_or_array_layers: 1,
				},
				mip_level_count: 1,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format: FORMAT,
				usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
				view_formats: &[],
			});
			*kept = Some(LastFrameData {
				color: texture.create_view(&wgpu::TextureViewDescriptor::default()),
				kept: Arc::default(),
			});
		}
		if let Some(kept) = kept.clone() {
			ctx.set_data("last_frame", kept);
		}
		PassAction::Run
	}

	fn exec(&self, _: &mut ExecContext<'_>) -> ZResult<()> {
		Ok(())
	}
}
