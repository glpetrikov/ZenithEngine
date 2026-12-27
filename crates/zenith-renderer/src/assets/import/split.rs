//! Cuts a model that reaches far from its origin into parts, each with an
//! origin of its own near its vertices.
//!
//! The GPU works in `f32`. A vertex 100 km from the origin of its model has
//! steps of 8 mm, and the place of the camera in the space of the model has
//! them too: the model shakes when the camera moves. The vertices of a part are
//! counted from the middle of the part, and that middle is an `f64`, so what
//! the GPU adds up is small again.
//!
//! The cut goes along the planes of a grid, and every triangle that crosses one
//! is cut. The parts overlap a little ([`OVERLAP`]): each has a matrix of its
//! own, so the same point of two parts differs in its last digit, and two edges
//! that only touch would let a pixel of the background through now and then.

use std::collections::{BTreeMap, HashMap};

use glam::{DVec3, Vec3};

use super::mesh::{SubMesh, Vertex};

/// A model that stays nearer to its origin than this (in meters, on each axis)
/// is not cut: the steps of an `f32` are half a millimeter there.
pub const LARGE: f32 = 4096.0;

/// The side of a part in meters.
const CELL: f64 = 2048.0;

/// How far a part goes over its border, in meters. The two layers lie in one
/// plane and look the same, so it is seen only on a material that blends: a
/// thin line where it is drawn twice.
const OVERLAP: f64 = 1.0 / 16.0;

/// How many more pieces than triangles the cut may make, about. A model of a
/// few huge triangles gets larger parts instead of millions of pieces.
const ROOM: f64 = 262_144.0;

/// How far from the origin the farthest of `positions` is on an axis, if that
/// is so far that the model is cut.
pub fn too_far(positions: impl Iterator<Item = [f32; 3]>) -> Option<f32> {
	let reach = positions.flatten().map(f32::abs).fold(0.0, f32::max);
	(reach > LARGE && reach.is_finite()).then_some(reach)
}

/// The place of a cell in the grid. The middle of the cell 0, 0, 0 is the
/// origin of the model, so a flat floor at a height of 0 is not cut along.
type Cell = [i64; 3];

#[allow(clippy::cast_possible_truncation)] // the cells grow until there are few
fn cell_of(position: DVec3, side: f64) -> Cell {
	(position / side + 0.5).floor().to_array().map(|at| at as i64)
}

#[allow(clippy::cast_precision_loss)] // see `cell_of`
fn middle_of(cell: Cell, side: f64) -> DVec3 {
	DVec3::from_array(cell.map(|at| at as f64)) * side
}

/// A corner of a piece: where it is in the model, and what else it has.
#[derive(Clone, Copy)]
struct Corner {
	position: DVec3,
	vertex: Vertex,
}

fn position_of(vertex: &Vertex) -> DVec3 {
	Vec3::from_array(vertex.position).as_dvec3()
}

fn between(a: [f32; 3], b: [f32; 3], t: f32) -> Vec3 {
	Vec3::from_array(a).lerp(Vec3::from_array(b), t)
}

/// The point where the edge from `a` to `b` goes through a plane across `axis`.
/// The same for the two directions of the edge, to the last bit.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a share of an edge, a color
fn crossing(a: &Corner, b: &Corner, axis: usize, plane: f64) -> Corner {
	let (a, b) = if a.position.to_array() <= b.position.to_array() {
		(a, b)
	} else {
		(b, a)
	};
	let t = (plane - a.position[axis]) / (b.position[axis] - a.position[axis]);
	let mut position = a.position.lerp(b.position, t);
	position[axis] = plane;
	let (from, to, t) = (&a.vertex, &b.vertex, t as f32);
	let [from_along, to_along] = [from, to].map(|vertex| glam::Vec4::from_array(vertex.tangent));
	let along = from_along.truncate().lerp(to_along.truncate(), t).normalize_or_zero();
	Corner {
		position,
		vertex: Vertex {
			position: [0.0; 3],
			uv: glam::Vec2::from_array(from.uv)
				.lerp(glam::Vec2::from_array(to.uv), t)
				.to_array(),
			normal: between(from.normal, to.normal, t).normalize_or_zero().to_array(),
			// The two ends are of one triangle: its texture is mirrored or not.
			tangent: along.extend(from_along.w).to_array(),
			color: std::array::from_fn(|c| {
				let [a, b] = [from, to].map(|vertex| f32::from(vertex.color[c]));
				(b - a).mul_add(t, a).round() as u8
			}),
		},
	}
}

