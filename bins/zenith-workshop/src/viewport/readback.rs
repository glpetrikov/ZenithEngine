//! Copies the picture of the viewport from the GPU to an image GPUI can
//! show. A few buffers take turns, so the UI never waits for the GPU.

use std::sync::{
	Arc,
	atomic::{AtomicU8, Ordering},
};

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use zenith_renderer::wgpu;

const SLOTS: usize = 3;

const FREE: u8 = 0;
const PENDING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

/// A buffer the picture is copied into.
struct Slot {
	buffer: wgpu::Buffer,
	size: (u32, u32),
	/// Bytes per row in the buffer: rows are padded to 256 bytes.
	row: u32,
	state: Arc<AtomicU8>,
	/// When the copy was made, so the newest picture wins.
	frame: u64,
}

#[derive(Default)]
pub struct Readback {
	slots: Vec<Slot>,
	frame: u64,
	/// The frame of the picture shown last.
	shown: u64,
}
impl Readback {
	/// Copies `texture` into a free buffer and asks for it to be mapped.
	/// If every buffer is still busy, this frame is skipped.
	pub fn copy(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) {
		let size = (texture.width(), texture.height());
		let Some(index) = self.free_slot(device, size) else {
			return;
		};
		self.frame += 1;
		let slot = &mut self.slots[index];
		slot.frame = self.frame;
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("Viewport Readback"),
		});
		encoder.copy_texture_to_buffer(
			texture.as_image_copy(),
			wgpu::TexelCopyBufferInfo {
				buffer: &slot.buffer,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(slot.row),
					rows_per_image: Some(size.1),
				},
			},
			texture.size(),
		);
		queue.submit([encoder.finish()]);
		slot.state.store(PENDING, Ordering::Release);
		let state = slot.state.clone();
		slot.buffer.map_async(wgpu::MapMode::Read, .., move |result| {
			state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
		});
	}

	/// A free buffer that fits `size`, made or made again if needed.
	fn free_slot(&mut self, device: &wgpu::Device, size: (u32, u32)) -> Option<usize> {
		let free = self
			.slots
			.iter()
			.position(|slot| slot.state.load(Ordering::Acquire) == FREE);
		let Some(index) = free else {
			if self.slots.len() < SLOTS {
				self.slots.push(Slot::new(device, size));
				return Some(self.slots.len() - 1);
			}
			return None;
		};
		if self.slots[index].size != size {
			self.slots[index] = Slot::new(device, size);
		}
		Some(index)
	}
	/// Lets the GPU finish what it can without waiting, and returns the
	/// newest ready picture if it is newer than the one shown.
	pub fn take(&mut self, device: &wgpu::Device) -> Option<Arc<RenderImage>> {
		let _ = device.poll(wgpu::PollType::Poll);
		let mut ready = Vec::new();
		for (index, slot) in self.slots.iter().enumerate() {
			match slot.state.load(Ordering::Acquire) {
				READY => ready.push(index),
				FAILED => slot.state.store(FREE, Ordering::Release),
				_ => {}
			}
		}
		let newest = ready
			.iter()
			.copied()
			.max_by_key(|&index| self.slots[index].frame)
			.filter(|&index| self.slots[index].frame > self.shown);
		let image = newest.and_then(|index| {
			self.shown = self.slots[index].frame;
			self.slots[index].image()
		});
		for index in ready {
			let slot = &self.slots[index];
			slot.buffer.unmap();
			slot.state.store(FREE, Ordering::Release);
		}
		image
	}
}
impl Slot {
	fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
		let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
		let row = (size.0 * 4).div_ceil(align) * align;
		let buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("Viewport Readback"),
			size: u64::from(row) * u64::from(size.1),
			usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
			mapped_at_creation: false,
		});
		Self {
			buffer,
			size,
			row,
			state: Arc::new(AtomicU8::new(FREE)),
			frame: 0,
		}
	}

	/// The mapped picture as a GPUI image, without the row padding.
	/// `RgbaImage` is only a container here: the bytes are BGRA.
	fn image(&self) -> Option<Arc<RenderImage>> {
		let (width, height) = self.size;
		let mapped = self.buffer.get_mapped_range(..).ok()?;
		let tight = (width * 4) as usize;
		let mut pixels = Vec::with_capacity(tight * height as usize);
		for row in mapped.chunks_exact(self.row as usize) {
			pixels.extend_from_slice(&row[..tight]);
		}
		drop(mapped);
		let image = RgbaImage::from_raw(width, height, pixels)?;
		Some(Arc::new(RenderImage::new([Frame::new(image)])))
	}
}
