//! The transform gizmo: arrows to move, rings to rotate, boxes to scale,
//! drawn with the gizmo lines and dragged with the mouse.

use std::f64::consts::{PI, TAU};

use glam::{DQuat, DVec2, DVec3};
use zenith_components::Transform;
use zenith_renderer::passes::editor::GizmoLines;

/// What the gizmo needs to know about the editor camera.
pub struct View {
	pub position: DVec3,
	pub rotation: DQuat,
	/// Vertical field of view, radians.
	pub fov_y: f64,
	/// The viewport size in device pixels.
	pub size: DVec2,
}

impl View {
	fn focal(&self) -> f64 {
		1.0 / (self.fov_y * 0.5).tan()
	}

	fn aspect(&self) -> f64 {
		self.size.x / self.size.y
	}

	/// Where a world point lands on the viewport, in device pixels; `None`
	/// behind the camera.
	pub fn project(&self, point: DVec3) -> Option<DVec2> {
		let local = self.rotation.inverse() * (point - self.position);
		if local.z > -1e-4 {
			return None;
		}
		let ndc = DVec2::new(local.x * self.focal() / self.aspect(), local.y * self.focal()) / -local.z;
		Some(DVec2::new(
			f64::midpoint(1.0, ndc.x) * self.size.x,
			f64::midpoint(1.0, -ndc.y) * self.size.y,
		))
	}

	/// The ray from the camera through a pixel: its origin and unit direction.
	pub fn ray(&self, pixel: DVec2) -> (DVec3, DVec3) {
		let ndc = DVec2::new(pixel.x / self.size.x * 2.0 - 1.0, 1.0 - pixel.y / self.size.y * 2.0);
		let local = DVec3::new(ndc.x * self.aspect() / self.focal(), ndc.y / self.focal(), -1.0);
		(self.position, (self.rotation * local).normalize())
	}

	/// The world size of the gizmo at `point`, so it looks the same size on
	/// screen however far it is.
	pub fn scale_at(&self, point: DVec3) -> f64 {
		(point - self.position).length() * 0.15
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
	#[default]
	Move,
	Rotate,
	Scale,
	/// The three of them at once.
	All,
}

impl Mode {
	/// The tools this mode shows.
	const fn tools(self) -> &'static [Self] {
		match self {
			Self::Move => &[Self::Move],
			Self::Rotate => &[Self::Rotate],
			Self::Scale => &[Self::Scale],
			Self::All => &[Self::Move, Self::Rotate, Self::Scale],
		}
	}

	/// Where the straight handles of `tool` begin and end, in gizmo sizes.
	/// Together, the arrows are outside of the rings and the boxes inside.
	const fn reach(self, tool: Self) -> (f64, f64) {
		match (self, tool) {
			(Self::All, Self::Move) => (1.1, 1.5),
			(Self::All, Self::Scale) => (0.15, 0.7),
			_ => (0.0, 1.0),
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
	X,
	Y,
	Z,
}

impl Axis {
	const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

	const fn dir(self) -> DVec3 {
		match self {
			Self::X => DVec3::X,
			Self::Y => DVec3::Y,
			Self::Z => DVec3::Z,
		}
	}

	/// Two unit vectors across the axis: the plane of its ring.
	const fn across(self) -> (DVec3, DVec3) {
		match self {
			Self::X => (DVec3::Y, DVec3::Z),
			Self::Y => (DVec3::Z, DVec3::X),
			Self::Z => (DVec3::X, DVec3::Y),
		}
	}

	const fn color(self, hot: bool) -> [f32; 4] {
		if hot {
			return [1.0, 0.85, 0.2, 1.0];
		}
		match self {
			Self::X => [0.9, 0.25, 0.25, 1.0],
			Self::Y => [0.3, 0.85, 0.3, 1.0],
			Self::Z => [0.25, 0.4, 0.95, 1.0],
		}
	}
}

/// One handle of the gizmo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
	pub tool: Mode,
	pub axis: Axis,
}

/// What the gizmo is attached to.
#[derive(Clone)]
pub struct Target {
	pub transform: Transform,
	/// The middle of the model in its own space, zero without a model.
	pub middle: DVec3,
}

impl Target {
	fn rotation(&self) -> DQuat {
		self.transform.orientation.as_dquat()
	}

