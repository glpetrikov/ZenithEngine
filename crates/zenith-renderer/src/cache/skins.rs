//! Models that move, on the GPU.
//!
//! A model with bones has what its vertices follow beside them ([`GpuSkin`],
//! one for all who use the model). Each entity that shows it in a
//! [`Pose`] has a vertex buffer of its own ([`PosedMesh`]), laid out like that
//! of the model: a compute pass writes it once a frame, and every pass that
//! draws the entity (the depth, the shadows, the lit one) binds it in place of
//! the other. The places of the vertices the frame before are kept as well, for
//! the velocity.
//!
//! An entity whose pose stays the same costs nothing.

use std::sync::Arc;

use bevy_ecs::entity::Entity;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use super::{
	ComputeKey, GpuCache, LayoutId,
	meshes::{Bounds, GpuMesh, GpuPart, around_both},
};
use crate::{
	assets::{
		AssetId,
		import::{
			mesh::{MeshData, SubMesh, Vertex},
			rig::MorphDelta,
		},
	},
	components::Pose,
	prepare::culling::transformed_box,
	shaders,
	timing::Recorder,
};

/// The threads of a workgroup of `skin.wesl`.
const GROUP: u32 = 64;

/// What is around the vertices of a part that follow the same bone, and how far
/// the morph targets can take them.
#[derive(Clone, Debug, Default, PartialEq)]
struct PartReach {
	bones: Vec<(usize, Bounds)>,
	/// The number of the target, and the furthest it moves a vertex along each
	/// axis.
	morphs: Vec<(usize, Vec3)>,
}

/// What the vertices of a model follow.
#[derive(Debug)]
pub struct GpuSkin {
	followed: wgpu::Buffer,
	morphs: wgpu::Buffer,
	vertices: u32,
	bones: usize,
	targets: usize,
	/// By the number of the part.
	parts: Vec<PartReach>,
}

impl GpuSkin {
	/// `None` for a model that cannot move, or that is too large for it.
	pub(super) fn upload(device: &wgpu::Device, label: &str, mesh: &MeshData, parts: &[GpuPart]) -> Option<Self> {
		if mesh.bones == 0 {
			return None;
		}
		let drawn: Vec<&SubMesh> = mesh
			.submeshes
			.iter()
			.filter(|submesh| !submesh.indices.is_empty())
			.collect();
		if drawn.iter().any(|submesh| submesh.skin.len() != submesh.vertices.len()) {
			zenith_log::warn!("{label}: not every vertex follows a bone, it is drawn as it stands");
			return None;
		}
		let vertices: usize = drawn.iter().map(|submesh| submesh.vertices.len()).sum();
		let limits = device.limits();
		let most = u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(GROUP);
		let bytes = (vertices * size_of::<Vertex>()) as u64;
		if vertices as u64 > most || bytes > limits.max_storage_buffer_binding_size {
			zenith_log::warn!("{label}: a model of {vertices} vertices is too large to move, it is drawn as it stands");
			return None;
		}
		let followed: Vec<u8> = drawn
			.iter()
			.flat_map(|submesh| bytemuck::cast_slice(&submesh.skin).iter().copied())
			.collect();
		let buffer = |what: &str, contents: &[u8]| {
			device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some(&format!("{label} {what}")),
				contents,
				usage: wgpu::BufferUsages::STORAGE,
			})
		};
		let morphs = morph_words(&drawn);
		Some(Self {
			followed: buffer("skin", &followed),
			morphs: buffer("morph targets", bytemuck::cast_slice(&morphs)),
			vertices: u32::try_from(vertices).ok()?,
			bones: mesh.bones,
			targets: mesh.morphs,
			parts: parts
				.iter()
				.map(|part| reach_of(drawn.get(part.submeshes.clone()).unwrap_or_default()))
				.collect(),
		})
	}

	/// Whether `pose` is one of this model.
	fn fits(&self, pose: &Pose) -> bool {
		pose.bones.len() == self.bones && pose.morphs.len() == self.targets
	}

	pub(super) fn bytes(&self) -> u64 {
		self.followed.size() + self.morphs.size()
	}
}

