//! Lines in the world, for games and tools: [`DebugDraw`].
//!
//! ```ignore
//! let mut draw = world.resource_mut::<DebugDraw>();
//! draw.sphere(enemy, 5.0, [1.0, 0.2, 0.1, 1.0]);
//! draw.arrow(enemy, target, Stroke::new([1.0; 4]).width(3.0).on_top());
//! draw.line(shot, hit, Stroke::new([1.0, 1.0, 0.0, 1.0]).lasting(2.0));
//! ```
//!
//! What is asked for is drawn in the next frame, and gone after it: who wants
//! to see a thing all the time asks every frame, or for some seconds
//! ([`Stroke::lasting`]). The node `zenith.lines` draws them, in every view
//! whose graph has it, and costs nothing while there are none.

use bevy_ecs::{
	resource::Resource,
	system::{Res, ResMut},
};
use glam::{DQuat, DVec3, Quat};
use zenith_components::Time;

use crate::components::Projection;

/// How a line looks. A color alone is one, too: `[f32; 4]`, linear RGBA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
	/// Linear RGBA.
	pub color: [f32; 4],
	/// In pixels of a screen at 100 percent.
	pub width: f32,
	/// It is seen through what is in front of it.
	pub on_top: bool,
	/// How long it stays, by [`Time::elapsed`]. 0: one frame.
	pub seconds: f32,
}

impl Stroke {
	/// The width of a line that names none.
	pub const WIDTH: f32 = 1.5;

	pub const fn new(color: [f32; 4]) -> Self {
		Self {
			color,
			width: Self::WIDTH,
			on_top: false,
			seconds: 0.0,
		}
	}

	#[must_use]
	pub const fn width(self, width: f32) -> Self {
		Self { width, ..self }
	}

	/// Nothing hides it.
	#[must_use]
	pub const fn on_top(self) -> Self {
		Self { on_top: true, ..self }
	}

	/// It stays for `seconds`. In a world without [`Time`] it is gone after a
	/// frame all the same. What is drawn from a fixed step should last as long
	/// as the step, or it blinks in the frames between two of them.
	#[must_use]
	pub const fn lasting(self, seconds: f32) -> Self {
		Self { seconds, ..self }
	}
}

impl From<[f32; 4]> for Stroke {
	fn from(color: [f32; 4]) -> Self {
		Self::new(color)
	}
}

/// A line of [`DebugDraw`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugLine {
	pub from: DVec3,
	pub to: DVec3,
	pub stroke: Stroke,
	/// When it was first drawn.
	since: Option<f64>,
}

/// The lines to draw. See the [module](self).
#[derive(Resource, Default, Debug)]
pub struct DebugDraw(Vec<DebugLine>);

impl DebugDraw {
	/// The lines of this frame.
	pub fn lines(&self) -> &[DebugLine] {
		&self.0
	}

	pub const fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Takes every line out, also those that would stay.
	pub fn clear(&mut self) {
		self.0.clear();
	}

	pub fn line(&mut self, from: DVec3, to: DVec3, stroke: impl Into<Stroke>) {
		self.0.push(DebugLine {
			from,
			to,
			stroke: stroke.into(),
			since: None,
		});
	}

	/// A line from point to point; `closed`: and back to the first.
	pub fn polyline(&mut self, points: impl IntoIterator<Item = DVec3>, closed: bool, stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		polyline(points, closed, |from, to| self.line(from, to, stroke));
	}

	/// The edges of a box around `center`, `size` long on its sides.
	pub fn wire_box(&mut self, center: DVec3, size: DVec3, rotation: DQuat, stroke: impl Into<Stroke>) {
		let half = size * 0.5;
		let corners = corners(-half, half).map(|corner| center + rotation * corner);
		self.hexahedron(&corners, stroke);
	}

	/// The twelve edges between eight corners: bit 0 of the number of a corner
	/// is its side along the first axis, bit 1 along the second, bit 2 along
	/// the third.
	pub fn hexahedron(&mut self, corners: &[DVec3; 8], stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		for (a, b) in EDGES {
			self.line(corners[a], corners[b], stroke);
		}
	}

	/// Three circles.
	pub fn sphere(&mut self, center: DVec3, radius: f64, stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		for normal in DVec3::AXES {
			self.circle(center, normal, radius, stroke);
		}
	}

	/// A circle in the plane across `normal` (of any length but 0).
	pub fn circle(&mut self, center: DVec3, normal: DVec3, radius: f64, stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		let (a, b) = normal.try_normalize().unwrap_or(DVec3::Y).any_orthonormal_pair();
		circle(center, a, b, radius, SEGMENTS, |from, to| self.line(from, to, stroke));
	}

