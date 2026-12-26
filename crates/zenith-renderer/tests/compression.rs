//! Compressed textures: what the GPU makes of the blocks is compared with the
//! picture they were made from. The GPU that unpacks them is the judge, so a
//! wrong bit in a block is a wrong picture here.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)] // tests may panic
#![allow(
	clippy::cast_possible_truncation,
	clippy::cast_precision_loss,
	clippy::cast_sign_loss,
	clippy::suboptimal_flops
)] // small numbers of pixels

mod common;

use std::time::Instant;

use zenith_filesystem::Project;
use zenith_renderer::{
	assets::{
		AssetKind, AssetRegistry,
		import::image::{Filter, ImageData, Pixels, TextureImport, TextureUsage},
		load,
	},
	cache::{CacheSettings, GpuCache, GpuTexture, compress},
	wgpu,
};

const HOUSE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Sandbox/House");

/// A cache on a device that reads compressed textures. `None`: there is none,
/// and there is nothing to test.
fn cache() -> Option<GpuCache> {
	let (device, queue) = common::device()?;
	compress::is_supported(&device).then(|| GpuCache::new(&device, &queue, CacheSettings::default()))
}

fn upload(cache: &mut GpuCache, image: &ImageData, settings: &TextureImport) -> GpuTexture {
	let (device, queue) = (cache.device().clone(), cache.queue().clone());
	GpuTexture::upload(&device, &queue, cache.pipelines_mut(), "test", image, settings).expect("upload the texture")
}

/// A picture of 8 bits a channel from what `color` says of each pixel.
fn picture(size: u32, usage: TextureUsage, color: impl Fn(u32, u32) -> [u8; 4]) -> ImageData {
	let pixels = (0..size * size).flat_map(|i| color(i % size, i / size)).collect();
	ImageData {
		width: size,
		height: size,
		usage,
		pixels: Pixels::Rgba8(pixels),
	}
}

/// The numbers a shader reads from `level`, as they are stored (not made
/// linear).
fn unpacked(cache: &GpuCache, texture: &wgpu::Texture, level: u32) -> Vec<[f32; 4]> {
	const SHADER: &str = "
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
	let size = textureDimensions(source);
	if (all(id.xy < size)) {
		output[id.y * size.x + id.x] = textureLoad(source, id.xy, 0);
	}
}
";
	let (device, queue) = (cache.device(), cache.queue());
	let (width, height) = ((texture.width() >> level).max(1), (texture.height() >> level).max(1));
	let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
		label: Some("unpack"),
		source: wgpu::ShaderSource::Wgsl(SHADER.into()),
	});
	let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
		label: Some("unpack"),
		layout: None,
		module: &module,
		entry_point: Some("main"),
		compilation_options: wgpu::PipelineCompilationOptions::default(),
		cache: None,
	});
	let size = u64::from(width) * u64::from(height) * 16;
	let buffer = |usage| {
		device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("unpacked"),
			size,
			usage,
			mapped_at_creation: false,
		})
	};
	let output = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
	let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
	let view = texture.create_view(&wgpu::TextureViewDescriptor {
		format: Some(texture.format().remove_srgb_suffix()),
		base_mip_level: level,
		mip_level_count: Some(1),
		..Default::default()
	});
	let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
		label: Some("unpack"),
		layout: &pipeline.get_bind_group_layout(0),
		entries: &[
			wgpu::BindGroupEntry {
				binding: 0,
				resource: wgpu::BindingResource::TextureView(&view),
			},
			wgpu::BindGroupEntry {
				binding: 1,
				resource: output.as_entire_binding(),
			},
		],
	});
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
	{
		let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
		pass.set_pipeline(&pipeline);
		pass.set_bind_group(0, &group, &[]);
		pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
	}
	encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
	queue.submit([encoder.finish()]);
	read.map_async(wgpu::MapMode::Read, .., |result| result.expect("map the buffer"));
	device
		.poll(wgpu::PollType::wait_indefinitely())
		.expect("wait for the GPU");
	let bytes = read.get_mapped_range(..).expect("read the buffer");
	bytes
		.as_chunks::<4>()
		.0
		.iter()
		.map(|&number| f32::from_le_bytes(number))
		.collect::<Vec<_>>()
		.as_chunks::<4>()
		.0
		.to_vec()
}

