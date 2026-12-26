//! Textures in compressed blocks, made on the GPU when they are loaded.
//!
//! A block of 4 x 4 pixels takes 16 bytes: a quarter of 8 bits a channel, an
//! eighth of 16-bit floats. The GPU reads the blocks as they are, so they save
//! its memory and the time to read it.
//!
//! * Colors and maps of numbers are `BC7`.
//! * Normal maps are `BC5`: only red and green, each better than in `BC7`. A
//!   shader makes the third number out of the two.
//! * Light brighter than white is `BC6H`.
//!
//! The compressed copy is kept nowhere but on the GPU: an asset holds the
//! picture as it was imported, and a compute shader makes the blocks of a 2K
//! texture in milliseconds, with nothing to go stale on a disk.

use super::{
	pipelines::{ComputeKey, Pipelines},
	textures::inner_wgsl,
};
use crate::assets::import::image::{Filter, TextureImport, TextureUsage};

/// The bytes of a block, in all three formats.
const BLOCK: u64 = 16;
/// The blocks of one piece of work: a level of 2K. A larger one is done in more
/// pieces, so that no GPU is busy with one for so long that the system takes it
/// for hung.
const PIECE: u32 = 512 * 512;
/// A texture of fewer pixels stays as it is: there is nothing to save.
const SMALL: u32 = 64 * 64;

/// Can `device` read compressed textures?
pub fn is_supported(device: &wgpu::Device) -> bool {
	device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
}

/// What `texture` is compressed to, if it is.
pub fn format_for(
	device: &wgpu::Device,
	texture: &wgpu::Texture,
	settings: &TextureImport,
) -> Option<wgpu::TextureFormat> {
	let fits = settings.compress
		&& settings.filter == Filter::Linear
		&& worth_it(texture.width(), texture.height())
		&& is_supported(device);
	if !fits {
		return None;
	}
	match texture.format() {
		wgpu::TextureFormat::Rgba8Unorm if settings.usage == TextureUsage::Normal => {
			Some(wgpu::TextureFormat::Bc5RgUnorm)
		}
		wgpu::TextureFormat::Rgba8Unorm => Some(wgpu::TextureFormat::Bc7RgbaUnorm),
		wgpu::TextureFormat::Rgba8UnormSrgb => Some(wgpu::TextureFormat::Bc7RgbaUnormSrgb),
		wgpu::TextureFormat::Rgba16Float => Some(wgpu::TextureFormat::Bc6hRgbUfloat),
		_ => None,
	}
}

/// Can a texture of this size be compressed, and is it worth it? It has to be
/// made of whole blocks. A strip of `n` squares of `n` x `n` is a table of
/// colors for the grading: a small error there is one in the whole picture.
const fn worth_it(width: u32, height: u32) -> bool {
	let whole = width.is_multiple_of(4) && height.is_multiple_of(4);
	let table = height.saturating_mul(height) == width;
	whole && !table && width.saturating_mul(height) >= SMALL
}

/// What a compressed texture takes of the memory of the GPU.
pub fn bytes(texture: &wgpu::Texture) -> u64 {
	(0..texture.mip_level_count())
		.map(|level| {
			let (x, y) = blocks_of(texture, level);
			u64::from(x) * u64::from(y) * BLOCK
		})
		.sum()
}

/// How many blocks a level is wide and high.
fn blocks_of(texture: &wgpu::Texture, level: u32) -> (u32, u32) {
	let side = |pixels: u32| (pixels >> level).max(1).div_ceil(4);
	(side(texture.width()), side(texture.height()))
}

/// The WGSL of the shader, made once.
fn wgsl() -> Option<&'static str> {
	static WGSL: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
	WGSL.get_or_init(|| inner_wgsl(crate::shaders::COMPRESS, crate::shaders::COMPRESS_SOURCE))
		.as_deref()
}

const fn entry_of(format: wgpu::TextureFormat) -> &'static str {
	match format {
		wgpu::TextureFormat::Bc5RgUnorm => "bc5",
		wgpu::TextureFormat::Bc6hRgbUfloat => "bc6h",
		_ => "bc7",
	}
}

const LAYOUT: [wgpu::BindGroupLayoutEntry; 3] = [
	wgpu::BindGroupLayoutEntry {
		binding: 0,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Texture {
			sample_type: wgpu::TextureSampleType::Float { filterable: true },
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: false,
		},
		count: None,
	},
	wgpu::BindGroupLayoutEntry {
		binding: 1,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Storage { read_only: false },
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		count: None,
	},
	wgpu::BindGroupLayoutEntry {
		binding: 2,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: None,
		},
		count: None,
	},
];

/// Some rows of blocks of a level.
struct Job {
	level: u32,
	first: u32,
	blocks: (u32, u32),
	/// The blocks a row takes in the buffer: a copy wants rows of whole 256
	/// bytes.
	stride: u32,
}

fn jobs(texture: &wgpu::Texture) -> Vec<Job> {
	let mut jobs = Vec::new();
	for level in 0..texture.mip_level_count() {
		let (width, height) = blocks_of(texture, level);
		let stride = width.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT / 16);
		let rows = (PIECE / stride).max(1);
		let mut first = 0;
		while first < height {
			let count = rows.min(height - first);
			jobs.push(Job {
				level,
				first,
				blocks: (width, count),
				stride,
			});
			first += count;
		}
	}
	jobs
}