	/// A line with a head at `to`.
	pub fn arrow(&mut self, from: DVec3, to: DVec3, stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		self.line(from, to, stroke);
		let way = to - from;
		let Some(along) = way.try_normalize() else {
			return;
		};
		let head = way.length() * 0.2;
		let (a, b) = along.any_orthonormal_pair();
		for side in [a, -a, b, -b] {
			self.line(to, to + (side * 0.4 - along) * head, stroke);
		}
	}

	/// What a camera at `position` sees through a picture `aspect` times as
	/// wide as it is high.
	pub fn frustum(
		&mut self,
		position: DVec3,
		rotation: Quat,
		projection: &Projection,
		aspect: f32,
		stroke: impl Into<Stroke>,
	) {
		let (near, far, half_heights) = match *projection {
			Projection::Perspective { fov_y, near, far } => {
				let grows = (fov_y * 0.5).tan();
				(near, far, [near * grows, far * grows])
			}
			Projection::Orthographic { height, near, far } => (near, far, [height * 0.5; 2]),
		};
		let rotation = rotation.as_dquat();
		let corners = std::array::from_fn(|i| {
			let (depth, half) = if i & 4 == 0 {
				(near, half_heights[0])
			} else {
				(far, half_heights[1])
			};
			let side = |bit: usize| if i & bit == 0 { -half } else { half };
			position + rotation * DVec3::new(f64::from(side(1) * aspect), f64::from(side(2)), -f64::from(depth))
		});
		self.hexahedron(&corners, stroke);
	}

	/// `cells` by `cells` parallelograms around `center`; `a` and `b` are the
	/// sides of one.
	pub fn grid(&mut self, center: DVec3, a: DVec3, b: DVec3, cells: u32, stroke: impl Into<Stroke>) {
		let stroke = stroke.into();
		let half = f64::from(cells) * 0.5;
		for i in 0..=cells {
			let at = f64::from(i) - half;
			self.line(center + a * at - b * half, center + a * at + b * half, stroke);
			self.line(center + b * at - a * half, center + b * at + a * half, stroke);
		}
	}

	/// Before a frame: drops the lines whose seconds are over. `now`:
	/// [`Time::elapsed`].
	fn begin(&mut self, now: f64) {
		self.0.retain(|line| {
			// Another world begins its time anew: what is from the future is
			// not of this one.
			line.since
				.is_none_or(|since| (since..since + f64::from(line.stroke.seconds)).contains(&now))
		});
	}

	/// After a frame: drops the lines that were for it alone, and notes when
	/// the others were first seen.
	fn end(&mut self, now: Option<f64>) {
		self.0.retain_mut(|line| {
			line.since = line.since.or(now);
			line.since.is_some() && line.stroke.seconds > 0.0
		});
	}
}

#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub(crate) fn begin(time: Option<Res<Time>>, mut draw: ResMut<DebugDraw>) {
	if let Some(time) = time
		&& !draw.is_empty()
	{
		draw.begin(time.elapsed);
	}
}

#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub(crate) fn end(time: Option<Res<Time>>, mut draw: ResMut<DebugDraw>) {
	if !draw.is_empty() {
		draw.end(time.map(|time| time.elapsed));
	}
}

/// The lines a circle of [`DebugDraw`] is made of.
const SEGMENTS: u32 = 48;

/// The pairs of corners (see [`corners`]) that are the edges of a box.
pub(crate) const EDGES: [(usize, usize); 12] = [
	(0, 1),
	(2, 3),
	(4, 5),
	(6, 7),
	(0, 2),
	(1, 3),
	(4, 6),
	(5, 7),
	(0, 4),
	(1, 5),
	(2, 6),
	(3, 7),
];

/// The corners of the box `min`..`max`, in bit order: bit 0 is x, bit 1 is y,
/// bit 2 is z (0 for `min`, 1 for `max`).
pub(crate) fn corners(min: DVec3, max: DVec3) -> [DVec3; 8] {
	std::array::from_fn(|i| {
		DVec3::new(
			if i & 1 == 0 { min.x } else { max.x },
			if i & 2 == 0 { min.y } else { max.y },
			if i & 4 == 0 { min.z } else { max.z },
		)
	})
}

fn polyline(points: impl IntoIterator<Item = DVec3>, closed: bool, mut line: impl FnMut(DVec3, DVec3)) {
	let mut points = points.into_iter();
	let Some(first) = points.next() else {
		return;
	};
	let mut last = first;
	let mut count = 1;
	for point in points {
		line(last, point);
		last = point;
		count += 1;
	}
	// Two points are one line, there and back.
	if closed && count > 2 {
		line(last, first);
	}
}