/// How far the channels of `made` are from those of `wanted`, of 255: the root
/// of the mean square, and the most.
fn error(made: &[[f32; 4]], wanted: &[u8], channels: usize) -> (f32, f32) {
	let mut sum = 0.0;
	let mut most = 0.0_f32;
	let wanted = wanted.as_chunks::<4>().0;
	assert_eq!(made.len(), wanted.len(), "a color for each pixel");
	for (made, wanted) in made.iter().zip(wanted) {
		for channel in 0..channels {
			let off = (made[channel] * 255.0 - f32::from(wanted[channel])).abs();
			sum += f64::from(off * off);
			most = most.max(off);
		}
	}
	let count = (made.len() * channels) as f64;
	((sum / count).sqrt() as f32, most)
}

fn bytes_of(image: &ImageData) -> &[u8] {
	match &image.pixels {
		Pixels::Rgba8(bytes) => bytes,
		Pixels::Rgba32Float(_) => panic!("8-bit pixels were expected"),
	}
}

fn settings(usage: TextureUsage) -> TextureImport {
	TextureImport::for_usage(usage, "png")
}

#[test]
fn each_kind_of_texture_has_its_format_and_takes_a_quarter() {
	let Some(mut cache) = cache() else {
		return;
	};
	for (usage, format) in [
		(TextureUsage::Color, wgpu::TextureFormat::Bc7RgbaUnormSrgb),
		(TextureUsage::Data, wgpu::TextureFormat::Bc7RgbaUnorm),
		(TextureUsage::Normal, wgpu::TextureFormat::Bc5RgUnorm),
	] {
		let image = picture(256, usage, |x, y| [x as u8, y as u8, 128, 255]);
		let small = upload(&mut cache, &image, &settings(usage));
		assert_eq!(small.texture.format(), format);
		assert_eq!(small.texture.mip_level_count(), 9, "down to one pixel");
		let whole = upload(
			&mut cache,
			&image,
			&TextureImport {
				compress: false,
				..settings(usage)
			},
		);
		assert!(!whole.texture.format().is_compressed(), "it was told not to");
		let share = small.bytes() as f64 / whole.bytes() as f64;
		assert!((0.25..0.2502).contains(&share), "{share} of the memory");
	}
	let sharp = TextureImport {
		filter: Filter::Nearest,
		..settings(TextureUsage::Color)
	};
	let image = picture(256, TextureUsage::Color, |x, _| [x as u8; 4]);
	assert!(!upload(&mut cache, &image, &sharp).texture.format().is_compressed());
}

/// The same table as in the shader, written the way the format is described.
const CUTS: [&str; 32] = [
	"0011001100110011",
	"0001000100010001",
	"0111011101110111",
	"0001001100110111",
	"0000000100010011",
	"0011011101111111",
	"0001001101111111",
	"0000000100110111",
	"0000000000010011",
	"0011011111111111",
	"0000000101111111",
	"0000000000010111",
	"0001011111111111",
	"0000000011111111",
	"0000111111111111",
	"0000000000001111",
	"0000100011101111",
	"0111000100000000",
	"0000000010001110",
	"0111001100010000",
	"0011000100000000",
	"0000100011001110",
	"0000000010001100",
	"0111001100110001",
	"0011000100010000",
	"0000100010001100",
	"0110011001100110",
	"0011011001101100",
	"0001011111101000",
	"0000111111110000",
	"0111000110001110",
	"0011100110011100",
];

/// Every way a block is cut in two, with a color of its own on each side:
/// neither a wrong table nor a wrong bit goes unseen.
#[test]
fn a_block_of_two_colors_ramps_keeps_them_in_every_cut() {
	let Some(mut cache) = cache() else {
		return;
	};
	let image = picture(128, TextureUsage::Data, |x, y| {
		let cut = CUTS[((y / 4 * 32 + x / 4) % 32) as usize].as_bytes();
		let ramp = ((x % 4 + y % 4) * 12) as u8;
		if cut[(y % 4 * 4 + x % 4) as usize] == b'1' {
			[200, 30 + ramp, 20, 255]
		} else {
			[10, 20, 180 - ramp, 255]
		}
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Data));
	assert_eq!(texture.texture.format(), wgpu::TextureFormat::Bc7RgbaUnorm);
	let made = unpacked(&cache, &texture.texture, 0);
	let (mean, most) = error(&made, bytes_of(&image), 4);
	eprintln!("two ramps a block: off by {mean:.2} of 255, at most {most:.1}");
	assert!(most <= 8.0, "a pixel is off by {most} of 255");
	assert!(mean < 2.0, "{mean}");
}

