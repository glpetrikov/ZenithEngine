//! The dirt on the front lens for `zenith.lens_flare`: a gray picture that is
//! drawn here, not a photograph. How bright a place is says how much light the
//! dirt there scatters; the color comes from the light.
//!
//! The dirt lies nearly on the glass, far nearer than what the camera looks at,
//! so it is out of focus: a grain is not a dot but a soft disc. There are four
//! layers, from the finest: a thin film, dense dust, soft specks, and large
//! faint discs over each other. Each is spread evenly: a grid with one grain in
//! every cell, moved about in it, so there are no heaps and no holes.

use std::sync::OnceLock;

use glam::Vec2;

pub const WIDTH: u32 = 2048;
pub const HEIGHT: u32 = 1152;

/// The picture and its smaller sizes, each half of the one before: a byte a
/// pixel, row by row. Drawn once.
pub fn levels() -> &'static [Vec<u8>] {
	static LEVELS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
	LEVELS.get_or_init(|| {
		let mut size = (WIDTH as usize, HEIGHT as usize);
		let mut light = draw(size.0, size.1);
		let mut levels = vec![bytes(&light)];
		while size.0 > 1 || size.1 > 1 {
			(light, size) = half(&light, size);
			levels.push(bytes(&light));
		}
		levels
	})
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0 to 255
fn bytes(light: &[f32]) -> Vec<u8> {
	light
		.iter()
		.map(|v| v.clamp(0.0, 1.0).mul_add(255.0, 0.5) as u8)
		.collect()
}

/// The picture at half the size: each pixel the mean of four.
fn half(light: &[f32], (width, height): (usize, usize)) -> (Vec<f32>, (usize, usize)) {
	let size = ((width / 2).max(1), (height / 2).max(1));
	let at = |x: usize, y: usize| light[y.min(height - 1) * width + x.min(width - 1)];
	let mut small = Vec::with_capacity(size.0 * size.1);
	for y in 0..size.1 {
		for x in 0..size.0 {
			let (x, y) = (x * 2, y * 2);
			small.push((at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) * 0.25);
		}
	}
	(small, size)
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
	/// 0 to 1.
	#[allow(clippy::cast_precision_loss)] // 24 bits fit
	fn roll(&mut self) -> f32 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut x = self.0;
		x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		((x ^ (x >> 31)) >> 40) as f32 / (1u32 << 24) as f32
	}

	fn between(&mut self, low: f32, high: f32) -> f32 {
		(high - low).mul_add(self.roll(), low)
	}
}

/// Smooth hills, 0 to 1, about one to a unit.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // places in a small picture
fn hills(at: Vec2, seed: u64) -> f32 {
	let cell = at.floor();
	let part = at - cell;
	let part = part * part * (3.0 - 2.0 * part);
	let (x, y) = (cell.x as i32, cell.y as i32);
	let grain = |x: i32, y: i32| Dice(seed ^ (u64::from(x as u32) << 32) ^ u64::from(y as u32)).roll();
	let mix = |low: f32, high: f32, at: f32| (high - low).mul_add(at, low);
	let row = |y| mix(grain(x, y), grain(x + 1, y), part.x);
	mix(row(y), row(y + 1), part.y)
}

fn step(low: f32, high: f32, at: f32) -> f32 {
	let t = ((at - low) / (high - low)).clamp(0.0, 1.0);
	t * t * 2.0f32.mul_add(-t, 3.0)
}

/// What is drawn on; places are in heights of the picture.
struct Canvas {
	width: usize,
	height: usize,
	light: Vec<f32>,
}

