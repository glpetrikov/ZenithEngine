//! Makes `src/shaders/ltc.bin`, the table the area lights are drawn with:
//!
//! ```text
//! cargo run --release -p zenith-renderer --example fit_ltc
//! ```
//!
//! The highlight of a surface (GGX, as in `brdf.wesl`) is fitted by a clamped
//! cosine that is stretched by a matrix, for each roughness and each angle it
//! is seen at ("Real-Time Polygonal-Light Shading with Linearly Transformed
//! Cosines", Heitz, Dupuy, Hill and Neubelt, 2016). The light of a polygon on
//! such a cosine has an exact answer, so that on the highlight has one too.
//!
//! The table is `SIDE` by `SIDE`, the roughness first, then the square root of
//! 1 less the cosine of the angle to the eye. An entry is three `u32`, each two
//! half floats: the four numbers of the inverse matrix that are not 0 or 1, how
//! much of the light is given back, and how much of it by the Fresnel term.

// A tool a developer runs: it stops when something is wrong.
#![allow(
	clippy::expect_used,
	clippy::print_stdout,
	clippy::cast_precision_loss,
	clippy::suboptimal_flops,
	clippy::many_single_char_names,
	clippy::similar_names
)]

use std::f32::consts::PI;

use glam::{Mat3, Vec3};
use half::f16;

const SIDE: usize = 64;
/// The looks at a lobe are this many squared.
const SAMPLES: usize = 32;
/// Smoother than this the numbers get too large for a half float.
const SMOOTHEST: f32 = 0.0005;

/// The highlight with the cosine in it, and how likely [`sample`] is to give
/// `light`.
fn highlight(view: Vec3, light: Vec3, a: f32) -> (f32, f32) {
	if view.z <= 0.0 || light.z <= 0.0 {
		return (0.0, 0.0);
	}
	let h = (view + light).normalize();
	let along = h.z * a;
	let k = a / (h.x * h.x + h.y * h.y + along * along).max(1e-20);
	let share = k * k / PI;
	let seen = 0.5 / (2.0 * light.z * view.z * (1.0 - a) + (light.z + view.z) * a).max(1e-9);
	(share * seen * light.z, share * h.z / (4.0 * view.dot(h)))
}

fn sample(view: Vec3, a: f32, u: f32, v: f32) -> Vec3 {
	let r = a * (u / (1.0 - u)).sqrt();
	let (sin, cos) = (2.0 * PI * v).sin_cos();
	let n = Vec3::new(r * cos, r * sin, 1.0).normalize();
	2.0 * n * n.dot(view) - view
}

fn looks() -> impl Iterator<Item = (f32, f32)> {
	let at = |i: usize| (i as f32 + 0.5) / SAMPLES as f32;
	(0..SAMPLES).flat_map(move |i| (0..SAMPLES).map(move |j| (at(i), at(j))))
}

/// A cosine stretched by a matrix.
#[derive(Clone, Copy)]
struct Lobe {
	size: f32,
	matrix: Mat3,
	inverse: Mat3,
	determinant: f32,
}

impl Lobe {
	/// `axes`: where the middle of the lobe looks, as z; `m`: how it is
	/// stretched.
	fn new(size: f32, axes: Mat3, m: [f32; 3]) -> Self {
		let stretch = Mat3::from_cols(
			Vec3::new(m[0], 0.0, 0.0),
			Vec3::new(0.0, m[1], 0.0),
			Vec3::new(m[2], 0.0, 1.0),
		);
		let matrix = axes * stretch;
		Self {
			size,
			matrix,
			inverse: matrix.inverse(),
			determinant: matrix.determinant().abs(),
		}
	}

	fn value(&self, light: Vec3) -> f32 {
		let before = (self.inverse * light).normalize();
		let length = (self.matrix * before).length();
		let grown = self.determinant / (length * length * length);
		self.size * before.z.max(0.0) / PI / grown
	}

	fn sample(&self, u: f32, v: f32) -> Vec3 {
		let (sin, cos) = (2.0 * PI * v).sin_cos();
		let out = (1.0 - u).sqrt();
		(self.matrix * Vec3::new(out * cos, out * sin, u.sqrt())).normalize()
	}
}

/// How far `lobe` is from the highlight.
fn error(lobe: &Lobe, view: Vec3, a: f32) -> f32 {
	let mut sum = 0.0;
	for (u, v) in looks() {
		for light in [lobe.sample(u, v), sample(view, a, u, v)] {
			let (wanted, chance) = highlight(view, light, a);
			let got = lobe.value(light);
			let off = (wanted - got).abs();
			let all = got / lobe.size + chance;
			if all > 0.0 {
				sum += f64::from(off * off * off / all);
			}
		}
	}
	(sum / (SAMPLES * SAMPLES) as f64) as f32
}