#[test]
fn a_smooth_wall_has_no_blocks_and_alpha_is_kept() {
	let Some(mut cache) = cache() else {
		return;
	};
	// A slow change of brightness and color, as a painted wall has.
	let image = picture(256, TextureUsage::Color, |x, y| {
		[
			(120 + x / 16) as u8,
			(110 + y / 16) as u8,
			(100 + (x + y) / 32) as u8,
			255,
		]
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Color));
	let made = unpacked(&cache, &texture.texture, 0);
	let (mean, most) = error(&made, bytes_of(&image), 4);
	eprintln!("a smooth wall: off by {mean:.2} of 255, at most {most:.1}");
	assert!(most <= 1.01, "a step more than the picture has: {most}");
	assert!(made.iter().all(|pixel| pixel[3] >= 1.0), "opaque to the last bit");

	// A hole with a soft edge.
	let image = picture(128, TextureUsage::Color, |x, y| {
		let far = f32::hypot(x as f32 - 64.0, y as f32 - 64.0);
		[60, 140, 50, ((far - 30.0) * 16.0).clamp(0.0, 255.0) as u8]
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Color));
	let made = unpacked(&cache, &texture.texture, 0);
	let (mean, most) = error(&made, bytes_of(&image), 4);
	eprintln!("a hole: off by {mean:.2} of 255, at most {most:.1}");
	assert!(most <= 12.0, "{most}");
}

/// More blocks than one piece of work has, and rows that do not fill the 256
/// bytes of a copy.
#[test]
fn a_large_texture_is_put_together_from_its_pieces() {
	let Some(mut cache) = cache() else {
		return;
	};
	let image = picture(2052, TextureUsage::Data, |x, y| {
		[(x / 9) as u8, (y / 9) as u8, ((x + y) / 18) as u8, 255]
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Data));
	let made = unpacked(&cache, &texture.texture, 0);
	let (_, most) = error(&made, bytes_of(&image), 4);
	assert!(most <= 2.01, "a piece is in the wrong place: {most}");
}

#[test]
fn a_normal_map_keeps_red_and_green() {
	let Some(mut cache) = cache() else {
		return;
	};
	let image = picture(128, TextureUsage::Normal, |x, y| {
		let slope = [(x as f32 * 0.35).sin() * 0.6, (y as f32 * 0.5).cos() * 0.6];
		let long = (slope[0] * slope[0] + slope[1] * slope[1] + 1.0).sqrt();
		let byte = |n: f32| ((n / long * 0.5 + 0.5) * 255.0).round() as u8;
		[byte(slope[0]), byte(slope[1]), byte(1.0), 255]
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Normal));
	let made = unpacked(&cache, &texture.texture, 0);
	let (mean, most) = error(&made, bytes_of(&image), 2);
	eprintln!("a normal map: off by {mean:.2} of 255, at most {most:.1}");
	assert!(mean < 2.5, "{mean}");
	assert!(most <= 8.0, "{most}");
}

const SIZE: u32 = 256;

/// Light from a thousandth to sixty thousand: the error is a share of the
/// light.
#[test]
fn a_sky_keeps_its_light_from_the_dark_to_the_sun() {
	let Some(mut cache) = cache() else {
		return;
	};
	let light = |x: u32, y: u32| -> [f32; 3] {
		if y < 128 {
			// A smooth sky.
			let up = y as f32 / 128.0;
			[0.2 + 0.3 * up, 0.4 + 0.3 * up, 0.9 + 0.2 * up + x as f32 * 0.0005]
		} else {
			// Sixteen steps of brightness, from the dark to the sun.
			let step = (x / 16) as f32;
			let base = 0.001 * 3.2_f32.powf(step);
			[base, base * 0.8, base * (0.5 + (y - 128) as f32 / 512.0)]
		}
	};
	let mut pixels = Vec::new();
	for i in 0..SIZE * SIZE {
		let [r, g, b] = light(i % SIZE, i / SIZE);
		pixels.extend([r, g, b, 1.0]);
	}
	let image = ImageData {
		width: SIZE,
		height: SIZE,
		usage: TextureUsage::Hdr,
		pixels: Pixels::Rgba32Float(pixels),
	};
	let texture = upload(&mut cache, &image, &TextureImport::for_usage(TextureUsage::Hdr, "hdr"));
	assert_eq!(texture.texture.format(), wgpu::TextureFormat::Bc6hRgbUfloat);
	assert_eq!(texture.bytes(), u64::from(SIZE * SIZE), "an eighth");
	let made = unpacked(&cache, &texture.texture, 0);
	let (mut smooth, mut other) = (0.0_f32, 0.0_f32);
	for (i, made) in (0..).zip(&made) {
		let wanted = light(i % SIZE, i / SIZE);
		for channel in 0..3 {
			let share = (made[channel] / wanted[channel] - 1.0).abs();
			if i / SIZE < 128 {
				smooth = smooth.max(share);
			} else {
				other = other.max(share);
			}
		}
	}
	eprintln!("light: the smooth sky is off by {smooth:.4} of it, the rest by {other:.4}");
	// The ends of a block have 12 bits here: half a step of them is 0.4
	// percent.
	assert!(smooth < 0.007, "steps would be seen in the sky: {smooth}");
	assert!(other < 0.06, "{other}");
}