/// The part of a convex polygon on one side of a plane across `axis`: above it
/// (`sign` 1) or below it (`sign` -1).
fn clip(polygon: &[Corner], axis: usize, plane: f64, sign: f64) -> Vec<Corner> {
	let mut kept = Vec::with_capacity(polygon.len() + 1);
	for (at, corner) in polygon.iter().enumerate() {
		let next = &polygon[(at + 1) % polygon.len()];
		let [here, there] = [corner, next].map(|corner| (corner.position[axis] - plane) * sign);
		if here >= 0.0 {
			kept.push(*corner);
		}
		if here * there < 0.0 {
			kept.push(crossing(corner, next, axis, plane));
		}
	}
	kept
}

/// What of a triangle is in the box that reaches `half` from `middle`. Empty if
/// nothing is.
fn piece_in(triangle: &[Corner; 3], middle: DVec3, half: f64) -> Vec<Corner> {
	let mut piece = triangle.to_vec();
	for axis in 0..3 {
		for sign in [1.0_f64, -1.0] {
			piece = clip(&piece, axis, sign.mul_add(-half, middle[axis]), sign);
			if piece.len() < 3 {
				return Vec::new();
			}
		}
	}
	piece
}

/// The cells from `first` to `last`, both with.
fn cells_between(first: Cell, last: Cell) -> impl Iterator<Item = Cell> {
	(first[0]..=last[0])
		.flat_map(move |x| (first[1]..=last[1]).flat_map(move |y| (first[2]..=last[2]).map(move |z| [x, y, z])))
}

/// The side of the parts: [`CELL`], or twice, four times as much and so on if
/// that would make too many pieces.
#[allow(clippy::cast_precision_loss)] // an estimate
fn side_for(submeshes: &[SubMesh]) -> f64 {
	let mut side = CELL;
	loop {
		let (mut triangles, mut count) = (0.0, 0.0);
		for submesh in submeshes {
			for corners in submesh.indices.as_chunks::<3>().0 {
				let at = corners.map(|index| submesh.vertices.get(index as usize).map_or(DVec3::ZERO, position_of));
				let low = at[0].min(at[1]).min(at[2]);
				let high = at[0].max(at[1]).max(at[2]);
				let cells = (high / side + 0.5).floor() - (low / side + 0.5).floor() + 1.0;
				triangles += 1.0;
				count += cells.element_product();
			}
		}
		// A vertex that is not a number ends it too.
		if count.is_nan() || count <= 2.0f64.mul_add(triangles, ROOM) {
			return side;
		}
		side *= 2.0;
	}
}

/// A part of one mesh being put together.
#[derive(Default)]
struct Part {
	vertices: Vec<Vertex>,
	indices: Vec<u32>,
	/// The vertices of the source that are in it already.
	whole: HashMap<u32, u32>,
	/// The points of the cuts, by their bits.
	made: HashMap<Vec<u32>, u32>,
}

impl Part {
	#[allow(clippy::cast_possible_truncation)] // fewer than the model has, about
	fn add(&mut self, vertex: Vertex) -> u32 {
		self.vertices.push(vertex);
		self.vertices.len() as u32 - 1
	}
}