/// The morph targets as `skin.wesl` reads them: where the entries of each
/// vertex begin, then the entries, only for the vertices a target moves.
#[allow(clippy::cast_possible_truncation)] // fewer than the bytes of a buffer
fn morph_words(submeshes: &[&SubMesh]) -> Vec<u32> {
	if submeshes.iter().all(|submesh| submesh.morphs.is_empty()) {
		// A buffer cannot be empty.
		return vec![0; 4];
	}
	let mut starts: Vec<u32> = Vec::new();
	let mut entries: Vec<u32> = Vec::new();
	let mut count = 0_u32;
	for submesh in submeshes {
		for vertex in 0..submesh.vertices.len() {
			starts.push(count);
			for morph in &submesh.morphs {
				let delta = morph.deltas.get(vertex).copied().unwrap_or_default();
				if delta == MorphDelta::default() {
					continue;
				}
				entries.push(morph.target as u32);
				entries.extend(delta.position.to_array().map(f32::to_bits));
				entries.extend(delta.normal.to_array().map(f32::to_bits));
				count += 1;
			}
		}
	}
	starts.push(count);
	starts.extend(entries);
	starts
}

fn reach_of(submeshes: &[&SubMesh]) -> PartReach {
	let mut bones: Vec<Option<Bounds>> = Vec::new();
	let mut morphs: Vec<(usize, Vec3)> = Vec::new();
	for submesh in submeshes {
		for (vertex, skin) in submesh.vertices.iter().zip(&submesh.skin) {
			for (bone, weight) in skin.bones.iter().zip(skin.weights) {
				if weight == 0 {
					continue;
				}
				let bone = usize::from(*bone);
				if bones.len() <= bone {
					bones.resize(bone + 1, None);
				}
				let point = (vertex.position, vertex.position);
				bones[bone] = Some(bones[bone].map_or(point, |bounds| around_both(bounds, point)));
			}
		}
		for morph in &submesh.morphs {
			let furthest = morph
				.deltas
				.iter()
				.fold(Vec3::ZERO, |most, delta| most.max(delta.position.abs()));
			match morphs.iter_mut().find(|(target, _)| *target == morph.target) {
				Some((_, most)) => *most = most.max(furthest),
				None => morphs.push((morph.target, furthest)),
			}
		}
	}
	PartReach {
		bones: bones
			.into_iter()
			.enumerate()
			.filter_map(|(bone, bounds)| Some((bone, bounds?)))
			.collect(),
		morphs,
	}
}

impl PartReach {
	/// The box around the part in `pose`. A vertex is between the places its
	/// bones would put it, so it is inside the box around the boxes of the
	/// bones.
	fn bounds(&self, pose: &Pose) -> Bounds {
		let away: Vec3 = self
			.morphs
			.iter()
			.map(|(target, most)| *most * pose.morphs.get(*target).map_or(0.0, |weight| weight.abs()))
			.sum();
		self.bones
			.iter()
			.map(|(bone, (low, high))| {
				let low = (Vec3::from_array(*low) - away).to_array();
				let high = (Vec3::from_array(*high) + away).to_array();
				let matrix = pose.bones.get(*bone).copied().unwrap_or(Mat4::IDENTITY);
				let (center, half) = transformed_box(matrix, (low, high));
				((center - half).to_array(), (center + half).to_array())
			})
			.reduce(around_both)
			.unwrap_or_default()
	}
}

/// `Params` of `skin.wesl`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
	vertices: u32,
	bones: u32,
	targets: u32,
	fresh: u32,
}

