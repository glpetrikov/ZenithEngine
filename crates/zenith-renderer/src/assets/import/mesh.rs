//! What a model becomes, whatever its source: `MeshData`.

use std::{collections::HashMap, ops::Range};

use glam::{DVec3, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zenith_error::{ZResult, ZenithError};

use super::{
	gltf, obj,
	rig::{Morph, Rig, SkinVertex},
	split,
};
use crate::assets::AssetId;

/// The import settings of a model, kept in its container.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelImport {
	/// What the source is: `obj`, or `glb` (a `.gltf` becomes a `.glb` when
	/// it is imported, so the model is one file).
	pub source_format: String,
	/// Every position is multiplied by it.
	pub scale: f32,
	/// An `.obj` counts `v` from the bottom of the picture, the GPU (and glTF)
	/// from the top.
	pub flip_v: bool,
	/// The material of each mesh of the model, in the order of [`parse`]. The
	/// materials of the source are not read: they became assets of their own
	/// when it was imported.
	pub mesh_materials: Vec<Option<AssetId>>,
	/// How large the model is on the screen when it goes over to its next level
	/// of detail ([`levels`]), as a share of the height of the view: the first
	/// is where level 1 begins. For a model that has levels.
	pub lod_sizes: Vec<f32>,
}

impl Default for ModelImport {
	fn default() -> Self {
		Self::for_format("obj")
	}
}

impl ModelImport {
	/// What suits a source of `format` (`obj` or `glb`).
	pub fn for_format(format: &str) -> Self {
		Self {
			source_format: format.to_ascii_lowercase(),
			scale: 1.0,
			flip_v: format.eq_ignore_ascii_case("obj"),
			mesh_materials: Vec::new(),
			lod_sizes: vec![0.35, 0.15, 0.06, 0.02],
		}
	}
}

/// What the vertex shader reads for every vertex: the position, where the
/// texture is, and the tangent space that a normal map needs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
	pub position: [f32; 3],
	pub uv: [f32; 2],
	pub normal: [f32; 3],
	/// The way `u` grows, across the normal; `w` is 1 or -1, for the third
	/// direction: `cross(normal, tangent) * w` goes up the picture (as glTF has
	/// it).
	pub tangent: [f32; 4],
	/// Linear RGBA, white where the source has none.
	pub color: [u8; 4],
}

/// What a source says about the vertices of a mesh, a list for each thing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Attributes {
	pub positions: Vec<Vec3>,
	/// Zero where there are none.
	pub uvs: Vec<Vec2>,
	/// As many as there are positions, like the lists below.
	pub normals: Option<Vec<Vec3>>,
	pub tangents: Option<Vec<Vec4>>,
	pub colors: Option<Vec<[u8; 4]>>,
}

fn face_normal([a, b, c]: [Vec3; 3]) -> Vec3 {
	(b - a).cross(c - a).normalize_or_zero()
}

impl Attributes {
	/// The mesh with the normals of its faces: a vertex that faces of different
	/// directions share becomes one for each. `indices` are changed to match.
	/// Also gives the vertex each of the new ones was made from.
	#[must_use]
	pub fn flat(&self, indices: &mut [u32]) -> (Self, Vec<u32>) {
		let mut made: HashMap<(u32, [u32; 3]), u32> = HashMap::new();
		let mut flat = Self::default();
		let mut normals = Vec::new();
		let mut colors = Vec::new();
		let mut from = Vec::new();
		for triangle in indices.as_chunks_mut::<3>().0 {
			let corners = triangle.map(|i| self.positions.get(i as usize).copied().unwrap_or_default());
			// Plus zero: -0 and 0 are the same direction.
			let normal = face_normal(corners) + Vec3::ZERO;
			for index in triangle {
				let key = (*index, normal.to_array().map(f32::to_bits));
				*index = *made.entry(key).or_insert_with(|| {
					let at = *index as usize;
					flat.positions.push(self.positions.get(at).copied().unwrap_or_default());
					flat.uvs.push(self.uvs.get(at).copied().unwrap_or_default());
					normals.push(normal);
					from.push(*index);
					colors.extend(self.colors.as_ref().and_then(|colors| colors.get(at)));
					u32::try_from(normals.len() - 1).unwrap_or(u32::MAX)
				});
			}
		}
		flat.normals = Some(normals);
		flat.colors = self.colors.is_some().then_some(colors);
		(flat, from)
	}
}

