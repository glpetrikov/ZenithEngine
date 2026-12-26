//! Pictures to `ImageData`.

use serde::{Deserialize, Serialize};
use zenith_error::{ZResult, ZenithError};

/// What the pixels of a texture are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureUsage {
	/// Colors, stored in sRGB: the GPU makes them linear when it reads them.
	#[default]
	Color,
	/// Directions of a normal map, read as they are.
	Normal,
	/// Light brighter than white (an `.hdr` sky), as 32-bit floats.
	Hdr,
	/// Anything else that is read as it is (roughness, a mask).
	Data,
}

impl TextureUsage {
	/// A guess from the name of a file: `normal` in it, an `.hdr`, a word for
	/// one of the maps that are numbers (`wall_roughness.png`, `wall_ao.png`).
	pub fn guess(file_name: &str) -> Self {
		const NUMBERS: [&str; 13] = [
			"roughness",
			"rough",
			"metallic",
			"metalness",
			"occlusion",
			"ao",
			"orm",
			"arm",
			"height",
			"displacement",
			"disp",
			"bump",
			"mask",
		];
		let lower = file_name.to_ascii_lowercase();
		// The last word says it: `rough_wall_color` is a color.
		let stem = lower.rsplit_once('.').map_or(lower.as_str(), |(stem, _)| stem);
		let last = stem
			.split(|c: char| !c.is_ascii_alphabetic())
			.rfind(|word| word.len() > 1 && *word != "gl");
		let extension = std::path::Path::new(file_name)
			.extension()
			.and_then(|extension| extension.to_str())
			.unwrap_or_default();
		if extension.eq_ignore_ascii_case("hdr") {
			Self::Hdr
		} else if lower.contains("normal") {
			Self::Normal
		} else if last.is_some_and(|word| NUMBERS.contains(&word)) {
			Self::Data
		} else {
			Self::Color
		}
	}

	/// Are the pixels sRGB colors?
	pub const fn is_srgb(self) -> bool {
		matches!(self, Self::Color)
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
	#[default]
	Linear,
	Nearest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrap {
	#[default]
	Repeat,
	Clamp,
	Mirror,
}

/// The import settings of a texture, kept in its container.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureImport {
	/// The extension of the source (`png`, `jpg`, `hdr`, ...), for what reads
	/// it.
	pub source_format: String,
	pub usage: TextureUsage,
	pub mipmaps: bool,
	pub filter: Filter,
	pub wrap: Wrap,
	/// The green of a normal map points down the picture (as Direct3D has it):
	/// it is turned around when it is read. For [`TextureUsage::Normal`] only.
	pub flip_green: bool,
	/// It is kept compressed in the memory of the GPU, where it can be: a
	/// quarter of the size, and quicker to read. Off for what has to stay as it
	/// is to the last bit. (Textures with sharp pixels, small ones and tables
	/// of colors never are.)
	pub compress: bool,
}

impl Default for TextureImport {
	fn default() -> Self {
		Self::for_usage(TextureUsage::Color, "png")
	}
}

impl TextureImport {
	/// What suits a texture of `usage`: a sky is clamped and has no mipmaps
	/// of its own (the environment makes what it needs).
	pub fn for_usage(usage: TextureUsage, source_format: &str) -> Self {
		Self {
			source_format: source_format.to_ascii_lowercase(),
			usage,
			mipmaps: usage != TextureUsage::Hdr,
			filter: Filter::Linear,
			wrap: if usage == TextureUsage::Hdr {
				Wrap::Clamp
			} else {
				Wrap::Repeat
			},
			flip_green: false,
			compress: true,
		}
	}
}

/// The pixels of a texture, row by row from the top, four channels each.
#[derive(Clone, Debug, PartialEq)]
pub enum Pixels {
	Rgba8(Vec<u8>),
	Rgba32Float(Vec<f32>),
}

/// A decoded picture.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageData {
	pub width: u32,
	pub height: u32,
	pub usage: TextureUsage,
	pub pixels: Pixels,
}