/// Cuts `submeshes` (of one model) into parts if they reach farther than
/// [`LARGE`] from the origin.
///
/// The meshes of a part have the same [`SubMesh::origin`] and are next to each
/// other. A model that does not reach so far comes back as it is.
pub fn split(submeshes: Vec<SubMesh>) -> Vec<SubMesh> {
	let positions = submeshes
		.iter()
		.flat_map(|submesh| submesh.vertices.iter().map(|vertex| vertex.position));
	if too_far(positions).is_none() {
		return submeshes;
	}
	let side = side_for(&submeshes);
	// By the cell first, so the meshes of a part are together.
	let mut parts: BTreeMap<(Cell, usize), Part> = BTreeMap::new();
	for (number, submesh) in submeshes.iter().enumerate() {
		for &indices in submesh.indices.as_chunks::<3>().0 {
			let [Some(a), Some(b), Some(c)] = indices.map(|index| submesh.vertices.get(index as usize)) else {
				continue;
			};
			let corners = [a, b, c].map(|vertex| Corner {
				position: position_of(vertex),
				vertex: *vertex,
			});
			let [a, b, c] = corners.map(|corner| corner.position);
			let (low, high) = (a.min(b).min(c), a.max(b).max(c));
			let half = side / 2.0 + OVERLAP;
			for cell in cells_between(cell_of(low - OVERLAP, side), cell_of(high + OVERLAP, side)) {
				let middle = middle_of(cell, side);
				if low.cmpge(middle - half).all() && high.cmple(middle + half).all() {
					let part = parts.entry((cell, number)).or_default();
					for (index, corner) in indices.into_iter().zip(&corners) {
						let at = if let Some(at) = part.whole.get(&index) {
							*at
						} else {
							let at = part.add(around(corner, middle));
							part.whole.insert(index, at);
							at
						};
						part.indices.push(at);
					}
					continue;
				}
				let piece = piece_in(&corners, middle, half);
				if piece.is_empty() {
					continue;
				}
				let part = parts.entry((cell, number)).or_default();
				let at: Vec<u32> = piece
					.iter()
					.map(|corner| {
						let vertex = around(corner, middle);
						let bits = bytemuck::cast_slice::<Vertex, u32>(&[vertex]).to_vec();
						if let Some(at) = part.made.get(&bits) {
							return *at;
						}
						let at = part.add(vertex);
						part.made.insert(bits, at);
						at
					})
					.collect();
				for pair in at[1..].windows(2) {
					part.indices.extend([at[0], pair[0], pair[1]]);
				}
			}
		}
	}
	parts
		.into_iter()
		.map(|((cell, number), part)| SubMesh {
			name: submeshes[number].name.clone(),
			origin: middle_of(cell, side),
			vertices: part.vertices,
			indices: part.indices,
			material: submeshes[number].material,
			slot: submeshes[number].slot,
			lod: submeshes[number].lod.clone(),
			..SubMesh::default()
		})
		.collect()
}

