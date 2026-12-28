//! `zenith-cli film`: a film out of a world, without a window.

use std::{path::PathBuf, sync::Arc, time::Instant};

use clap::{Args, ValueEnum};
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{Project, ZPath};
use zenith_film::{Files, Film, Format, Recorder, Shot};
use zenith_renderer::{RenderSettings, Renderer};

/// What to film. What is given here counts more than what the file says.
#[derive(Args, Debug)]
pub struct FilmArgs {
	/// The file of the film: its shots and how it is filmed. A file on the
	/// disk, or `Assets://...`.
	#[arg(required_unless_present = "camera")]
	film: Option<PathBuf>,
	/// Films one shot of this camera in place of those of the file.
	#[arg(long)]
	camera: Option<String>,
	/// When the shot of `--camera` begins, in seconds.
	#[arg(long, default_value_t = 0.0, requires = "camera")]
	from: f64,
	/// When it ends. Without it: one frame.
	#[arg(long, requires = "camera")]
	to: Option<f64>,
	/// The world, as `Worlds://...`.
	#[arg(long)]
	world: Option<String>,
	/// The size of the pictures, as `1920x1080`.
	#[arg(long, value_parser = size)]
	size: Option<[u32; 2]>,
	/// Frames a second.
	#[arg(long)]
	fps: Option<f64>,
	/// Out of how many pictures a frame is made: 1 is a preview, 16 good, 64 a
	/// film.
	#[arg(long)]
	samples: Option<u32>,
	/// For what part of a frame the shutter is open, 0 to 1.
	#[arg(long)]
	shutter: Option<f64>,
	/// Tiles a side; 0: as many as the size needs.
	#[arg(long)]
	tiles: Option<u32>,
	/// How many pictures are drawn before a camera is seen.
	#[arg(long)]
	warm_up: Option<u32>,
	/// The first frame that is written, to go on with a film.
	#[arg(long, default_value_t = 0)]
	first: usize,
	/// The last one. Without it: that of the film.
	#[arg(long)]
	last: Option<usize>,
	#[arg(long, value_enum, default_value = "png")]
	format: FileFormat,
	/// The folder of the files.
	#[arg(short, long, default_value = "Film")]
	out: PathBuf,
	/// What the files are called: `<name>.0000.png`.
	#[arg(long, default_value = "film")]
	name: String,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum FileFormat {
	/// What is seen.
	Png,
	/// The light before the tone mapping, for grading.
	Exr,
	Both,
}

impl From<FileFormat> for Format {
	fn from(format: FileFormat) -> Self {
		match format {
			FileFormat::Png => Self::Png,
			FileFormat::Exr => Self::Exr,
			FileFormat::Both => Self::Both,
		}
	}
}

fn size(text: &str) -> Result<[u32; 2], String> {
	let sides = text.split_once(['x', 'X']);
	let sides = sides.and_then(|(width, height)| Some([width.trim().parse().ok()?, height.trim().parse().ok()?]));
	sides.ok_or_else(|| format!("{text:?} is not a size like 1920x1080"))
}

impl FilmArgs {
	/// The film of the file, with what the command line says instead.
	fn film(&self, project: &Project) -> ZResult<Film> {
		let mut film = match &self.film {
			Some(file) => {
				let inside = file.to_str().filter(|file| file.contains("://"));
				let text = match inside {
					Some(path) => project.read_string(&ZPath::new(path)?)?,
					None => std::fs::read_to_string(file)
						.map_err(|e| ZenithError::Other(format!("{} cannot be read: {e}", file.display())))?,
				};
				Film::parse(&text)?
			}
			None => Film::default(),
		};
		if let Some(world) = &self.world {
			film.world.clone_from(world);
		}
		film.size = self.size.unwrap_or(film.size);
		film.fps = self.fps.unwrap_or(film.fps);
		film.samples = self.samples.unwrap_or(film.samples);
		film.shutter = self.shutter.unwrap_or(film.shutter);
		film.tiles = self.tiles.unwrap_or(film.tiles);
		film.warm_up = self.warm_up.unwrap_or(film.warm_up);
		if let Some(camera) = &self.camera {
			film.shots = vec![Shot {
				camera: camera.clone(),
				from: self.from,
				to: self.to.unwrap_or(self.from + 0.5 / film.fps),
			}];
		}
		film.check()?;
		Ok(film)
	}
}

pub fn film(project: Project, args: &FilmArgs) -> ZResult<()> {
	let film = args.film(&project)?;
	let format = Format::from(args.format);
	let renderer = pollster::block_on(Renderer::without_window(&RenderSettings::default()))?;
	let mut recorder = Recorder::open(renderer, &Arc::new(project), &film, |_| {})?.with_light(format.has_light());
	let end = args.last.map_or(recorder.len(), |last| last.saturating_add(1));
	let files = Files::new(&args.out, &args.name, format)?;
	let start = Instant::now();
	recorder.record(args.first..end, |frame| {
		files.write(&frame)?;
		println!("frame {} of {}..{}", frame.number, args.first, end - 1);
		Ok(())
	})?;
	println!(
		"{} frames in {:.1} s -> {}",
		end - args.first,
		start.elapsed().as_secs_f32(),
		args.out.display()
	);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_size_is_two_numbers() {
		assert_eq!(size("1920x1080"), Ok([1920, 1080]));
		assert!(size("1080p").is_err());
	}

	#[test]
	fn the_command_line_counts_more_than_the_file() -> ZResult<()> {
		use clap::Parser;

		#[derive(Parser)]
		struct Line {
			#[command(flatten)]
			film: FilmArgs,
		}
		let folder = tempfile::tempdir()?;
		let project = Project::create(folder.path().join("Game"))?;
		let file = folder.path().join("a.zenithfilm");
		std::fs::write(
			&file,
			r#"{ "Fps": 30, "Samples": 8, "Shots": [{ "Camera": "A", "From": 0, "To": 1 }] }"#,
		)?;
		let line = |args: &[&str]| {
			let file = file.to_str().unwrap_or_default();
			Line::parse_from([&["film", file], args].concat()).film.film(&project)
		};
		let film = line(&["--samples", "64", "--size", "64x32"])?;
		assert_eq!((film.fps, film.samples, film.size), (30.0, 64, [64, 32]));
		assert_eq!(film.len(), 30, "the shots of the file");
		let film = line(&["--camera", "B", "--from", "2"])?;
		assert_eq!(film.len(), 1, "one frame of the camera");
		assert_eq!(film.shots[0].camera, "B");
		assert!(line(&["--shutter", "2"]).is_err(), "it is checked in the end");
		assert!(Line::try_parse_from(["film"]).is_err(), "nothing to film");
		Ok(())
	}
}
