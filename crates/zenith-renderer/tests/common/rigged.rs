//! A `.glb` with everything that moves, written by hand: the tests of the
//! importer, of the skinning and of `zenith-animation` share it.
//!
//! An arm 2 m high that stands on the origin, a square column of 0.5 m with a
//! joint at its foot (`Lower`) and one in its middle (`Upper`). As the tools
//! for characters like it, it is in centimeters under an `Armature` that makes
//! them meters. On its tip sits a box (`Hat`) that has no skin and is a child
//! of `Upper`. The morph target `Fat` makes the column 1 m wide.
//!
//! The clips:
//! - `Bend`: `Upper` turns 90 degrees about z in a second (the arm points to
//!   -x), and back in another;
//! - `Walk`: `Armature` goes 2 m along +x in a second, and `Upper` nods;
//! - `Grow`: `Fat` goes from 0 to 1 in a second;
//! - `Jump`: `Lower` is up by 1 m from 0.5 s on, at once.

#![allow(dead_code, clippy::cast_possible_truncation)]

use std::fmt::Write;

/// The heights of the rings of the column, in centimeters.
const RINGS: [f32; 5] = [0.0, 50.0, 100.0, 150.0, 200.0];
/// Half of its width, in centimeters.
const HALF: f32 = 25.0;

#[derive(Default)]
struct Glb {
	bin: Vec<u8>,
	views: Vec<String>,
	accessors: Vec<String>,
}

impl Glb {
	/// An accessor of `values`, `kind` is that of glTF. Returns its number.
	fn floats(&mut self, kind: &str, values: &[f32]) -> usize {
		let size = match kind {
			"SCALAR" => 1,
			"VEC3" => 3,
			"VEC4" => 4,
			_ => 16,
		};
		let mut low = vec![f32::MAX; size];
		let mut high = vec![f32::MIN; size];
		for (at, value) in values.iter().enumerate() {
			low[at % size] = low[at % size].min(*value);
			high[at % size] = high[at % size].max(*value);
		}
		let bytes: Vec<u8> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
		self.add(
			5126,
			kind,
			values.len() / size,
			&bytes,
			&format!(r#","min":{low:?},"max":{high:?}"#),
		)
	}

	fn add(&mut self, component: u32, kind: &str, count: usize, bytes: &[u8], more: &str) -> usize {
		self.views.push(format!(
			r#"{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#,
			self.bin.len(),
			bytes.len()
		));
		self.bin.extend_from_slice(bytes);
		self.bin.resize(self.bin.len().next_multiple_of(4), 0);
		self.accessors.push(format!(
			r#"{{"bufferView":{},"componentType":{component},"count":{count},"type":"{kind}"{more}}}"#,
			self.views.len() - 1
		));
		self.accessors.len() - 1
	}

	fn indices(&mut self, indices: &[u16]) -> usize {
		let bytes: Vec<u8> = indices.iter().flat_map(|index| index.to_le_bytes()).collect();
		self.add(5123, "SCALAR", indices.len(), &bytes, "")
	}

	/// The file, with the rest of its JSON.
	fn finish(self, rest: &str) -> Vec<u8> {
		let mut json = format!(
			r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{}],"accessors":[{}],{rest}}}"#,
			self.bin.len(),
			self.views.join(","),
			self.accessors.join(",")
		);
		while !json.len().is_multiple_of(4) {
			json.push(' ');
		}
		let length = 12 + 8 + json.len() + 8 + self.bin.len();
		let mut file = Vec::with_capacity(length);
		file.extend_from_slice(b"glTF");
		file.extend_from_slice(&2_u32.to_le_bytes());
		file.extend_from_slice(&(length as u32).to_le_bytes());
		file.extend_from_slice(&(json.len() as u32).to_le_bytes());
		file.extend_from_slice(b"JSON");
		file.extend_from_slice(json.as_bytes());
		file.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
		file.extend_from_slice(b"BIN\0");
		file.extend_from_slice(&self.bin);
		file
	}
}