/// Decodes the source of a texture.
///
/// # Errors
/// `ImageDecodeFailed` if it is not a picture `image` can read, `InvalidAsset`
/// for a picture of no size.
pub fn decode(source: &[u8], settings: &TextureImport) -> ZResult<ImageData> {
	let picture = image::load_from_memory(source).map_err(|e| ZenithError::ImageDecodeFailed(e.to_string()))?;
	let (width, height) = (picture.width(), picture.height());
	if width == 0 || height == 0 {
		return Err(ZenithError::InvalidAsset("the picture has no pixels".into()));
	}
	let pixels = if settings.usage == TextureUsage::Hdr {
		Pixels::Rgba32Float(picture.to_rgba32f().into_raw())
	} else {
		let mut pixels = picture.to_rgba8().into_raw();
		if settings.usage == TextureUsage::Normal && settings.flip_green {
			for [_, green, ..] in pixels.as_chunks_mut::<4>().0 {
				*green = 255 - *green;
			}
		}
		Pixels::Rgba8(pixels)
	};
	Ok(ImageData {
		width,
		height,
		usage: settings.usage,
		pixels,
	})
}

/// A channel of a picture (0 is red), for [`pack`].
#[derive(Clone, Copy, Debug)]
pub struct Channel<'a> {
	/// The picture, as its file has it.
	pub source: &'a [u8],
	pub channel: usize,
}

/// A picture (a `.png`) with a channel of its own from each of `channels`: red,
/// green and blue. One that is missing is white. Pictures of different sizes
/// are stretched to the largest.
///
/// # Errors
/// `ImageDecodeFailed` for a source that is not a picture, or if there is
/// nothing to pack.
pub fn pack(channels: [Option<Channel<'_>>; 3]) -> ZResult<Vec<u8>> {
	let failed = |e: image::ImageError| ZenithError::ImageDecodeFailed(e.to_string());
	let mut pictures = [None, None, None];
	for (picture, from) in pictures.iter_mut().zip(&channels) {
		if let Some(from) = from {
			let decoded = image::load_from_memory(from.source).map_err(failed)?.to_rgba8();
			*picture = Some((decoded, from.channel.min(3)));
		}
	}
	let sizes = || pictures.iter().flatten().map(|(picture, _)| picture.dimensions());
	let (Some(width), Some(height)) = (sizes().map(|size| size.0).max(), sizes().map(|size| size.1).max()) else {
		return Err(ZenithError::ImageDecodeFailed("no picture to pack".into()));
	};
	let mut packed = image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4]));
	for (to, picture) in pictures.into_iter().enumerate() {
		let Some((mut picture, from)) = picture else {
			continue;
		};
		if picture.dimensions() != (width, height) {
			picture = image::imageops::resize(&picture, width, height, image::imageops::FilterType::Triangle);
		}
		for (out, pixel) in packed.pixels_mut().zip(picture.pixels()) {
			out.0[to] = pixel.0[from];
		}
	}
	let mut bytes = Vec::new();
	packed
		.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
		.map_err(failed)?;
	Ok(bytes)
}

