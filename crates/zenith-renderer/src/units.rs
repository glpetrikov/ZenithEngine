//! The units of light.
//!
//! The sun is given in lux, a lamp in lumens or candelas, what glows in nits
//! (candelas a square meter), and the exposure as the EV100 of a camera.
//!
//! The pictures of the graph hold half floats, which end at 65504, and a wall
//! in the sun has 30 000 nits: its highlights would not fit. So 1.0 in them is
//! not a nit, but [`NITS`] of them: what is white on a sunny day, at an EV100
//! of [`REFERENCE_EV100`]. What comes out of the components is turned into that
//! once, in `extract`, and the material when it goes to the GPU; the shaders
//! and the passes know nothing else. A picture without `zenith.auto_exposure`
//! is exposed for that day, so a color that is no light (a sprite, the color a
//! camera clears with) comes out as it is written.

/// The exposure at which 1.0 of a picture of the graph is white: that of a
/// sunny day.
pub const REFERENCE_EV100: f32 = 15.0;

/// The nits that are 1.0 in the pictures of the graph.
pub const NITS: f32 = 1.2 * 32768.0;

/// The nits that are white at an exposure.
pub fn white_at(ev100: f32) -> f32 {
	1.2 * ev100.exp2()
}

/// What the pictures of the graph are multiplied by at an exposure.
pub fn exposure_at(ev100: f32) -> f32 {
	(REFERENCE_EV100 - ev100).exp2()
}

/// The EV100 of a camera.
///
/// `aperture` is its f-number, `shutter` the time it is open in seconds and
/// `iso` how sensitive it is.
pub fn ev100_of(aperture: f32, shutter: f32, iso: f32) -> f32 {
	(aperture * aperture / shutter.max(1e-6) * 100.0 / iso.max(1.0)).log2()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_sunny_day_is_white_at_its_exposure() {
		assert!((white_at(REFERENCE_EV100) - NITS).abs() < 1.0);
		assert!((exposure_at(REFERENCE_EV100) - 1.0).abs() < 1e-6);
		assert!(
			(exposure_at(12.0) - 8.0).abs() < 1e-4,
			"three stops darker: 8 times as much"
		);
		// The rule for a sunny day: f/16 and one over the ISO.
		let sunny = ev100_of(16.0, 0.01, 100.0);
		assert!((sunny - REFERENCE_EV100).abs() < 0.4, "{sunny}");
	}
}