/// A model in the pose of one entity.
#[derive(Debug)]
pub struct PosedMesh {
	model: AssetId,
	/// The vertices of the model it was made from: another buffer is another
	/// model (its file changed).
	source: wgpu::Buffer,
	/// The vertices to draw, laid out like those of the model.
	pub vertices: wgpu::Buffer,
	/// Where each vertex was the frame before (three `f32`).
	pub before: wgpu::Buffer,
	palette: wgpu::Buffer,
	params: wgpu::Buffer,
	group: wgpu::BindGroup,
	groups: u32,
	pose: Pose,
	/// Nothing was written yet.
	fresh: bool,
	/// The pose is not that of the frame before.
	moving: bool,
	/// The vertices have to be written this frame.
	due: bool,
	/// The box around each part.
	pub parts: Vec<Bounds>,
	/// The box around all of it.
	pub bounds: Bounds,
}

impl PosedMesh {
	/// How the depth pre-pass reads [`before`](Self::before): `@location(3)`,
	/// where the tangent of a vertex is in the passes that need it.
	pub const BEFORE_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: 12,
		step_mode: wgpu::VertexStepMode::Vertex,
		attributes: &wgpu::vertex_attr_array![3 => Float32x3],
	};

	/// Whether the vertices moved since the frame before.
	pub const fn is_moving(&self) -> bool {
		self.moving
	}
}

/// The bones as rows, then the weights of the morph targets.
fn palette_of(pose: &Pose) -> Vec<[f32; 4]> {
	let mut palette = Vec::with_capacity(pose.bones.len() * 3 + pose.morphs.len().div_ceil(4));
	for bone in pose.bones.iter() {
		palette.extend([bone.row(0), bone.row(1), bone.row(2)].map(|row| row.to_array()));
	}
	for four in pose.morphs.chunks(4) {
		palette.push(std::array::from_fn(|at| four.get(at).copied().unwrap_or(0.0)));
	}
	palette
}

fn same(a: &Pose, b: &Pose) -> bool {
	Arc::ptr_eq(&a.bones, &b.bones) && Arc::ptr_eq(&a.morphs, &b.morphs)
}

fn layout_of(cache: &mut GpuCache) -> LayoutId {
	let entry = |binding, ty, size| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::COMPUTE,
		ty: wgpu::BindingType::Buffer {
			ty,
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(size),
		},
		count: None,
	};
	let read = wgpu::BufferBindingType::Storage { read_only: true };
	let write = wgpu::BufferBindingType::Storage { read_only: false };
	cache.layout(&[
		entry(0, wgpu::BufferBindingType::Uniform, size_of::<Params>() as u64),
		entry(1, read, 4),
		entry(2, read, 16),
		entry(3, read, 16),
		entry(4, read, 4),
		entry(5, write, 4),
		entry(6, write, 4),
	])
}

impl GpuCache {
	/// The entity shows the model `id` in `pose` this frame. A model that is
	/// not loaded yet, that cannot move, or that has other bones than the pose
	/// is drawn as it stands.
	pub fn pose_mesh(&mut self, entity: Entity, id: AssetId, pose: &Pose) {
		let fits = self
			.mesh(id)
			.and_then(|mesh| Some((mesh, mesh.skin.as_ref()?)))
			.filter(|(_, skin)| skin.fits(pose))
			.map(|(mesh, _)| mesh.vertices.clone());
		let Some(source) = fits else {
			self.posed.remove(&entity);
			return;
		};
		let known = self
			.posed
			.get(&entity)
			.is_some_and(|posed| posed.model == id && posed.source == source);
		if !known {
			let Some(posed) = self.new_posed(id, pose) else {
				return;
			};
			self.posed.insert(entity, posed);
		}
		let Some(skin) = self.meshes.get(&id).and_then(|entry| match &entry.slot {
			super::Slot::Ready(mesh) => mesh.skin.as_ref(),
			_ => None,
		}) else {
			return;
		};
		let Some(posed) = self.posed.get_mut(&entity) else {
			return;
		};
		let stays = same(&posed.pose, pose);
		// Nothing reads the places of the frame before while a pose stays: a
		// body that is moved every few frames is written in those alone.
		posed.moving = !stays;
		if stays && !posed.fresh {
			return;
		}
		posed.parts = skin.parts.iter().map(|part| part.bounds(pose)).collect();
		posed.bounds = posed.parts.iter().copied().reduce(around_both).unwrap_or_default();
		posed.pose = pose.clone();
		self.queue
			.write_buffer(&posed.palette, 0, bytemuck::cast_slice(&palette_of(pose)));
		let params = Params {
			vertices: skin.vertices,
			bones: u32::try_from(skin.bones).unwrap_or(0),
			targets: u32::try_from(skin.targets).unwrap_or(0),
			fresh: u32::from(posed.fresh),
		};
		self.queue.write_buffer(&posed.params, 0, bytemuck::bytes_of(&params));
		posed.due = true;
	}

