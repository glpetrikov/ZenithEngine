//! Models on the GPU: one vertex buffer and one index buffer for all the
//! meshes of a model.

use std::ops::Range;

use glam::{DVec3, Vec3};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::skins::GpuSkin;
use crate::assets::{
	AssetId,
	import::mesh::{MeshData, Vertex, levels},
};

/// One mesh of a model: a range of its index buffer, drawn with one material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuSubMesh {
	pub name: String,
	/// What to give `draw_indexed`.
	pub indices: Range<u32>,
	/// Where its vertices start in the vertex buffer.
	pub base_vertex: i32,
	/// The material its file has for it.
	pub material: Option<AssetId>,
	/// Its number among the parts of the model that have a material.
	pub slot: usize,
}

/// The meshes of a model whose vertices are counted from the same origin and
/// that are drawn at the same levels of detail.
///
/// A model has one part, but for one that was cut ([`split`](crate::assets::import::split)) and one with
/// levels. Each part is drawn with a matrix of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuPart {
	/// In the space of the model.
	pub origin: DVec3,
	/// Its meshes in [`GpuMesh::submeshes`].
	pub submeshes: Range<usize>,
	/// The box around its vertices, counted from `origin`.
	pub bounds: Bounds,
	/// The levels of detail it is drawn at.
	pub levels: Range<u8>,
}

/// A model on the GPU.
#[derive(Debug)]
pub struct GpuMesh {
	pub vertices: wgpu::Buffer,
	pub indices: wgpu::Buffer,
	pub submeshes: Vec<GpuSubMesh>,
	pub parts: Vec<GpuPart>,
	/// The box around the whole model: its smallest and its largest corner.
	pub bounds: Bounds,
	/// What its vertices follow, if it can move.
	pub skin: Option<GpuSkin>,
	/// Below which share of the height of the view each level after the first
	/// begins.
	pub lod_sizes: Vec<f32>,
	bytes: u64,
}