/// The four sides of a square column through `rings`, and a lid on both ends.
/// Positions, normals, indices.
fn column(rings: &[f32], half: f32) -> (Vec<f32>, Vec<f32>, Vec<u16>) {
	let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
	// Counterclockwise as seen from above.
	let corners = [[half, half], [half, -half], [-half, -half], [-half, half]];
	for side in 0..4 {
		let ([ax, az], [bx, bz]) = (corners[side], corners[(side + 1) % 4]);
		let normal = [[1.0, 0.0], [0.0, -1.0], [-1.0, 0.0], [0.0, 1.0]][side];
		let first = (positions.len() / 3) as u16;
		for y in rings {
			positions.extend([ax, *y, az, bx, *y, bz]);
			normals.extend([normal[0], 0.0, normal[1], normal[0], 0.0, normal[1]]);
		}
		for ring in 0..rings.len() as u16 - 1 {
			let at = first + ring * 2;
			indices.extend([at, at + 1, at + 3, at, at + 3, at + 2]);
		}
	}
	for (y, up, order) in [
		(rings[0], -1.0, [0, 2, 1, 0, 3, 2]),
		(rings[rings.len() - 1], 1.0, [0, 1, 2, 0, 2, 3]),
	] {
		let first = (positions.len() / 3) as u16;
		for [x, z] in corners {
			positions.extend([x, y, z]);
			normals.extend([0.0, up, 0.0]);
		}
		indices.extend(order.map(|at| first + at));
	}
	(positions, normals, indices)
}

/// The arm.
pub fn arm() -> Vec<u8> {
	arm_with(false)
}