#[test]
fn the_small_levels_are_the_picture_too() {
	let Some(mut cache) = cache() else {
		return;
	};
	let image = picture(64, TextureUsage::Data, |_, y| {
		if y < 32 { [200, 40, 40, 255] } else { [40, 40, 200, 255] }
	});
	let texture = upload(&mut cache, &image, &settings(TextureUsage::Data));
	assert_eq!(texture.texture.mip_level_count(), 7);
	for level in 0..6 {
		let made = unpacked(&cache, &texture.texture, level);
		let side = 64 >> level;
		assert_eq!(made.len(), side * side);
		let [first, last] = [made[0], made[made.len() - 1]];
		assert!((first[0] * 255.0 - 200.0).abs() < 4.0, "level {level}: {first:?}");
		assert!((last[2] * 255.0 - 200.0).abs() < 4.0, "level {level}: {last:?}");
	}
	let one = unpacked(&cache, &texture.texture, 6);
	assert!((one[0][0] * 255.0 - 120.0).abs() < 4.0, "half of each: {one:?}");
}

/// The setting of the renderer: the textures are let go and loaded again.
#[test]
fn the_compression_can_be_turned_off_and_on() {
	let Some(mut cache) = cache() else {
		return;
	};
	let project = Project::open(HOUSE).expect("open the house");
	let registry = AssetRegistry::scan(&project).expect("scan the assets");
	let (id, _) = registry
		.iter()
		.find(|(_, asset)| asset.path.to_string().contains("paper_nor_gl"))
		.expect("a normal map");
	let mut format = |on| {
		cache.set_compression(on);
		cache.request_texture(id);
		cache.load(&project, &registry, None);
		(cache.texture(id).expect("loaded").texture.format(), cache.memory())
	};
	let (small, small_bytes) = format(true);
	let (whole, whole_bytes) = format(false);
	assert_eq!(small, wgpu::TextureFormat::Bc5RgUnorm);
	assert_eq!(whole, wgpu::TextureFormat::Rgba8Unorm);
	assert_eq!(
		whole_bytes / small_bytes,
		3,
		"a little less than 4: the smallest levels"
	);
	assert_eq!(format(true), (small, small_bytes), "nothing is counted twice");
}

/// Measures every texture of the house. `HOUSE_TEXTURES=wall` takes only those
/// with the word in the name.
///
/// ```text
/// cargo test -p zenith-renderer --test compression -- --ignored --nocapture measure
/// ```
#[test]
#[ignore = "a measurement"]
fn measure_the_textures_of_the_house() {
	let Some(mut cache) = cache() else {
		return;
	};
	let project = Project::open(HOUSE).expect("open the house");
	let registry = AssetRegistry::scan(&project).expect("scan the assets");
	let only = std::env::var("HOUSE_TEXTURES").unwrap_or_default();
	for (id, asset) in registry.iter() {
		let name = asset.path.to_string();
		if asset.kind != AssetKind::Texture || !name.contains(&only) {
			continue;
		}
		let (image, settings) = load::texture(&project, &registry, id).expect("decode it");
		let Pixels::Rgba8(bytes) = &image.pixels else {
			continue;
		};
		let wait = |cache: &GpuCache| {
			cache
				.device()
				.poll(wgpu::PollType::wait_indefinitely())
				.expect("wait for the GPU");
		};
		let time = |cache: &mut GpuCache, compress| {
			let start = Instant::now();
			let texture = upload(
				cache,
				&image,
				&TextureImport {
					compress,
					..settings.clone()
				},
			);
			wait(cache);
			(texture, start.elapsed().as_secs_f32() * 1000.0)
		};
		let (_, plain_ms) = time(&mut cache, false);
		let (texture, ms) = time(&mut cache, true);
		let channels = if settings.usage == TextureUsage::Normal { 2 } else { 3 };
		let (mean, most) = error(&unpacked(&cache, &texture.texture, 0), bytes, channels);
		eprintln!(
			"{:5.1} dB, at most {most:3.0}, {:6.1} ms more, {}",
			20.0 * (255.0 / mean).log10(),
			ms - plain_ms,
			name.rsplit('/').next().unwrap_or_default(),
		);
	}
}