	fn new_posed(&mut self, id: AssetId, pose: &Pose) -> Option<PosedMesh> {
		let layout = layout_of(self);
		let layout = self.get_layout(layout)?.clone();
		let mesh = self.mesh(id)?;
		let skin = mesh.skin.as_ref()?;
		let buffer = |label, size: u64, usage| {
			self.device.create_buffer(&wgpu::BufferDescriptor {
				label: Some(label),
				size,
				usage,
				mapped_at_creation: false,
			})
		};
		let drawn = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE;
		let vertices = buffer("Zenith Posed Vertices", mesh.vertices.size(), drawn);
		let before = buffer("Zenith Vertices Before", u64::from(skin.vertices) * 12, drawn);
		let palette = buffer(
			"Zenith Pose",
			(palette_of(pose).len() * 16) as u64,
			wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
		);
		let params = buffer(
			"Zenith Skin",
			size_of::<Params>() as u64,
			wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
		);
		let bound = [
			&params,
			&mesh.vertices,
			&skin.followed,
			&palette,
			&skin.morphs,
			&vertices,
			&before,
		];
		let entries: Vec<wgpu::BindGroupEntry<'_>> = (0..)
			.zip(bound)
			.map(|(binding, buffer)| wgpu::BindGroupEntry {
				binding,
				resource: buffer.as_entire_binding(),
			})
			.collect();
		let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("Zenith Skin"),
			layout: &layout,
			entries: &entries,
		});
		Some(PosedMesh {
			model: id,
			source: mesh.vertices.clone(),
			vertices,
			before,
			palette,
			params,
			group,
			groups: skin.vertices.div_ceil(GROUP),
			pose: pose.clone(),
			fresh: true,
			moving: false,
			due: false,
			parts: Vec::new(),
			bounds: Bounds::default(),
		})
	}

	/// Lets go of the poses of the entities `keep` does not name.
	pub fn retain_posed(&mut self, keep: impl Fn(Entity) -> bool) {
		self.posed.retain(|entity, _| keep(*entity));
	}

	/// The model of `entity` in its pose, if it has one.
	pub fn posed(&self, entity: Entity) -> Option<&PosedMesh> {
		self.posed.get(&entity)
	}

	/// The vertices `mesh` is drawn with, in the pose of the entity `posed` if
	/// there is one.
	pub fn vertices_of<'a>(&'a self, mesh: &'a GpuMesh, posed: Option<Entity>) -> &'a wgpu::Buffer {
		posed
			.and_then(|entity| self.posed(entity))
			.map_or(&mesh.vertices, |posed| &posed.vertices)
	}

	/// Sets the vertices ([`vertices_of`](Self::vertices_of), slot 0) and the
	/// indices of `mesh`.
	pub fn bind_mesh(&self, pass: &mut wgpu::RenderPass<'_>, mesh: &GpuMesh, posed: Option<Entity>) {
		pass.set_vertex_buffer(0, self.vertices_of(mesh, posed).slice(..));
		pass.set_index_buffer(mesh.indices.slice(..), GpuMesh::INDEX_FORMAT);
	}

	/// How many entities have a pose, and of how many the vertices were written
	/// in the frame drawn last.
	pub fn posed_count(&self) -> (usize, usize) {
		(self.posed.len(), self.poses_written)
	}

	/// Writes the vertices of the poses of this frame. Before anything is
	/// drawn.
	pub fn record_poses(&mut self, encoder: &mut wgpu::CommandEncoder, mut timer: Option<&mut Recorder>) {
		self.poses_written = 0;
		if self.posed.values().all(|posed| !posed.due) {
			return;
		}
		let Some(shader) = self.named_shader(shaders::SKIN) else {
			return;
		};
		let layout = layout_of(self);
		let pipeline = self.compute_pipeline(&ComputeKey {
			shader,
			entry: "main",
			layouts: vec![layout],
		});
		let Some(pipeline) = self.pipelines.get_compute_pipeline(pipeline) else {
			return;
		};
		if let Some(timer) = &mut timer {
			timer.start(encoder);
		}
		let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
			label: Some("skinning"),
			timestamp_writes: None,
		});
		pass.set_pipeline(pipeline);
		for posed in self.posed.values_mut().filter(|posed| posed.due) {
			pass.set_bind_group(0, &posed.group, &[]);
			pass.dispatch_workgroups(posed.groups, 1, 1);
			posed.due = false;
			posed.fresh = false;
			self.poses_written += 1;
		}
		drop(pass);
		if let Some(timer) = timer {
			timer.end(encoder, "zenith.skinning");
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		assets::import::{
			mesh::{ModelImport, parse, rig},
			rig::Rig,
		},
		rigged,
	};

	fn arm() -> zenith_error::ZResult<(MeshData, Rig)> {
		let settings = ModelImport::for_format("glb");
		let glb = rigged::arm();
		let rig = rig(&glb, &settings)?.ok_or_else(|| zenith_error::ZenithError::Other("a rig".into()))?;
		Ok((parse(&glb, &settings)?, rig))
	}

	#[test]
	fn a_box_goes_with_the_bones_and_the_morph_targets() -> zenith_error::ZResult<()> {
		let (data, rig) = arm()?;
		let reach = reach_of(&data.submeshes.iter().collect::<Vec<_>>());
		let mut joints = rig.rest();
		let mut pose = Pose {
			bones: rig.bones.iter().map(|bone| bone.matrix(&joints)).collect(),
			morphs: Arc::new([0.0]),
		};
		let near = |a: [f32; 3], b: [f32; 3]| {
			let (a, b) = (Vec3::from_array(a), Vec3::from_array(b));
			assert!((a - b).length() < 1e-4, "{a} is not {b}");
		};
		// The column of 2 m and the hat on it.
		near(reach.bounds(&pose).0, [-0.25, 0.0, -0.25]);
		near(reach.bounds(&pose).1, [0.25, 2.4, 0.25]);
		// Twice as wide, and as wide as that everywhere: the hat too.
		pose.morphs = Arc::new([1.0]);
		near(reach.bounds(&pose).1, [0.5, 2.4, 0.5]);
		// The upper half to the left.
		pose.morphs = Arc::new([0.0]);
		joints[2] *= Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
		pose.bones = rig.bones.iter().map(|bone| bone.matrix(&joints)).collect();
		near(reach.bounds(&pose).0, [-1.4, 0.0, -0.25]);
		near(reach.bounds(&pose).1, [0.25, 1.25, 0.25]);
		Ok(())
	}

	#[test]
	fn only_the_vertices_a_target_moves_are_kept() -> zenith_error::ZResult<()> {
		let (data, _) = arm()?;
		let submeshes: Vec<&SubMesh> = data.submeshes.iter().collect();
		let words = morph_words(&submeshes);
		let vertices: usize = submeshes.iter().map(|submesh| submesh.vertices.len()).sum();
		let moved = submeshes[0].vertices.len();
		assert_eq!(words[vertices] as usize, moved, "the hat has no target");
		assert_eq!(words.len(), vertices + 1 + moved * 7);
		Ok(())
	}
}