/// The vertex of `corner`, counted from `middle`.
fn around(corner: &Corner, middle: DVec3) -> Vertex {
	Vertex {
		position: (corner.position - middle).as_vec3().to_array(),
		..corner.vertex
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn mesh(positions: &[[f32; 3]], indices: Vec<u32>) -> SubMesh {
		SubMesh {
			name: "m".into(),
			origin: DVec3::ZERO,
			vertices: positions
				.iter()
				.map(|&position| Vertex {
					position,
					// Changes evenly over the model.
					uv: [position[0] / 1000.0, position[2] / 1000.0],
					normal: [0.0, 1.0, 0.0],
					..Vertex::default()
				})
				.collect(),
			indices,
			..SubMesh::default()
		}
	}

	/// The corners of every triangle in the space of the model.
	fn triangles(submeshes: &[SubMesh]) -> Vec<[DVec3; 3]> {
		submeshes
			.iter()
			.flat_map(|submesh| {
				submesh
					.indices
					.as_chunks::<3>()
					.0
					.iter()
					.map(|corners| corners.map(|index| position_of(&submesh.vertices[index as usize]) + submesh.origin))
			})
			.collect()
	}

	fn area(triangles: &[[DVec3; 3]]) -> f64 {
		triangles
			.iter()
			.map(|[a, b, c]| (*b - *a).cross(*c - *a).length() / 2.0)
			.sum()
	}

	/// A sheet with hills, of `count` by `count` squares, `side` meters wide.
	fn hills(side: f32, count: u16) -> SubMesh {
		let mut positions = Vec::new();
		let mut indices = Vec::new();
		let row = u32::from(count) + 1;
		for z in 0..=count {
			for x in 0..=count {
				let at = |i: u16| (f32::from(i) / f32::from(count) - 0.5) * side;
				let height = (f32::from(x) * 1.3)
					.sin()
					.mul_add(900.0, (f32::from(z) * 0.7).cos() * 700.0);
				positions.push([at(x), height, at(z)]);
				if x < count && z < count {
					let first = u32::from(z) * row + u32::from(x);
					indices.extend([first, first + row, first + 1, first + 1, first + row, first + row + 1]);
				}
			}
		}
		mesh(&positions, indices)
	}

	#[test]
	fn what_is_too_far_is_noticed() {
		assert_eq!(too_far([[1.0, -4000.0, 3.0], [0.0; 3]].into_iter()), None);
		assert_eq!(
			too_far([[1.0, 2.0, 3.0], [0.0, 0.0, -5000.0]].into_iter()),
			Some(5000.0)
		);
		assert_eq!(
			too_far([[f32::INFINITY, 0.0, 0.0]].into_iter()),
			None,
			"broken, not far"
		);
	}

	#[test]
	fn a_model_that_is_not_far_is_left_as_it_is() {
		let small = vec![hills(8000.0, 5)];
		assert_eq!(split(small.clone()), small);
	}

	#[test]
	fn the_vertices_of_a_part_are_near_its_origin_and_nothing_is_lost() {
		for model in [hills(30_000.0, 7), hills(30_000.0, 90)] {
			let whole = triangles(std::slice::from_ref(&model));
			let parts = split(vec![model]);
			assert!(parts.len() > 150, "{} parts", parts.len());
			for part in &parts {
				for vertex in &part.vertices {
					assert!(
						vertex.position.iter().all(|x| f64::from(x.abs()) <= 1024.001 + OVERLAP),
						"{:?} of the part at {}",
						vertex.position,
						part.origin
					);
					// What changed evenly still does.
					let at = position_of(vertex) + part.origin;
					assert!((f64::from(vertex.uv[0]) - at.x / 1000.0).abs() < 1e-3, "{at}");
					assert!((f64::from(vertex.uv[1]) - at.z / 1000.0).abs() < 1e-3, "{at}");
				}
			}
			let (before, after) = (area(&whole), area(&triangles(&parts)));
			// More by the overlap: a few centimeters every two kilometers.
			assert!(
				(1e-6..1e-3).contains(&(after / before - 1.0)),
				"{before} and {after} square meters"
			);
		}
	}

	#[test]
	fn a_part_has_no_gaps_and_goes_over_its_borders() {
		// The borders of a part, and those of the whole sheet.
		let of_part = |at: f64| (at.abs() - 1024.0 - OVERLAP).abs() < 1e-3;
		let of_sheet = |at: f64| (at.abs() - 15_000.0).abs() < 1e-2;
		let mut borders = 0;
		for part in split(vec![hills(30_000.0, 7)]) {
			// Every edge belongs to two triangles, one for each way along it. A
			// corner that lies in the middle of the edge of another triangle
			// would leave edges with no partner. Only the borders have none.
			let mut edges: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
			for corners in part.indices.as_chunks::<3>().0 {
				let places = corners.map(|index| part.vertices[index as usize].position.map(f32::to_bits));
				for at in 0..3 {
					let (a, b) = (places[at], places[(at + 1) % 3]);
					if a < b {
						*edges.entry((a, b)).or_default() += 1;
					} else if b < a {
						*edges.entry((b, a)).or_default() -= 1;
					}
				}
			}
			for (a, b) in edges.iter().filter(|(_, sum)| **sum != 0).map(|(edge, _)| edge) {
				let [a, b] = [a, b].map(|bits| Vec3::from_array(bits.map(f32::from_bits)).as_dvec3());
				let on = |test: &dyn Fn(f64) -> bool, a: DVec3, b: DVec3| {
					(0..3).any(|axis| test(a[axis]) && test(b[axis]) && (a[axis] - b[axis]).abs() < 1.0)
				};
				let part_border = on(&of_part, a, b);
				borders += i32::from(part_border);
				assert!(
					part_border || on(&of_sheet, a + part.origin, b + part.origin),
					"an open edge from {a} to {b} of the part at {}",
					part.origin
				);
			}
		}
		assert!(borders > 500, "{borders} edges on the borders");
	}

	#[test]
	fn the_meshes_of_a_part_are_together() {
		let parts = split(vec![hills(20_000.0, 9), hills(20_000.0, 9)]);
		let mut seen: Vec<DVec3> = Vec::new();
		for part in &parts {
			if seen.last() != Some(&part.origin) {
				assert!(!seen.contains(&part.origin), "{} comes twice", part.origin);
				seen.push(part.origin);
			}
		}
		assert!(seen.len() * 2 >= parts.len() && seen.len() < parts.len());
	}

	#[test]
	fn a_huge_triangle_gets_larger_parts_and_not_millions_of_them() {
		let far = 4.0e7;
		let parts = split(vec![mesh(
			&[[-far, 0.0, -far], [far, 0.0, -far], [0.0, 0.0, far]],
			vec![0, 2, 1],
		)]);
		assert!((1000..600_000).contains(&parts.len()), "{} parts", parts.len());
	}
}