/// The lowest place of `f` near `start` (Nelder and Mead).
fn lowest(start: [f32; 3], f: impl Fn([f32; 3]) -> f32) -> [f32; 3] {
	let mix = |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn::<f32, 3, _>(|i| a[i] + (b[i] - a[i]) * t);
	let mut points: Vec<([f32; 3], f32)> = (0..4)
		.map(|i| {
			let mut p = start;
			if i > 0 {
				p[i - 1] += 0.05;
			}
			(p, f(p))
		})
		.collect();
	for _ in 0..120 {
		points.sort_by(|a, b| a.1.total_cmp(&b.1));
		let (best, worst) = (points[0].1, points[3]);
		if (worst.1 - best).abs() <= 1e-6 * (worst.1.abs() + best.abs()) {
			break;
		}
		let middle: [f32; 3] = std::array::from_fn(|i| (points[0].0[i] + points[1].0[i] + points[2].0[i]) / 3.0);
		let over = mix(middle, worst.0, -1.0);
		let at_over = f(over);
		if at_over < best {
			let farther = mix(middle, worst.0, -2.0);
			let at_farther = f(farther);
			points[3] = if at_farther < at_over {
				(farther, at_farther)
			} else {
				(over, at_over)
			};
		} else if at_over < points[2].1 {
			points[3] = (over, at_over);
		} else {
			let nearer = if at_over < worst.1 {
				mix(middle, over, 0.5)
			} else {
				mix(middle, worst.0, 0.5)
			};
			let at_nearer = f(nearer);
			if at_nearer < worst.1.min(at_over) {
				points[3] = (nearer, at_nearer);
			} else {
				let first = points[0].0;
				for point in &mut points[1..] {
					point.0 = mix(first, point.0, 0.5);
					point.1 = f(point.0);
				}
			}
		}
	}
	points.sort_by(|a, b| a.1.total_cmp(&b.1));
	points[0].0
}

struct Fit {
	stretch: [f32; 3],
	entry: [f32; 6],
}

fn fit(rough: usize, angle: usize, start: [f32; 3]) -> Fit {
	let last = (SIDE - 1) as f32;
	let roughness = rough as f32 / last;
	let a = (roughness * roughness).max(SMOOTHEST);
	let x = angle as f32 / last;
	let theta = (1.0 - x * x).acos().min(1.57);
	let view = Vec3::new(theta.sin(), 0.0, theta.cos());

	let (mut size, mut by_fresnel, mut mean) = (0.0, 0.0, Vec3::ZERO);
	for (u, v) in looks() {
		let light = sample(view, a, u, v);
		let (value, chance) = highlight(view, light, a);
		if chance > 0.0 {
			let weight = value / chance;
			let h = (view + light).normalize();
			size += weight;
			by_fresnel += weight * (1.0 - view.dot(h).max(0.0)).powi(5);
			mean += weight * light;
		}
	}
	let count = (SAMPLES * SAMPLES) as f32;
	size /= count;
	by_fresnel /= count;
	let middle = Vec3::new(mean.x, 0.0, mean.z).normalize();
	// Seen from right above the lobe is round.
	let round = angle == 0;
	let axes = if round {
		Mat3::IDENTITY
	} else {
		Mat3::from_cols(Vec3::new(middle.z, 0.0, -middle.x), Vec3::Y, middle)
	};
	let allowed = |m: [f32; 3]| {
		let first = m[0].max(1e-7);
		if round {
			[first, first, 0.0]
		} else {
			[first, m[1].max(1e-7), m[2]]
		}
	};
	let stretch = allowed(lowest(start, |m| error(&Lobe::new(size, axes, allowed(m)), view, a)));
	let inverse = Lobe::new(size, axes, stretch).inverse;
	let inverse = inverse * (1.0 / inverse.y_axis.y);
	Fit {
		stretch,
		entry: [
			inverse.x_axis.x,
			inverse.x_axis.z,
			inverse.z_axis.x,
			inverse.z_axis.z,
			size,
			by_fresnel,
		],
	}
}

fn main() {
	// The way straight down first, from rough to smooth: each starts where the
	// last one ended.
	let mut first = Vec::with_capacity(SIDE);
	let mut start = [1.0, 1.0, 0.0];
	for rough in (0..SIDE).rev() {
		let found = fit(rough, 0, start);
		start = found.stretch;
		first.push((rough, found));
	}
	let mut rows: Vec<(usize, Vec<[f32; 6]>)> = std::thread::scope(|scope| {
		#[allow(clippy::needless_collect)] // all of them start before the first is waited for
		let threads: Vec<_> = first
			.into_iter()
			.map(|(rough, found)| {
				scope.spawn(move || {
					let mut start = found.stretch;
					let mut row = vec![found.entry];
					for angle in 1..SIDE {
						let found = fit(rough, angle, start);
						start = found.stretch;
						row.push(found.entry);
					}
					(rough, row)
				})
			})
			.collect();
		threads
			.into_iter()
			.map(|thread| thread.join().expect("a row"))
			.collect()
	});
	rows.sort_by_key(|(rough, _)| *rough);
	let mut bytes = Vec::with_capacity(SIDE * SIDE * 12);
	for angle in 0..SIDE {
		for (_, row) in &rows {
			for number in row[angle] {
				let half = f16::from_f32(number);
				assert!(half.is_finite(), "{number} is too large");
				bytes.extend(half.to_le_bytes());
			}
		}
	}
	let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders/ltc.bin");
	std::fs::write(path, &bytes).expect("write the table");
	println!("wrote {} bytes", bytes.len());
	for (rough, angle) in [(8, 0), (32, 0), (32, 40), (63, 0), (63, 60)] {
		println!("{rough} {angle}: {:?}", rows[rough].1[angle]);
	}
}
