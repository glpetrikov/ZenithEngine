//! `zenith.pick`: reads the entity under the pixel the host asked about (see
//! [`crate::pick`]).
//!
//! It sits in the chain of the picture (`color` goes through untouched) and
//! reads `entity_id` after `zenith.resolve`. Without a request it does
//! nothing at all.

use zenith_error::ZResult;

use crate::{
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind,
	},
	pick::{PickInbox, PickRequest},
};

#[derive(Default)]
pub struct Pick {
	/// The texel to copy this frame and the buffer to copy it into.
	work: Option<((u32, u32), wgpu::Buffer)>,
}

impl RenderPass for Pick {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.pick", "Pick", PassCategory::Post)
			.input(InputDesc::read("entity_id", SlotKind::Color).optional())
			.input(InputDesc::write("color", SlotKind::Color))
			.output(OutputDesc::pass_through("color", SlotKind::Color, "color"))
	}

	fn init(&mut self, _: &mut InitContext<'_>) -> ZResult<()> {
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.work = None;
		let (Some(request), Some(inbox)) = (
			ctx.world
				.get_resource::<PickRequest>()
				.copied()
				.and_then(|request| request.0),
			ctx.world.get_resource::<PickInbox>().cloned(),
		) else {
			return PassAction::Run;
		};
		// Another view's question, or one that is still being answered.
		if ctx.view.key != crate::graph::ViewKey((1 << 63) | u64::from(request.host)) || inbox.busy() {
			return PassAction::Run;
		}
		let Some((tex_w, tex_h)) = ctx.texture_size("entity_id") else {
			return PassAction::Run;
		};
		// From the pixels of the target to the ones of the picture: the view
		// may be a part of the target, and the picture a scaled one.
		let [x, y, width, height] = ctx.view.viewport_pixels();
		let (px, py) = request.pixel;
		if px < x || py < y || px - x >= width || py - y >= height || width == 0 || height == 0 {
			inbox.answer_now(0);
			return PassAction::Run;
		}
		let scale = |local: u32, from: u32, to: u32| {
			u32::try_from(u64::from(local) * u64::from(to) / u64::from(from))
				.unwrap_or(0)
				.min(to - 1)
		};
		let texel = (scale(px - x, width, tex_w), scale(py - y, height, tex_h));
		if let Some(buffer) = inbox.buffer(ctx.device) {
			self.work = Some((texel, buffer));
		}
		PassAction::Run
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let Some(((x, y), buffer)) = &self.work else {
			return Ok(());
		};
		let Some(entity_id) = ctx.texture("entity_id") else {
			return Ok(());
		};
		let mut source = entity_id.texture().as_image_copy();
		source.origin = wgpu::Origin3d { x: *x, y: *y, z: 0 };
		ctx.encoder.copy_texture_to_buffer(
			source,
			wgpu::TexelCopyBufferInfo {
				buffer,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
					rows_per_image: Some(1),
				},
			},
			wgpu::Extent3d {
				width: 1,
				height: 1,
				depth_or_array_layers: 1,
			},
		);
		if let Some(inbox) = ctx.world.get_resource::<PickInbox>() {
			inbox.copy_recorded();
		}
		Ok(())
	}
}
