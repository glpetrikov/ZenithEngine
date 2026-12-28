//! What is filmed, and how: the file of a film.

use std::ops::Range;

use serde::{Deserialize, Serialize};
use zenith_error::{ZResult, ZenithError};

/// A film: its shots one after another, with a cut between them.
///
/// It is a file of data (JSON), so what makes it (a person, the timeline of an
/// editor) and what films it know nothing of each other. What a file leaves
/// out is the default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, deny_unknown_fields)]
pub struct Film {
	/// The world, as `Worlds://...`.
	pub world: String,
	/// The size of the pictures in pixels.
	pub size: [u32; 2],
	/// Frames a second.
	pub fps: f64,
	/// Out of how many pictures a frame is made: with 1 it is what the view
	/// shows, with its TAA and its motion blur. With more they are not needed
	/// (and are left out): the edges and the motion are smooth by themselves,
	/// 16 are a good preview and 64 a film.
	pub samples: u32,
	/// For what part of a frame the shutter is open, 0 to 1. A film camera has
	/// 0.5. It counts with more than one of the `samples`.
	pub shutter: f64,
	/// A picture of the GPU is that many times smaller a side than the file:
	/// for a size larger than a texture can be. 0: as many as needed.
	pub tiles: u32,
	/// How many pictures are drawn and thrown away before a camera is seen, so
	/// that what goes by the frames before (the exposure, the bounced light,
	/// the TAA) is settled.
	pub warm_up: u32,
	pub shots: Vec<Shot>,
}

impl Default for Film {
	fn default() -> Self {
		Self {
			world: "Worlds://world.zenith".into(),
			size: [1920, 1080],
			fps: 24.0,
			samples: 1,
			shutter: 0.5,
			tiles: 0,
			warm_up: 480,
			shots: Vec::new(),
		}
	}
}

/// What one camera sees from when to when.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Shot {
	/// The name of the entity of the camera.
	pub camera: String,
	/// In seconds from the start of the world.
	pub from: f64,
	/// The first moment that is not in the shot any more.
	pub to: f64,
}

/// A frame of the film: the number of its shot, and how many frames the world
/// is old.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
	pub shot: usize,
	pub step: u64,
}

impl Film {
	/// The film in the text of a file.
	///
	/// # Errors
	/// If the text is not a film, or one that cannot be filmed.
	pub fn parse(text: &str) -> ZResult<Self> {
		let film: Self =
			serde_json::from_str(text).map_err(|e| ZenithError::Other(format!("this is not a film: {e}")))?;
		film.check()?;
		Ok(film)
	}

	/// # Errors
	/// Says what cannot be filmed.
	pub fn check(&self) -> ZResult<()> {
		let wrong = |what: String| Err(ZenithError::Other(what));
		if self.size.contains(&0) {
			return wrong("the pictures of a film need a size".into());
		}
		if !(self.fps.is_finite() && self.fps >= 1.0) {
			return wrong(format!("{} frames a second cannot be filmed", self.fps));
		}
		if !(0.0..=1.0).contains(&self.shutter) {
			return wrong(format!(
				"the shutter is open for 0 to 1 of a frame, not {}",
				self.shutter
			));
		}
		if self.samples == 0 {
			return wrong("a frame is made of one picture at least".into());
		}
		if self.shots.is_empty() {
			return wrong("a film without shots".into());
		}
		for shot in &self.shots {
			if !(shot.from >= 0.0 && shot.to.is_finite() && self.steps(shot).start < self.steps(shot).end) {
				return wrong(format!(
					"the shot of {} from {} to {} has no frames",
					shot.camera, shot.from, shot.to
				));
			}
		}
		Ok(())
	}

	/// How long a frame is, in seconds.
	pub fn step(&self) -> f64 {
		1.0 / self.fps
	}

	/// The frames of a shot, counted from the start of the world.
	#[allow(clippy::cast_sign_loss)] // it is not negative
	fn steps(&self, shot: &Shot) -> Range<u64> {
		// A moment that is meant to be a frame is one, whatever 1/24 is.
		let frame = |at: f64| at.mul_add(self.fps, -1.0e-6).ceil().max(0.0) as u64;
		frame(shot.from)..frame(shot.to)
	}

	/// The frames of the film.
	pub(crate) fn moments(&self) -> Vec<Moment> {
		let of_shot = |(shot, of): (usize, &Shot)| self.steps(of).map(move |step| Moment { shot, step });
		self.shots.iter().enumerate().flat_map(of_shot).collect()
	}

	/// How many frames it has.
	pub fn len(&self) -> usize {
		self.moments().len()
	}

	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}
}

#[cfg(test)]
#[allow(clippy::expect_used)] // tests may panic
mod tests {
	use super::*;

	fn shot(from: f64, to: f64) -> Shot {
		Shot {
			camera: "A".into(),
			from,
			to,
		}
	}

	#[test]
	fn a_file_says_only_what_is_not_the_default() {
		let film = Film::parse(r#"{ "Fps": 30, "Shots": [{ "Camera": "Yard", "From": 1, "To": 2 }] }"#);
		let film = film.expect("a film");
		assert_eq!(film.len(), 30);
		assert_eq!(film.size, [1920, 1080]);
		assert_eq!(film.moments()[0], Moment { shot: 0, step: 30 });
	}

	#[test]
	fn what_cannot_be_filmed_is_told() {
		for (text, why) in [
			("{", "not a film"),
			(r#"{ "Shot": [] }"#, "Shot"),
			("{}", "without shots"),
			(r#"{ "Shots": [{ "Camera": "Yard", "From": 2, "To": 1 }] }"#, "Yard"),
			(
				r#"{ "Fps": 0, "Shots": [{ "Camera": "Yard", "From": 0, "To": 1 }] }"#,
				"second",
			),
		] {
			let error = Film::parse(text).expect_err("it cannot be filmed").to_string();
			assert!(error.contains(why), "{error}");
		}
	}

	#[test]
	fn two_shots_share_no_frame_at_the_cut() {
		let film = Film {
			shots: vec![shot(0.0, 0.7), shot(0.7, 1.3)],
			..Film::default()
		};
		let steps: Vec<u64> = film.moments().iter().map(|moment| moment.step).collect();
		assert_eq!(steps, (0..32).collect::<Vec<_>>(), "24 frames a second for 1.3 s");
	}
}
