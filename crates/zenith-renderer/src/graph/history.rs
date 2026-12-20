//! Textures that live from one frame to the next, per view: a pair that swaps
//! every frame, so a pass reads what it wrote the frame before (temporal
//! anti-aliasing, automatic exposure, temporal ambient occlusion).

use std::collections::HashMap;

use super::{exec::ViewKey, pool::TextureKey};

/// The two textures of one output of one view.
#[derive(Default)]
pub struct HistoryPair {
	textures: Vec<wgpu::TextureView>,
	format: Option<wgpu::TextureFormat>,
	size: (u32, u32),
	/// The one that is written this frame.
	flip: bool,
	/// The other one holds the last frame.
	has_last: bool,
	used: u64,
}

impl HistoryPair {
	/// The texture to write this frame and the one of the last frame, if there
	/// is one: the first frame has none, and neither has a frame after the
	/// size or the format changed (the textures are made again).
	pub fn next(
		&mut self,
		device: &wgpu::Device,
		format: wgpu::TextureFormat,
		size: (u32, u32),
		frame: u64,
	) -> (wgpu::TextureView, Option<wgpu::TextureView>) {
		if self.format != Some(format) || self.size != size || self.textures.len() != 2 {
			self.textures = (0..2)
				.map(|_| {
					device
						.create_texture(&wgpu::TextureDescriptor {
							label: Some("Zenith History Texture"),
							size: wgpu::Extent3d {
								width: size.0.max(1),
								height: size.1.max(1),
								depth_or_array_layers: 1,
							},
							mip_level_count: 1,
							sample_count: 1,
							dimension: wgpu::TextureDimension::D2,
							format,
							usage: TextureKey::USAGE,
							view_formats: &[],
						})
						.create_view(&wgpu::TextureViewDescriptor::default())
				})
				.collect();
			self.format = Some(format);
			self.size = size;
			self.has_last = false;
			self.flip = false;
		}
		self.used = frame;
		let (write, last) = (usize::from(self.flip), usize::from(!self.flip));
		let result = (
			self.textures[write].clone(),
			self.has_last.then(|| self.textures[last].clone()),
		);
		self.flip = !self.flip;
		self.has_last = true;
		result
	}
}

/// The history textures of a graph, by view and resource.
pub type HistoryStore = HashMap<(ViewKey, usize), HistoryPair>;

/// Forgets what was not used for a few frames (a camera that is gone).
pub fn prune(store: &mut HistoryStore, frame: u64) {
	store.retain(|_, pair| frame.saturating_sub(pair.used) <= 3);
}