/// One mesh of a model: one material.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SubMesh {
	pub name: String,
	/// What the positions of the vertices are counted from, in the space of the
	/// model. Zero, but for a model that was cut into parts ([`split`]).
	pub origin: DVec3,
	pub vertices: Vec<Vertex>,
	/// Three per triangle.
	pub indices: Vec<u32>,
	pub material: Option<AssetId>,
	/// Its number in the source: that of its material in
	/// [`ModelImport::mesh_materials`].
	pub slot: usize,
	/// What each vertex follows, in a model that can move ([`Rig`]); empty in
	/// any other.
	pub skin: Vec<SkinVertex>,
	pub morphs: Vec<Morph>,
	/// The level of detail it is, if its thing has several ([`lod_of`]).
	pub lod: Option<Lod>,
}

/// One of the levels of detail of a thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lod {
	/// What the levels are of: the name without its end.
	pub group: String,
	/// 0 is what is seen up close.
	pub level: u8,
}

/// The level of detail a mesh of this name is, as the tools for models write
/// it: `Tree_LOD1` is the level 1 of `tree`. `None`: the name says nothing.
pub fn lod_of(name: &str) -> Option<Lod> {
	let name = name.to_ascii_lowercase();
	let at = name.rfind("_lod")?;
	let rest = name.get(at + 4..)?;
	let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
	// `_LOD1.001` is a copy of it, `_lodge` is something else.
	if rest[digits..].chars().next().is_some_and(char::is_alphanumeric) {
		return None;
	}
	Some(Lod {
		group: name[..at].to_string(),
		level: rest[..digits].parse().ok()?,
	})
}

/// The levels of detail each of `submeshes` is drawn at.
///
/// From its own to the next there is of the same thing. The lowest is also
/// there closer up and the last one is there however far away, so nothing is
/// missing at any level; a mesh without levels is drawn at all of them.
pub fn levels(submeshes: &[SubMesh]) -> Vec<Range<u8>> {
	let of_group = |group: &str| {
		submeshes
			.iter()
			.filter_map(|submesh| submesh.lod.as_ref())
			.filter(move |lod| lod.group == group)
			.map(|lod| lod.level)
			.collect::<Vec<u8>>()
	};
	submeshes
		.iter()
		.map(|submesh| {
			let Some(lod) = &submesh.lod else {
				return 0..u8::MAX;
			};
			let there = of_group(&lod.group);
			let first = if there.iter().any(|level| *level < lod.level) {
				lod.level
			} else {
				0
			};
			let next = there.iter().copied().filter(|level| *level > lod.level).min();
			first..next.unwrap_or(u8::MAX)
		})
		.collect()
}

/// A model, ready for the GPU (or for physics).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
	pub submeshes: Vec<SubMesh>,
	/// How many bones its vertices follow ([`Rig::bones`]); 0: it cannot move.
	pub bones: usize,
	/// How many morph targets it has ([`Rig::morphs`]).
	pub morphs: usize,
	/// [`ModelImport::lod_sizes`].
	pub lod_sizes: Vec<f32>,
}

/// Reads the source of a model. One that reaches kilometers from its origin is
/// cut into parts ([`split`]).
///
/// # Errors
/// `InvalidAsset` for a source of a format that cannot be read, that cannot be
/// read, or that has no triangles.
pub fn parse(source: &[u8], settings: &ModelImport) -> ZResult<MeshData> {
	let whole = parse_whole(source, settings)?;
	Ok(MeshData {
		// What moves is kept whole: a model of kilometers has no skeleton.
		submeshes: if whole.bones == 0 {
			split::split(whole.submeshes)
		} else {
			whole.submeshes
		},
		..whole
	})
}