/// Can `source` be decoded? Cheaper than [`decode`]: only the header is read.
///
/// # Errors
/// `ImageDecodeFailed` if it is not a picture `image` can read.
pub fn check(source: &[u8]) -> ZResult<(u32, u32)> {
	image::ImageReader::new(std::io::Cursor::new(source))
		.with_guessed_format()
		.map_err(|e| ZenithError::ImageDecodeFailed(e.to_string()))?
		.into_dimensions()
		.map_err(|e| ZenithError::ImageDecodeFailed(e.to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	/// A PNG of `width` by `height` red pixels.
	pub fn png(width: u32, height: u32) -> Vec<u8> {
		let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
		let mut bytes = Vec::new();
		let written = picture.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png);
		assert!(written.is_ok(), "write the png: {written:?}");
		bytes
	}

	#[test]
	fn a_picture_is_decoded() -> ZResult<()> {
		let data = decode(&png(3, 2), &TextureImport::default())?;
		assert_eq!((data.width, data.height), (3, 2));
		assert_eq!(check(&png(3, 2))?, (3, 2));
		let Pixels::Rgba8(pixels) = data.pixels else {
			return Err(ZenithError::Other("8-bit pixels were expected".into()));
		};
		assert_eq!(pixels.len(), 3 * 2 * 4);
		assert_eq!(pixels.get(..4), Some([255, 0, 0, 255].as_slice()));
		Ok(())
	}

	#[test]
	fn an_hdr_texture_gets_floats() -> ZResult<()> {
		let data = decode(&png(1, 1), &TextureImport::for_usage(TextureUsage::Hdr, "png"))?;
		assert_eq!(data.pixels, Pixels::Rgba32Float(vec![1.0, 0.0, 0.0, 1.0]));
		Ok(())
	}

	#[test]
	fn what_is_not_a_picture_is_refused() {
		assert!(decode(b"not a picture", &TextureImport::default()).is_err());
		assert!(check(b"not a picture").is_err());
	}

	#[test]
	fn the_usage_is_guessed_from_the_name() {
		assert_eq!(TextureUsage::guess("cube-normal.png"), TextureUsage::Normal);
		assert_eq!(TextureUsage::guess("pure-sky.HDR"), TextureUsage::Hdr);
		assert_eq!(TextureUsage::guess("cube-diffuse.png"), TextureUsage::Color);
		assert_eq!(TextureUsage::guess("Wall_Roughness_2k.png"), TextureUsage::Data);
		assert_eq!(TextureUsage::guess("wall-ao.jpg"), TextureUsage::Data);
		assert_eq!(TextureUsage::guess("rough_wall_color.png"), TextureUsage::Color);
	}

	/// The first pixel of a picture of numbers.
	fn first(source: &[u8], settings: &TextureImport) -> ZResult<Vec<u8>> {
		let Pixels::Rgba8(pixels) = decode(source, settings)?.pixels else {
			return Err(ZenithError::Other("8-bit pixels were expected".into()));
		};
		Ok(pixels.into_iter().take(4).collect())
	}

	fn png_of(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
		let picture = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
		let mut bytes = Vec::new();
		let written = picture.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png);
		assert!(written.is_ok(), "write the png: {written:?}");
		bytes
	}

	#[test]
	fn three_pictures_become_one() -> ZResult<()> {
		let (small, large) = (png_of(1, 1, [10, 20, 30, 255]), png_of(4, 2, [40, 50, 60, 255]));
		let packed = pack([
			Some(Channel {
				source: &small,
				channel: 0,
			}),
			None,
			Some(Channel {
				source: &large,
				channel: 1,
			}),
		])?;
		assert_eq!(check(&packed)?, (4, 2), "as large as the largest");
		let data = TextureImport::for_usage(TextureUsage::Data, "png");
		assert_eq!(first(&packed, &data)?, [10, 255, 50, 255]);
		assert!(pack([None, None, None]).is_err());
		Ok(())
	}

	#[test]
	fn the_green_of_a_normal_map_is_turned_around_if_it_points_down() -> ZResult<()> {
		let source = png_of(1, 1, [128, 200, 240, 255]);
		let mut settings = TextureImport::for_usage(TextureUsage::Normal, "png");
		assert_eq!(first(&source, &settings)?, [128, 200, 240, 255]);
		settings.flip_green = true;
		assert_eq!(first(&source, &settings)?, [128, 55, 240, 255]);
		settings.usage = TextureUsage::Color;
		assert_eq!(
			first(&source, &settings)?,
			[128, 200, 240, 255],
			"a color is left alone"
		);
		Ok(())
	}
}