/// The lines of a circle in the plane of the unit vectors `a` and `b`.
pub(crate) fn circle(center: DVec3, a: DVec3, b: DVec3, radius: f64, segments: u32, line: impl FnMut(DVec3, DVec3)) {
	let points = (0..segments).map(|i| {
		let (sin, cos) = (f64::from(i) / f64::from(segments) * std::f64::consts::TAU).sin_cos();
		center + (a * cos + b * sin) * radius
	});
	polyline(points, true, line);
}

#[cfg(test)]
mod tests {
	use super::*;

	const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

	#[test]
	fn a_box_has_eight_corners_and_twelve_edges_that_join_corners_one_bit_apart() {
		let corners = corners(DVec3::ZERO, DVec3::ONE);
		assert_eq!(corners[0], DVec3::ZERO);
		assert_eq!(corners[7], DVec3::ONE);
		let mut seen = EDGES.to_vec();
		for (a, b) in EDGES {
			assert_eq!((a ^ b).count_ones(), 1, "{a} {b}");
		}
		seen.sort_unstable();
		seen.dedup();
		assert_eq!(seen.len(), 12);
	}

	#[test]
	fn the_shapes_have_their_lines_where_they_should_be() {
		let mut draw = DebugDraw::default();
		draw.sphere(DVec3::X, 2.0, RED);
		assert_eq!(draw.lines().len(), 3 * SEGMENTS as usize);
		for line in draw.lines() {
			assert!((line.from.distance(DVec3::X) - 2.0).abs() < 1e-9, "on the sphere");
		}

		draw.clear();
		draw.wire_box(
			DVec3::Y,
			DVec3::new(2.0, 4.0, 6.0),
			DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
			RED,
		);
		assert_eq!(draw.lines().len(), 12);
		let far = draw.lines().iter().map(|line| line.from.x.abs()).fold(0.0, f64::max);
		assert!((far - 3.0).abs() < 1e-9, "turned, its long side is along x: {far}");

		draw.clear();
		draw.arrow(DVec3::ZERO, DVec3::Z, RED);
		assert_eq!(draw.lines().len(), 5);
		draw.clear();
		draw.arrow(DVec3::ZERO, DVec3::ZERO, RED);
		assert_eq!(draw.lines().len(), 1, "no way, no head");

		draw.clear();
		draw.grid(DVec3::ZERO, DVec3::X, DVec3::Z, 4, RED);
		assert_eq!(draw.lines().len(), 10);
	}

	#[test]
	fn a_polyline_is_closed_if_asked_for() {
		let points = [DVec3::ZERO, DVec3::X, DVec3::Y];
		for (closed, count) in [(false, 2), (true, 3)] {
			let mut draw = DebugDraw::default();
			draw.polyline(points, closed, RED);
			assert_eq!(draw.lines().len(), count, "closed: {closed}");
		}
		let mut draw = DebugDraw::default();
		draw.polyline(points[..2].iter().copied(), true, RED);
		draw.polyline(points[..1].iter().copied(), true, RED);
		draw.polyline([], true, RED);
		assert_eq!(draw.lines().len(), 1);
	}

	#[test]
	fn a_frustum_is_what_the_camera_sees() {
		let mut draw = DebugDraw::default();
		let projection = Projection::Perspective {
			fov_y: std::f32::consts::FRAC_PI_2,
			near: 1.0,
			far: 10.0,
		};
		draw.frustum(DVec3::Y, Quat::IDENTITY, &projection, 2.0, RED);
		let ends = || draw.lines().iter().flat_map(|line| [line.from, line.to]);
		let widest = ends().map(|end| end.x).fold(0.0, f64::max);
		assert!((widest - 20.0).abs() < 1e-4, "{widest}");
		assert!(ends().all(|end| end.z < 0.0), "it looks along -Z");
	}

	#[test]
	fn a_line_goes_after_its_frame_or_after_its_seconds() {
		let mut draw = DebugDraw::default();
		draw.line(DVec3::ZERO, DVec3::X, RED);
		draw.line(DVec3::ZERO, DVec3::Y, Stroke::new(RED).lasting(1.0));
		draw.begin(5.0);
		assert_eq!(draw.lines().len(), 2, "both are drawn");
		draw.end(Some(5.0));
		assert_eq!(draw.lines().len(), 1, "one frame is over");
		draw.begin(5.9);
		draw.end(Some(5.9));
		assert_eq!(draw.lines().len(), 1);
		draw.begin(6.1);
		assert!(draw.is_empty());

		draw.line(DVec3::ZERO, DVec3::Y, Stroke::new(RED).lasting(1.0));
		draw.end(Some(5.0));
		draw.begin(0.1);
		assert!(draw.is_empty(), "the time began anew");
		draw.line(DVec3::ZERO, DVec3::Y, Stroke::new(RED).lasting(1.0));
		draw.end(None);
		assert!(draw.is_empty(), "a world without time");
	}
}