impl Canvas {
	/// Adds a grain out of focus: a disc with a soft edge (`soft` of its
	/// radius), which is `rim` brighter there, as a lens draws it.
	#[allow(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss
	)] // kept in the picture
	fn disc(&mut self, middle: Vec2, radius: f32, bright: f32, soft: f32, rim: f32) {
		let scale = self.height as f32;
		let low = ((middle - radius) * scale).max(Vec2::ZERO);
		let high = ((middle + radius) * scale + 1.0).max(Vec2::ZERO);
		for y in low.y as usize..(high.y as usize + 1).min(self.height) {
			for x in low.x as usize..(high.x as usize + 1).min(self.width) {
				let at = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / scale;
				let far = at.distance(middle) / radius;
				let inside = 1.0 - step(1.0 - soft, 1.0, far);
				let edge = rim.mul_add(far * far * far, 1.0);
				let light = bright * inside * edge;
				self.light[y * self.width + x] += light;
			}
		}
	}

	/// Calls `grain` with a place in every cell of a grid with `rows` rows.
	#[allow(
		clippy::cast_possible_truncation,
		clippy::cast_sign_loss,
		clippy::cast_precision_loss
	)] // a few hundred
	fn spread(&mut self, rows: usize, dice: &mut Dice, mut grain: impl FnMut(&mut Self, &mut Dice, Vec2)) {
		let columns = (rows as f32 * self.width as f32 / self.height as f32).ceil() as usize;
		for row in 0..rows {
			for column in 0..columns {
				let at = Vec2::new(column as f32 + dice.roll(), row as f32 + dice.roll()) / rows as f32;
				grain(self, dice, at);
			}
		}
	}
}

/// The picture, 0 to 1.
#[allow(clippy::cast_precision_loss)] // a small picture
fn draw(width: usize, height: usize) -> Vec<f32> {
	let mut canvas = Canvas {
		width,
		height,
		light: vec![0.0; width * height],
	};
	let mut dice = Dice(42);

	// The film: hardly more in one place than in another.
	for (i, light) in canvas.light.iter_mut().enumerate() {
		let at = Vec2::new((i % width) as f32, (i / width) as f32) / height as f32;
		*light = 0.014f32.mul_add(hills(at * 5.0, 3), 0.012f32.mul_add(hills(at * 260.0, 5), 0.01));
	}
	// Dust: most of it is small and hardly seen.
	canvas.spread(150, &mut dice, |canvas, dice, at| {
		let radius = dice.roll().powi(3).mul_add(0.0014, 0.0011);
		let bright = dice.roll().powi(4).mul_add(0.42, 0.05);
		canvas.disc(at, radius, bright, 0.9, 0.0);
	});
	// Specks, farther out of focus.
	canvas.spread(34, &mut dice, |canvas, dice, at| {
		let radius = dice.roll().powi(2).mul_add(0.0055, 0.003);
		let bright = dice.roll().powi(2).mul_add(0.17, 0.035);
		canvas.disc(at, radius, bright, dice.between(0.35, 0.8), 0.35);
	});
	// Large faint discs, some over each other.
	canvas.spread(11, &mut dice, |canvas, dice, at| {
		let radius = dice.roll().powi(2).mul_add(0.03, 0.013);
		let bright = dice.between(0.018, 0.085);
		canvas.disc(at, radius, bright, dice.between(0.2, 0.5), 0.5);
	});
	canvas.light
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss)] // a small picture
mod tests {
	use super::*;

	#[test]
	fn the_dirt_is_faint_and_spread_evenly() {
		let levels = levels();
		assert_eq!(levels.len(), 12, "down to one pixel");
		assert_eq!(levels.last().map(Vec::len), Some(1));
		let (width, height) = (WIDTH as usize, HEIGHT as usize);
		let picture = &levels[0];
		assert_eq!(picture.len(), width * height);
		let share = |over: u8| picture.iter().filter(|v| **v > over).count() as f32 / picture.len() as f32;
		assert!((0.001..0.05).contains(&share(64)), "bright: {}", share(64));
		// In parts a few times as large as the largest disc: as much in one as
		// in another.
		let mut means = Vec::new();
		for y in (0..height).step_by(288) {
			for x in (0..width).step_by(256) {
				let rows = (y..y + 288).flat_map(|y| &picture[y * width + x..y * width + x + 256]);
				means.push(rows.map(|v| f32::from(*v)).sum::<f32>() / (288.0 * 256.0));
			}
		}
		let mean = means.iter().sum::<f32>() / means.len() as f32;
		assert!((4.0..30.0).contains(&mean), "{mean}");
		for part in means {
			assert!((0.75..1.3).contains(&(part / mean)), "{part}, the mean is {mean}");
		}
	}

	#[test]
	#[ignore = "writes the dirt to target/tmp"]
	fn write_the_dirt() {
		let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/tmp");
		let saved = std::fs::create_dir_all(folder).is_ok()
			&& image::save_buffer(
				format!("{folder}/lens-dirt.png"),
				&levels()[0],
				WIDTH,
				HEIGHT,
				image::ColorType::L8,
			)
			.is_ok();
		assert!(saved);
	}
}
