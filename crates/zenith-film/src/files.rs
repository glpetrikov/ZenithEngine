//! The frames as files.

use std::path::{Path, PathBuf};

use exr::prelude::{Blocks, Compression, Encoding, Image, LineOrder, SpecificChannels, Vec2, WritableImage};
use half::f16;
use zenith_error::{ZResult, ZenithError};

use crate::recorder::Frame;

/// What is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
	/// What is seen: 8 bits, with the tone mapping.
	#[default]
	Png,
	/// The light: half floats, linear, exposed but not tone mapped, so a lamp
	/// is brighter than 1. For grading.
	Exr,
	Both,
}

impl Format {
	/// Whether the frames need their light ([`Frame::light`]).
	pub const fn has_light(self) -> bool {
		!matches!(self, Self::Png)
	}

	const fn has_picture(self) -> bool {
		!matches!(self, Self::Exr)
	}
}

/// Writes frames into a folder: `<name>.0000.png`, `<name>.0001.png`, ...
#[derive(Clone, Debug)]
pub struct Files {
	folder: PathBuf,
	name: String,
	format: Format,
}

impl Files {
	/// Makes the folder if it is not there.
	///
	/// # Errors
	/// If it cannot be made.
	pub fn new(folder: impl Into<PathBuf>, name: impl Into<String>, format: Format) -> ZResult<Self> {
		let folder = folder.into();
		std::fs::create_dir_all(&folder)?;
		Ok(Self {
			folder,
			name: name.into(),
			format,
		})
	}

	/// The file of a frame.
	pub fn path(&self, number: usize, extension: &str) -> PathBuf {
		self.folder.join(format!("{}.{number:04}.{extension}", self.name))
	}

	/// Writes a frame down. A file that is there already is written anew.
	///
	/// # Errors
	/// If a file cannot be written, or the frame has no light and one is
	/// wanted.
	pub fn write(&self, frame: &Frame) -> ZResult<()> {
		if self.format.has_picture() {
			write_png(&self.path(frame.number, "png"), frame)?;
		}
		if self.format.has_light() {
			write_exr(&self.path(frame.number, "exr"), frame)?;
		}
		Ok(())
	}
}

fn failed(path: &Path, why: &impl std::fmt::Display) -> ZenithError {
	ZenithError::Other(format!("{} cannot be written: {why}", path.display()))
}

fn write_png(path: &Path, frame: &Frame) -> ZResult<()> {
	let bytes: Vec<u8> = frame.picture.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
	let (width, height) = frame.size;
	image::save_buffer_with_format(
		path,
		&bytes,
		width,
		height,
		image::ExtendedColorType::Rgb8,
		image::ImageFormat::Png,
	)
	.map_err(|e| failed(path, &e))
}

fn write_exr(path: &Path, frame: &Frame) -> ZResult<()> {
	let Some(light) = &frame.light else {
		return Err(failed(path, &"the frame was filmed without its light"));
	};
	let size = (frame.size.0 as usize, frame.size.1 as usize);
	let channels = SpecificChannels::rgb(|Vec2(x, y)| {
		let p: [f16; 4] = light[y * size.0 + x];
		(p[0], p[1], p[2])
	});
	// The order of the lines is said, so the bytes are the same each time.
	let encoding = Encoding {
		compression: Compression::ZIP16,
		blocks: Blocks::ScanLines,
		line_order: LineOrder::Increasing,
	};
	Image::from_encoded_channels(size, encoding, channels)
		.write()
		.non_parallel()
		.to_file(path)
		.map_err(|e| failed(path, &e))
}

#[cfg(test)]
#[allow(clippy::expect_used)] // tests may panic
mod tests {
	use half::f16;

	use super::*;

	#[test]
	fn a_frame_comes_back_out_of_its_files() {
		let folder = tempfile::tempdir().expect("a folder");
		let files = Files::new(folder.path().join("film"), "shot", Format::Both).expect("a folder in it");
		let light = |r: f32| [f16::from_f32(r), f16::from_f32(0.5), f16::ZERO, f16::ONE];
		let frame = Frame {
			number: 7,
			size: (2, 1),
			picture: vec![[255, 0, 10, 255], [1, 2, 3, 255]],
			light: Some(vec![light(12.5), light(0.25)]),
		};
		files.write(&frame).expect("write it");
		let png = image::open(folder.path().join("film/shot.0007.png"))
			.expect("the picture")
			.to_rgb8();
		assert_eq!(png.into_raw(), [255, 0, 10, 1, 2, 3]);
		let exr = exr::prelude::read_first_rgba_layer_from_file(
			folder.path().join("film/shot.0007.exr"),
			|size, _| vec![[0.0_f32; 3]; size.area()],
			|pixels, at, (r, g, b, _): (f32, f32, f32, f32)| pixels[at.x()] = [r, g, b],
		)
		.expect("the light");
		assert_eq!(
			exr.layer_data.channel_data.pixels,
			[[12.5, 0.5, 0.0], [0.25, 0.5, 0.0]],
			"more than 1 stays"
		);
	}
}