/// The skeleton, the morph targets and the clips of a source. `None`: nothing
/// in it moves (an `.obj` never does).
///
/// # Errors
/// `InvalidAsset` for a source that cannot be read.
pub fn rig(source: &[u8], settings: &ModelImport) -> ZResult<Option<Rig>> {
	if settings.source_format == "glb" {
		gltf::rig(source, settings)
	} else {
		Ok(None)
	}
}

/// The same with the meshes as the source has them, in the order of
/// [`ModelImport::mesh_materials`].
///
/// # Errors
/// See [`parse`].
pub fn parse_whole(source: &[u8], settings: &ModelImport) -> ZResult<MeshData> {
	let mut data = match settings.source_format.as_str() {
		"obj" => MeshData {
			submeshes: obj::submeshes(source, settings)?,
			..MeshData::default()
		},
		"glb" => gltf::submeshes(source, settings)?.0,
		other => {
			return Err(ZenithError::InvalidAsset(format!(
				"a model from {other:?} cannot be read"
			)));
		}
	};
	data.lod_sizes.clone_from(&settings.lod_sizes);
	for (at, submesh) in data.submeshes.iter_mut().enumerate() {
		submesh.material = settings.mesh_materials.get(at).copied().flatten();
		submesh.slot = at;
	}
	Ok(data)
}