impl GpuMesh {
	/// How the vertex shader reads a [`Vertex`]: `@location(0)` the position,
	/// `1` the uv, `2` the normal, `3` the tangent (`w`: the side of the third
	/// direction), `4` the color.
	pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Vertex>() as wgpu::BufferAddress,
		step_mode: wgpu::VertexStepMode::Vertex,
		attributes: &wgpu::vertex_attr_array![
			0 => Float32x3,
			1 => Float32x2,
			2 => Float32x3,
			3 => Float32x4,
			4 => Unorm8x4,
		],
	};

	/// The same vertices without the tangent and the color, for a shader that
	/// has something else at `@location(3)`.
	pub const SHAPE_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x3],
		..Self::LAYOUT
	};

	pub const INDEX_FORMAT: wgpu::IndexFormat = wgpu::IndexFormat::Uint32;

	/// Puts `mesh` on the GPU.
	///
	/// # Errors
	/// `InvalidAsset` for a model with no triangles (the GPU refuses an empty
	/// buffer), or one too big to be counted in `u32`.
	pub fn upload(device: &wgpu::Device, label: &str, mesh: &MeshData) -> ZResult<Self> {
		let too_big = || ZenithError::InvalidAsset(format!("{label}: the model is too big"));
		let mut vertices: Vec<Vertex> = Vec::new();
		let mut indices: Vec<u32> = Vec::new();
		let mut submeshes = Vec::new();
		let mut parts: Vec<GpuPart> = Vec::new();
		for (submesh, levels) in mesh.submeshes.iter().zip(levels(&mesh.submeshes)) {
			if submesh.indices.is_empty() {
				continue;
			}
			let first = u32::try_from(indices.len()).map_err(|_| too_big())?;
			let base_vertex = i32::try_from(vertices.len()).map_err(|_| too_big())?;
			vertices.extend_from_slice(&submesh.vertices);
			indices.extend_from_slice(&submesh.indices);
			let end = u32::try_from(indices.len()).map_err(|_| too_big())?;
			let (at, bounds) = (submeshes.len(), bounds_of(&submesh.vertices));
			match parts.last_mut() {
				Some(part) if part.origin == submesh.origin && part.levels == levels => {
					part.submeshes.end = at + 1;
					part.bounds = around_both(part.bounds, bounds);
				}
				_ => parts.push(GpuPart {
					origin: submesh.origin,
					submeshes: at..at + 1,
					bounds,
					levels,
				}),
			}
			submeshes.push(GpuSubMesh {
				name: submesh.name.clone(),
				indices: first..end,
				base_vertex,
				material: submesh.material,
				slot: submesh.slot,
			});
		}
		if submeshes.is_empty() || vertices.is_empty() {
			return Err(ZenithError::InvalidAsset(format!(
				"{label}: the model has no triangles"
			)));
		}
		let skin = GpuSkin::upload(device, label, mesh, &parts);
		let mut gpu = Self::from_buffers(device, label, &vertices, &indices, submeshes, parts);
		gpu.bytes += skin.as_ref().map_or(0, GpuSkin::bytes);
		gpu.skin = skin;
		gpu.lod_sizes.clone_from(&mesh.lod_sizes);
		Ok(gpu)
	}

	/// The buffers of `vertices` and `indices`, which must not be empty.
	pub(crate) fn from_buffers(
		device: &wgpu::Device,
		label: &str,
		vertices: &[Vertex],
		indices: &[u32],
		submeshes: Vec<GpuSubMesh>,
		parts: Vec<GpuPart>,
	) -> Self {
		let bounds = parts
			.iter()
			.map(|part| {
				let place = |corner| (part.origin + Vec3::from_array(corner).as_dvec3()).as_vec3().to_array();
				(place(part.bounds.0), place(part.bounds.1))
			})
			.reduce(around_both)
			.unwrap_or_default();
		let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some(&format!("{label} vertices")),
			contents: bytemuck::cast_slice(vertices),
			// Storage: the debug view of the triangles reads them by hand.
			usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
		});
		let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some(&format!("{label} indices")),
			contents: bytemuck::cast_slice(indices),
			usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE,
		});
		Self {
			bytes: vertices.size() + indices.size(),
			vertices,
			indices,
			submeshes,
			parts,
			bounds,
			skin: None,
			lod_sizes: Vec::new(),
		}
	}

	/// The meshes a batch draws; none if there are no such ones.
	pub fn drawn(&self, submeshes: &Range<u32>) -> &[GpuSubMesh] {
		self.submeshes
			.get(submeshes.start as usize..submeshes.end as usize)
			.unwrap_or_default()
	}

	/// `part` cut where the material changes: each material with the meshes
	/// that follow each other and have it.
	#[allow(clippy::cast_possible_truncation)] // a model has far fewer than 2^32 meshes
	pub fn by_material(&self, part: &GpuPart, material: impl Fn(&GpuSubMesh) -> AssetId) -> Vec<(AssetId, Range<u32>)> {
		let mut runs: Vec<(AssetId, Range<u32>)> = Vec::with_capacity(1);
		for at in part.submeshes.clone() {
			let Some(submesh) = self.submeshes.get(at) else {
				break;
			};
			let (of, at) = (material(submesh), at as u32);
			match runs.last_mut() {
				Some((last, run)) if *last == of => run.end = at + 1,
				_ => runs.push((of, at..at + 1)),
			}
		}
		runs
	}

	/// Whether there is more than one level of detail.
	pub fn has_levels(&self) -> bool {
		self.parts.iter().any(|part| part.levels != (0..u8::MAX))
	}

	/// What it takes of the memory of the GPU.
	pub const fn bytes(&self) -> u64 {
		self.bytes
	}
}

/// The smallest and the largest corner of a box.
pub type Bounds = ([f32; 3], [f32; 3]);

/// The smallest box that holds two boxes.
pub fn around_both(a: Bounds, b: Bounds) -> Bounds {
	let axis = |at: usize| (a.0[at].min(b.0[at]), a.1[at].max(b.1[at]));
	let axes = [axis(0), axis(1), axis(2)];
	(axes.map(|(low, _)| low), axes.map(|(_, high)| high))
}

/// The smallest box that holds every vertex.
pub(crate) fn bounds_of(vertices: &[Vertex]) -> ([f32; 3], [f32; 3]) {
	let mut min = [f32::MAX; 3];
	let mut max = [f32::MIN; 3];
	for vertex in vertices {
		for axis in 0..3 {
			min[axis] = min[axis].min(vertex.position[axis]);
			max[axis] = max[axis].max(vertex.position[axis]);
		}
	}
	(min, max)
}