	/// Where the gizmo stands in the world.
	fn center(&self) -> DVec3 {
		self.transform.position + self.rotation() * (self.transform.scale * self.middle)
	}
}

/// Draws the gizmo of `target`. The `hot` handle is the one under the cursor
/// or being dragged.
pub fn draw(lines: &mut GizmoLines, view: &View, target: &Target, mode: Mode, hot: Option<Handle>) {
	let center = target.center();
	let size = view.scale_at(center);
	let rot = target.rotation();

	for &tool in mode.tools() {
		let (from, to) = mode.reach(tool);
		for axis in Axis::ALL {
			let dir = rot * axis.dir();
			let (a, b) = axis.across();
			let (a, b) = (rot * a, rot * b);
			let color = axis.color(hot == Some(Handle { tool, axis }));
			let (start, tip) = (center + dir * size * from, center + dir * size * to);

			match tool {
				Mode::Move => {
					lines.line(start, tip, color);
					// The arrow head: four lines back from the tip.
					let base = tip - dir * size * 0.15;
					for side in [a, -a, b, -b] {
						lines.line(tip, base + side * size * 0.05, color);
					}
				}
				Mode::Rotate => lines.circle(center, a, b, size, color),
				Mode::Scale => {
					lines.line(start, tip, color);
					let (a, b) = (a * size * 0.05, b * size * 0.05);
					let corners = [tip + a + b, tip + a - b, tip - a - b, tip - a + b];
					for i in 0..4 {
						lines.line(corners[i], corners[(i + 1) % 4], color);
					}
				}
				// Never among the tools: it is the three above.
				Mode::All => {}
			}
		}
	}
}

/// How close to a handle, in device pixels, a click still takes it.
const PICK_PIXELS: f64 = 10.0;

/// Distance from `p` to the segment `a`-`b`.
fn to_segment(p: DVec2, a: DVec2, b: DVec2) -> f64 {
	let ab = b - a;
	let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
	(a + ab * t).distance(p)
}

/// The handle under the cursor, if any; the nearest one wins.
pub fn hit(view: &View, target: &Target, mode: Mode, cursor: DVec2) -> Option<Handle> {
	let center = target.center();
	let size = view.scale_at(center);
	let rot = target.rotation();
	let mut best: Option<(Handle, f64)> = None;

	for &tool in mode.tools() {
		let (from, to) = mode.reach(tool);
		for axis in Axis::ALL {
			let distance = if tool == Mode::Rotate {
				let (a, b) = axis.across();
				let ring: Vec<DVec2> = (0..=32)
					.filter_map(|i| {
						let angle = f64::from(i) / 32.0 * TAU;
						view.project(center + (rot * a * angle.cos() + rot * b * angle.sin()) * size)
					})
					.collect();
				ring.windows(2)
					.map(|pair| to_segment(cursor, pair[0], pair[1]))
					.fold(f64::INFINITY, f64::min)
			} else {
				let dir = rot * axis.dir() * size;
				let (Some(a), Some(b)) = (view.project(center + dir * from), view.project(center + dir * to)) else {
					continue;
				};
				to_segment(cursor, a, b)
			};
			if distance < PICK_PIXELS && best.is_none_or(|(_, nearest)| distance < nearest) {
				best = Some((Handle { tool, axis }, distance));
			}
		}
	}
	best.map(|(handle, _)| handle)
}

/// The value the cursor points at on a handle of `start`: a distance along
/// the axis for move and scale, an angle in the ring for rotate.
fn measure(view: &View, start: &Target, handle: Handle, cursor: DVec2) -> Option<f64> {
	let (center, rot) = (start.center(), start.rotation());
	let dir = rot * handle.axis.dir();
	let (origin, ray) = view.ray(cursor);

	if handle.tool == Mode::Rotate {
		// Where the ray meets the plane of the ring.
		let facing = ray.dot(dir);
		if facing.abs() < 1e-6 {
			return None;
		}
		let t = (center - origin).dot(dir) / facing;
		let point = origin + ray * t - center;
		let (a, b) = handle.axis.across();
		return Some(point.dot(rot * b).atan2(point.dot(rot * a)));
	}

	// The point of the axis line closest to the ray.
	let w = center - origin;
	let b = dir.dot(ray);
	let denom = 1.0 - b * b;
	if denom < 1e-6 {
		return None; // looking straight down the axis
	}
	Some((b * ray.dot(w) - dir.dot(w)) / denom)
}

/// A drag of one handle, from the press to the release.
pub struct Drag {
	pub handle: Handle,
	pub start: Target,
	/// Where the handle was grabbed.
	grab: f64,
	/// For rotate: the last angle and the whole turn so far.
	last: f64,
	turned: f64,
}

impl Drag {
	pub fn begin(view: &View, target: &Target, handle: Handle, cursor: DVec2) -> Option<Self> {
		let grab = measure(view, target, handle, cursor)?;
		Some(Self {
			handle,
			start: target.clone(),
			grab,
			last: grab,
			turned: 0.0,
		})
	}

	/// The transform for where the cursor is now.
	pub fn update(&mut self, view: &View, cursor: DVec2) -> Option<Transform> {
		let now = measure(view, &self.start, self.handle, cursor)?;
		let rot = self.start.rotation();
		let axis = self.handle.axis.dir();
		let mut target = self.start.clone();

		match self.handle.tool {
			Mode::Move => target.transform.position += rot * axis * (now - self.grab),
			Mode::Rotate => {
				// The small step since last time, wrapped into -PI..PI.
				let step = (now - self.last + PI).rem_euclid(TAU) - PI;
				self.last = now;
				self.turned += step;
				let turn = DQuat::from_axis_angle(rot * axis, self.turned);
				target.transform.orientation = (turn * rot).normalize().as_quat();
			}
			Mode::Scale => {
				if self.grab.abs() < 1e-6 {
					return None;
				}
				// Grabbed at `grab`, pulled to `now`: that axis scales by the
				// ratio.
				let factor = (now / self.grab).max(0.01);
				target.transform.scale = self.start.transform.scale * (DVec3::ONE + axis * (factor - 1.0));
			}
			Mode::All => return None,
		}
		if self.handle.tool != Mode::Move {
			// The middle stays where it was.
			target.transform.position += self.start.center() - target.center();
		}
		Some(target.transform)
	}
}