/// The vertices of a mesh, with the tangent space worked out where the source
/// has none. The normals may be missing: then each vertex gets the normal of
/// the triangles around it (see [`Attributes::flat`] for the other way).
pub(crate) fn build_vertices(attributes: &Attributes, indices: &[u32]) -> Vec<Vertex> {
	let Attributes {
		positions,
		uvs,
		normals,
		tangents: given,
		colors,
	} = attributes;
	let count = positions.len();
	let uv = |i: usize| uvs.get(i).copied().unwrap_or(Vec2::ZERO);
	let mut tangents = vec![Vec3::ZERO; count];
	let mut bitangents = vec![Vec3::ZERO; count];
	let mut face_normals = vec![Vec3::ZERO; count];

	// A vertex shared by several triangles gets the sum of their tangent
	// spaces (normalized below), so the light does not break at the edges.
	for &[a, b, c] in indices.as_chunks::<3>().0 {
		let (i0, i1, i2) = (a as usize, b as usize, c as usize);
		let (Some(p0), Some(p1), Some(p2)) = (positions.get(i0), positions.get(i1), positions.get(i2)) else {
			continue;
		};
		let delta_pos1 = *p1 - *p0;
		let delta_pos2 = *p2 - *p0;
		let face_normal = delta_pos1.cross(delta_pos2);
		for i in [i0, i1, i2] {
			face_normals[i] += face_normal;
		}

		// Solving   delta_pos = delta_uv.x * tangent + delta_uv.y * bitangent
		// for the tangent and the bitangent.
		let delta_uv1 = uv(i1) - uv(i0);
		let delta_uv2 = uv(i2) - uv(i0);
		let det = delta_uv1.x.mul_add(delta_uv2.y, -(delta_uv1.y * delta_uv2.x));
		if det.abs() < f32::EPSILON {
			continue;
		}
		let r = 1.0 / det;
		let tangent = (delta_pos1 * delta_uv2.y - delta_pos2 * delta_uv1.y) * r;
		// Negated: the picture counts `y` downwards, a normal map (OpenGL
		// style) has its green channel pointing up.
		let bitangent = (delta_pos2 * delta_uv1.x - delta_pos1 * delta_uv2.x) * -r;
		for i in [i0, i1, i2] {
			tangents[i] += tangent;
			bitangents[i] += bitangent;
		}
	}

	(0..count)
		.map(|i| {
			let normal = normals
				.as_ref()
				.and_then(|normals| normals.get(i).copied())
				.unwrap_or_else(|| face_normals[i].normalize_or_zero());
			let given = given.as_ref().and_then(|given| given.get(i).copied());
			let tangent = given.filter(|given| given.truncate() != Vec3::ZERO).unwrap_or_else(|| {
				let along = tangents[i] - normal * normal.dot(tangents[i]);
				let tangent = along.normalize_or_zero();
				if tangent == Vec3::ZERO {
					// No texture to follow (or a degenerate one): any direction
					// across the normal will do.
					let helper = if normal.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
					return normal.cross(helper).normalize_or_zero().extend(1.0);
				}
				let up = normal.cross(tangent).dot(bitangents[i]);
				tangent.extend(if up < 0.0 { -1.0 } else { 1.0 })
			});
			Vertex {
				position: positions[i].to_array(),
				uv: uv(i).to_array(),
				normal: normal.to_array(),
				tangent: tangent.to_array(),
				color: colors
					.as_ref()
					.and_then(|colors| colors.get(i).copied())
					.unwrap_or([255; 4]),
			}
		})
		.collect()
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;

	pub fn approx(a: [f32; 3], b: [f32; 3]) -> bool {
		a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
	}

	#[test]
	fn a_source_of_another_format_is_refused() {
		let fbx = ModelImport::for_format("fbx");
		assert!(parse(b"anything", &fbx).is_err());
		assert!(parse(b"not a glb", &ModelImport::for_format("glb")).is_err());
	}

	/// Two triangles with a common edge, like a roof.
	fn roof() -> (Attributes, Vec<u32>) {
		let positions = [[0.0, 1.0, 0.0], [0.0, 1.0, -1.0], [-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
		let attributes = Attributes {
			positions: positions.map(Vec3::from_array).to_vec(),
			..Attributes::default()
		};
		(attributes, vec![0, 1, 2, 0, 3, 1])
	}

	#[test]
	fn a_flat_mesh_has_the_normals_of_its_faces() {
		let (roof, mut indices) = roof();
		let smooth = build_vertices(&roof, &indices);
		assert!(approx(smooth[0].normal, [0.0, 1.0, 0.0]), "between the two: {smooth:?}");

		let flat = roof.flat(&mut indices).0;
		let vertices = build_vertices(&flat, &indices);
		assert_eq!(vertices.len(), 6, "nothing is shared over the edge");
		let half = std::f32::consts::FRAC_1_SQRT_2;
		for (triangle, x) in indices.as_chunks::<3>().0.iter().zip([-half, half]) {
			for &corner in triangle {
				let normal = vertices[corner as usize].normal;
				assert!(approx(normal, [x, half, 0.0]), "{normal:?}");
			}
		}
	}

	#[test]
	fn a_flat_face_of_two_triangles_shares_its_vertices() {
		let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
		let square = Attributes {
			positions: positions.map(Vec3::from_array).to_vec(),
			..Attributes::default()
		};
		let mut indices = vec![0, 1, 2, 0, 2, 3];
		assert_eq!(square.flat(&mut indices).0.positions.len(), 4);
		assert_eq!(indices, [0, 1, 2, 0, 2, 3]);
	}

	#[test]
	fn the_tangent_follows_the_texture_and_knows_a_mirrored_one() {
		let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
		for (mirror, along) in [(1.0, 1.0), (-1.0, -1.0)] {
			let mesh = Attributes {
				positions: positions.map(Vec3::from_array).to_vec(),
				// The picture counts v from the top.
				uvs: [[0.0, 1.0], [mirror, 1.0], [mirror, 0.0]]
					.map(Vec2::from_array)
					.to_vec(),
				..Attributes::default()
			};
			for vertex in build_vertices(&mesh, &[0, 1, 2]) {
				assert_eq!(vertex.tangent, [along, 0.0, 0.0, mirror]);
			}
		}
	}

	#[test]
	fn the_v_is_flipped_for_an_obj_only() {
		assert!(ModelImport::for_format("OBJ").flip_v);
		assert!(!ModelImport::for_format("glb").flip_v);
	}
}