/// The arm; `lods`: with a second level of detail, `Arm_LOD1`, of its corners
/// alone.
pub fn arm_with(lods: bool) -> Vec<u8> {
	let mut glb = Glb::default();
	let mut meshes = String::new();
	let mut nodes = String::new();
	// The roots of the scene.
	let mut roots = String::from("0,4");
	let levels: &[&[f32]] = if lods {
		&[&RINGS, &[0.0, 100.0, 200.0]]
	} else {
		&[&RINGS]
	};
	for (level, rings) in levels.iter().enumerate() {
		let (positions, normals, indices) = column(rings, HALF);
		let count = positions.len() / 3;
		let (mut joints, mut weights, mut fat) = (Vec::new(), Vec::new(), Vec::new());
		for vertex in positions.as_chunks::<3>().0 {
			let upper = if vertex[1] < 100.0 {
				0.0
			} else if vertex[1] > 100.0 {
				1.0
			} else {
				0.5
			};
			joints.extend([0_u8, 1, 0, 0]);
			weights.extend([1.0 - upper, upper, 0.0, 0.0]);
			fat.extend([vertex[0], 0.0, vertex[2]]);
		}
		let position = glb.floats("VEC3", &positions);
		let normal = glb.floats("VEC3", &normals);
		let joint = glb.add(5121, "VEC4", count, &joints, "");
		let weight = glb.floats("VEC4", &weights);
		let fat = glb.floats("VEC3", &fat);
		let index = glb.indices(&indices);
		let name = if level == 0 && !lods {
			"Arm".to_string()
		} else {
			format!("Arm_LOD{level}")
		};
		let _ = write!(
			meshes,
			r#"{{"name":"{name}","extras":{{"targetNames":["Fat"]}},"weights":[0],"primitives":[{{"attributes":{{"POSITION":{position},"NORMAL":{normal},"JOINTS_0":{joint},"WEIGHTS_0":{weight}}},"indices":{index},"targets":[{{"POSITION":{fat}}}]}}]}},"#
		);
		// The place of the node of a skinned mesh does not count.
		let _ = write!(
			nodes,
			r#",{{"name":"{name}","mesh":{level},"skin":0,"translation":[9,9,9]}}"#
		);
		if level > 0 {
			let _ = write!(roots, ",{}", 4 + level);
		}
	}
	let (positions, normals, indices) = column(&[0.0, 40.0], 20.0);
	let position = glb.floats("VEC3", &positions);
	let normal = glb.floats("VEC3", &normals);
	let index = glb.indices(&indices);
	let hat = levels.len();
	let _ = write!(
		meshes,
		r#"{{"name":"Hat","primitives":[{{"attributes":{{"POSITION":{position},"NORMAL":{normal}}},"indices":{index}}}]}}"#
	);

	// The mesh is in the space of the joints, in centimeters.
	let mut inverse = [0.0_f32; 32];
	for at in [0, 5, 10, 15] {
		inverse[at] = 1.0;
		inverse[16 + at] = 1.0;
	}
	inverse[16 + 13] = -100.0;
	let inverse = glb.floats("MAT4", &inverse);

	let half = std::f32::consts::FRAC_1_SQRT_2;
	let two_seconds = glb.floats("SCALAR", &[0.0, 1.0, 2.0]);
	// As an exporter that counts its frames from 1 has it.
	let a_second = glb.floats("SCALAR", &[0.5, 1.5]);
	let thirds = glb.floats("SCALAR", &[0.0, 0.5, 1.0]);
	let bend = glb.floats("VEC4", &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, half, half, 0.0, 0.0, 0.0, 1.0]);
	let walk = glb.floats("VEC3", &[0.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
	let nod = glb.floats("VEC4", &[0.0, 0.0, 0.0, 1.0, 0.5, 0.0, 0.0, 0.75_f32.sqrt()]);
	let grow = glb.floats("SCALAR", &[0.0, 1.0]);
	let jump = glb.floats("VEC3", &[0.0, 0.0, 0.0, 0.0, 100.0, 0.0, 0.0, 100.0, 0.0]);
	let channel = |sampler: usize, node: usize, path: &str| {
		format!(r#"{{"sampler":{sampler},"target":{{"node":{node},"path":"{path}"}}}}"#)
	};
	let sampler = |input: usize, output: usize, kind: &str| {
		format!(r#"{{"input":{input},"output":{output},"interpolation":"{kind}"}}"#)
	};
	let clip = |name: &str, channels: &[String], samplers: &[String]| {
		format!(
			r#"{{"name":"{name}","channels":[{}],"samplers":[{}]}}"#,
			channels.join(","),
			samplers.join(",")
		)
	};
	let animations = [
		clip(
			"Bend",
			&[channel(0, 2, "rotation")],
			&[sampler(two_seconds, bend, "LINEAR")],
		),
		clip(
			"Walk",
			&[channel(0, 0, "translation"), channel(1, 2, "rotation")],
			&[sampler(a_second, walk, "LINEAR"), sampler(a_second, nod, "LINEAR")],
		),
		clip(
			"Grow",
			&[channel(0, 4, "weights")],
			&[sampler(a_second, grow, "LINEAR")],
		),
		clip(
			"Jump",
			&[channel(0, 1, "translation")],
			&[sampler(thirds, jump, "STEP")],
		),
	];
	// 0 Armature, 1 Lower, 2 Upper, 3 Hat, 4 the arm and 5 its second level.
	glb.finish(&format!(
		r#""scene":0,"scenes":[{{"nodes":[{roots}]}}],"nodes":[{{"name":"Armature","scale":[0.01,0.01,0.01],"children":[1]}},{{"name":"Lower","children":[2]}},{{"name":"Upper","translation":[0,100,0],"children":[3]}},{{"name":"Hat","mesh":{hat},"translation":[0,100,0]}}{nodes}],"meshes":[{meshes}],"skins":[{{"joints":[1,2],"inverseBindMatrices":{inverse}}}],"animations":[{}]"#,
		animations.join(",")
	))
}

/// A figure of square sticks from each joint to the one above it, about
/// `vertices` of them (below 65536), in meters. A joint is its name, the number
/// of the one above it and its place relative to that one; none is turned at
/// rest. The bones of the skin are the joints, in their order. No clips.
pub fn figure(joints: &[(String, Option<usize>, [f32; 3])], vertices: usize) -> Vec<u8> {
	const THICK: f32 = 0.035;
	let mut places: Vec<[f32; 3]> = Vec::new();
	for (_, parent, place) in joints {
		let above = parent.map_or([0.0; 3], |parent| places[parent]);
		places.push(std::array::from_fn(|at| above[at] + place[at]));
	}
	let sticks = joints.iter().filter(|(_, parent, _)| parent.is_some()).count();
	// Eight vertices a ring, and as many for the two ends.
	let rings = (vertices / sticks.max(1) / 8).max(3) - 1;
	let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
	let (mut bones, mut weights) = (Vec::new(), Vec::new());
	for (_, parent, way) in joints {
		let Some(parent) = *parent else {
			continue;
		};
		let length = way.iter().map(|way| way * way).sum::<f32>().sqrt().max(1e-6);
		// The column goes up along the axis the stick is longest on.
		let axis = (0..3)
			.max_by(|a, b| way[*a].abs().total_cmp(&way[*b].abs()))
			.unwrap_or(1);
		let heights: Vec<f32> = (0..rings).map(|ring| ring as f32 / (rings - 1) as f32).collect();
		let (stick, sides, order) = column(&heights, THICK.min(length * 0.4));
		let first = (positions.len() / 3) as u16;
		// The two axes across it, so that the column is not mirrored.
		let (across, over) = ((axis + 2) % 3, (axis + 1) % 3);
		let back = way[axis] < 0.0;
		for (vertex, normal) in stick.as_chunks::<3>().0.iter().zip(sides.as_chunks::<3>().0) {
			let mut position: [f32; 3] = std::array::from_fn(|at| way[at].mul_add(vertex[1], places[parent][at]));
			position[across] += vertex[0];
			position[over] += vertex[2];
			positions.extend(position);
			let mut turned = [0.0; 3];
			turned[across] = normal[0];
			turned[over] = normal[2];
			turned[axis] = if back { -normal[1] } else { normal[1] };
			normals.extend(turned);
			bones.extend([parent as u8, 0, 0, 0]);
			weights.extend([1.0_f32, 0.0, 0.0, 0.0]);
		}
		for corners in order.as_chunks::<3>().0 {
			// `x`, `y`, `z` to `across`, `axis`, `over` is a mirror, and so is
			// a stick that goes back.
			let [a, b, c] = corners.map(|corner| first + corner);
			indices.extend(if back { [a, b, c] } else { [a, c, b] });
		}
	}
	let mut glb = Glb::default();
	let count = positions.len() / 3;
	let position = glb.floats("VEC3", &positions);
	let normal = glb.floats("VEC3", &normals);
	let bone = glb.add(5121, "VEC4", count, &bones, "");
	let weight = glb.floats("VEC4", &weights);
	let index = glb.indices(&indices);
	let mut inverse = Vec::new();
	for [x, y, z] in &places {
		inverse.extend([
			1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -x, -y, -z, 1.0,
		]);
	}
	let inverse = glb.floats("MAT4", &inverse);
	let nodes: Vec<String> = joints
		.iter()
		.enumerate()
		.map(|(at, (name, _, place))| {
			let children: Vec<String> = (0..joints.len())
				.filter(|child| joints[*child].1 == Some(at))
				.map(|child| child.to_string())
				.collect();
			let children = if children.is_empty() {
				String::new()
			} else {
				format!(r#","children":[{}]"#, children.join(","))
			};
			format!(r#"{{"name":"{name}","translation":{place:?}{children}}}"#)
		})
		.collect();
	let numbers: Vec<String> = (0..joints.len()).map(|at| at.to_string()).collect();
	glb.finish(&format!(
		r#""scene":0,"scenes":[{{"nodes":[0,{skin}]}}],"nodes":[{nodes},{{"name":"Figure","mesh":0,"skin":0}}],"meshes":[{{"name":"Figure","primitives":[{{"attributes":{{"POSITION":{position},"NORMAL":{normal},"JOINTS_0":{bone},"WEIGHTS_0":{weight}}},"indices":{index}}}]}}],"skins":[{{"joints":[{joints}],"inverseBindMatrices":{inverse}}}]"#,
		skin = joints.len(),
		nodes = nodes.join(","),
		joints = numbers.join(","),
	))
}