/// All the levels of `source` (one of the uncompressed formats of the cache) in
/// `format`. `None`: the shader of the engine cannot be made.
pub fn compress(
	device: &wgpu::Device,
	queue: &wgpu::Queue,
	pipelines: &mut Pipelines,
	label: &str,
	source: &wgpu::Texture,
	format: wgpu::TextureFormat,
) -> Option<wgpu::Texture> {
	let shader = pipelines.shader("zenith.compress", wgsl()?);
	let layout = pipelines.layout(&LAYOUT);
	let pipeline = pipelines.compute_pipeline(&ComputeKey {
		shader,
		entry: entry_of(format),
		layouts: vec![layout],
	});
	let (pipeline, layout) = (pipelines.get_compute_pipeline(pipeline)?, pipelines.get_layout(layout)?);

	let made = device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size: source.size(),
		mip_level_count: source.mip_level_count(),
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format,
		usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
		// A slot of a material says how it is read.
		view_formats: match format {
			wgpu::TextureFormat::Bc7RgbaUnormSrgb => &[wgpu::TextureFormat::Bc7RgbaUnorm],
			wgpu::TextureFormat::Bc7RgbaUnorm => &[wgpu::TextureFormat::Bc7RgbaUnormSrgb],
			_ => &[],
		},
	});
	let jobs = jobs(source);
	let largest = jobs.iter().map(|job| job.stride * job.blocks.1).max()?;
	let blocks = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("Zenith Compressed Blocks"),
		size: u64::from(largest) * BLOCK,
		usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
		mapped_at_creation: false,
	});

	let encoder = || {
		device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("Zenith Compress"),
		})
	};
	let mut commands = encoder();
	let mut waiting = 0;
	for job in &jobs {
		let size = job.stride * job.blocks.1;
		if waiting > 0 && waiting + size > PIECE {
			queue.submit([std::mem::replace(&mut commands, encoder()).finish()]);
			waiting = 0;
		}
		waiting += size;
		run(device, queue, &mut commands, pipeline, layout, source, &blocks, job);
		// The last levels are smaller than a block, but are copied as a whole
		// one.
		commands.copy_buffer_to_texture(
			wgpu::TexelCopyBufferInfo {
				buffer: &blocks,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(job.stride * 16),
					rows_per_image: None,
				},
			},
			wgpu::TexelCopyTextureInfo {
				texture: &made,
				mip_level: job.level,
				origin: wgpu::Origin3d {
					x: 0,
					y: job.first * 4,
					z: 0,
				},
				aspect: wgpu::TextureAspect::All,
			},
			wgpu::Extent3d {
				width: job.blocks.0 * 4,
				height: job.blocks.1 * 4,
				depth_or_array_layers: 1,
			},
		);
	}
	queue.submit([commands.finish()]);
	Some(made)
}

/// Makes the blocks of `job` in `blocks`.
#[allow(clippy::too_many_arguments)] // the parts of one dispatch
fn run(
	device: &wgpu::Device,
	queue: &wgpu::Queue,
	commands: &mut wgpu::CommandEncoder,
	pipeline: &wgpu::ComputePipeline,
	layout: &wgpu::BindGroupLayout,
	source: &wgpu::Texture,
	blocks: &wgpu::Buffer,
	job: &Job,
) {
	let numbers = [job.first, job.blocks.0, job.blocks.1, job.stride];
	let uniform = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("Zenith Compress Job"),
		size: size_of_val(&numbers) as u64,
		usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
		mapped_at_creation: false,
	});
	queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&numbers));
	// The numbers as they are stored: the eye sees the steps of sRGB as even
	// ones, so an error counts the same in the dark and in the light.
	let view = source.create_view(&wgpu::TextureViewDescriptor {
		format: Some(source.format().remove_srgb_suffix()),
		usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
		base_mip_level: job.level,
		mip_level_count: Some(1),
		..wgpu::TextureViewDescriptor::default()
	});
	let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
		label: Some("Zenith Compress"),
		layout,
		entries: &[
			wgpu::BindGroupEntry {
				binding: 0,
				resource: wgpu::BindingResource::TextureView(&view),
			},
			wgpu::BindGroupEntry {
				binding: 1,
				resource: blocks.as_entire_binding(),
			},
			wgpu::BindGroupEntry {
				binding: 2,
				resource: uniform.as_entire_binding(),
			},
		],
	});
	let mut pass = commands.begin_compute_pass(&wgpu::ComputePassDescriptor {
		label: Some("Zenith Compress"),
		timestamp_writes: None,
	});
	pass.set_pipeline(pipeline);
	pass.set_bind_group(0, &group, &[]);
	pass.dispatch_workgroups(job.blocks.0.div_ceil(8), job.blocks.1.div_ceil(8), 1);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_shader_compiles() {
		assert!(wgsl().is_some());
	}

	#[test]
	fn small_ones_odd_ones_and_tables_stay_as_they_are() {
		assert!(worth_it(2048, 2048));
		assert!(worth_it(128, 32));
		assert!(!worth_it(32, 32), "nothing to save");
		assert!(!worth_it(130, 128), "not whole blocks");
		assert!(!worth_it(1024, 32), "a table of 32 colors a side");
	}
}
