//! The debug views that draw the meshes of the view again: overdraw, mip levels
//! and triangles (`debug_mesh.wesl`), into a texture that `zenith.debug_view`
//! shows.

use bevy_ecs::entity::Entity;
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use zenith_error::{ZResult, ZenithError};

use super::{
	fullscreen::Scratch,
	inputs::{CameraData, MeshesData},
	scene::draw_batch,
};
use crate::{
	assets::AssetId,
	cache::{GpuMesh, LayoutId, PipelineId, PipelineKey},
	graph::{ExecContext, InitContext, PrepareContext},
	prepare::InstanceData,
	shaders,
};

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The lists drawn: the slots of the pass.
pub(super) const LISTS: [&str; 2] = ["meshes", "transparent"];

/// What the meshes are drawn as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
	/// How many surfaces are over each other, in red.
	Overdraw,
	Mips,
	Wire,
}

/// `Settings` of `debug_mesh.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Settings {
	look: [f32; 4],
}

/// `Start` of `debug_mesh.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Start {
	index: u32,
	vertex: u32,
	pad: [u32; 2],
}

/// The textures of a view.
#[derive(Default)]
struct Textures {
	color: Scratch,
	depth: Scratch,
}

/// A batch, or for the triangles a submesh of it.
struct DrawItem {
	pipeline: PipelineId,
	/// Which of [`LISTS`].
	list: usize,
	batch: usize,
	mesh: AssetId,
	submeshes: std::ops::Range<u32>,
	/// See [`MeshBatch::posed`](crate::prepare::MeshBatch).
	posed: Option<Entity>,
	material: AssetId,
	instances: std::ops::Range<u32>,
	/// The buffers of the mesh, how many vertices to draw, and the place of its
	/// [`Start`].
	pulled: Option<(wgpu::BindGroup, u32, u32)>,
}

#[derive(Default)]
pub(super) struct MeshPicture {
	layout: Option<LayoutId>,
	pull_layout: Option<LayoutId>,
	group: Option<wgpu::BindGroup>,
	items: Vec<DrawItem>,
	target: Option<(wgpu::TextureView, wgpu::TextureView)>,
}

impl MeshPicture {
	pub fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let entry = |binding, visibility, ty, dynamic| wgpu::BindGroupLayoutEntry {
			binding,
			visibility,
			ty: wgpu::BindingType::Buffer {
				ty,
				has_dynamic_offset: dynamic,
				min_binding_size: None,
			},
			count: None,
		};
		let uniform = wgpu::BufferBindingType::Uniform;
		let storage = wgpu::BufferBindingType::Storage { read_only: true };
		self.layout = Some(ctx.cache.layout(&[
			entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform, false),
			entry(1, wgpu::ShaderStages::FRAGMENT, uniform, false),
		]));
		self.pull_layout = Some(ctx.cache.layout(&[
			entry(0, wgpu::ShaderStages::VERTEX, storage, false),
			entry(1, wgpu::ShaderStages::VERTEX, storage, false),
			entry(2, wgpu::ShaderStages::VERTEX, uniform, true),
		]));
		if ctx.cache.named_shader(shaders::DEBUG_MESH).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DEBUG_MESH)));
		}
		Ok(())
	}

	/// Drops what was made for the last frame.
	pub fn clear(&mut self) {
		self.items.clear();
		self.target = None;
		self.group = None;
	}

	/// Gets ready to draw the meshes as `look`, `width` pixels wide edges.
	/// Returns the picture `exec` will draw.
	pub fn prepare(&mut self, ctx: &mut PrepareContext<'_>, look: Look, width: f32) -> Option<wgpu::TextureView> {
		self.clear();
		let layout_id = self.layout?;
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let camera = ctx.data::<CameraData>("camera")?.buffer.clone();
		let size = ctx.texture_size("color")?;
		let device = ctx.device;
		let textures = ctx.view_state::<Textures>();
		let color = textures.color.view(device, COLOR_FORMAT, size);
		let depth = textures.depth.view(device, DEPTH_FORMAT, size);
		let settings = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Debug Meshes"),
			contents: bytemuck::bytes_of(&Settings {
				look: [f32::from(ctx.cache.anisotropy()), width, 0.0, 0.0],
			}),
			usage: wgpu::BufferUsages::UNIFORM,
		});
		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: camera.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: settings.as_entire_binding(),
				},
			],
		));
		self.collect(ctx, look, layout_id);
		self.target = Some((color.clone(), depth));
		Some(color)
	}

	/// The draws of the lists of the view.
	fn collect(&mut self, ctx: &mut PrepareContext<'_>, look: Look, layout: LayoutId) {
		let mut found = Vec::new();
		for (list, slot) in LISTS.into_iter().enumerate() {
			let Some(meshes) = ctx.data::<MeshesData>(slot) else {
				continue;
			};
			for (batch, of) in meshes.list.batches.iter().enumerate() {
				let Some(double_sided) = ctx.cache.material(of.material).map(|material| material.double_sided) else {
					continue;
				};
				if ctx.cache.mesh(of.mesh).is_none() {
					continue;
				}
				found.push((
					list,
					batch,
					of.mesh,
					of.submeshes.clone(),
					of.posed,
					of.material,
					of.instances.clone(),
					double_sided,
				));
			}
		}
		let mut starts: Vec<u8> = Vec::new();
		// The place of a uniform has to be a multiple of this.
		let step = ctx.device.limits().min_uniform_buffer_offset_alignment;
		let mut pulled = Vec::new();
		for (list, batch, mesh, submeshes, posed, material, instances, double_sided) in found {
			let Some(pipeline) = self.pipeline(ctx, look, layout, double_sided) else {
				return;
			};
			let item = DrawItem {
				pipeline,
				list,
				batch,
				mesh,
				submeshes: submeshes.clone(),
				posed,
				material,
				instances: instances.clone(),
				pulled: None,
			};
			if look != Look::Wire {
				self.items.push(item);
				continue;
			}
			for submesh in ctx.cache.mesh(mesh).into_iter().flat_map(|mesh| mesh.drawn(&submeshes)) {
				let place = u32::try_from(starts.len()).unwrap_or(u32::MAX);
				starts.extend_from_slice(bytemuck::bytes_of(&Start {
					index: submesh.indices.start,
					vertex: submesh.base_vertex.unsigned_abs(),
					pad: [0; 2],
				}));
				starts.resize(place as usize + step as usize, 0);
				let vertices = submesh.indices.end - submesh.indices.start;
				pulled.push((pipeline, mesh, posed, instances.clone(), list, batch, vertices, place));
			}
		}
		if pulled.is_empty() {
			return;
		}
		let starts = ctx.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some("Zenith Debug Triangles"),
			contents: &starts,
			usage: wgpu::BufferUsages::UNIFORM,
		});
		let Some(pull_layout) = self.pull_layout.and_then(|id| ctx.cache.get_layout(id).cloned()) else {
			return;
		};
		let most = ctx.device.limits().max_storage_buffer_binding_size;
		for (pipeline, mesh, posed, instances, list, batch, vertices, place) in pulled {
			let Some((vertex_buffer, index_buffer)) = ctx
				.cache
				.mesh(mesh)
				.map(|mesh| (ctx.cache.vertices_of(mesh, posed).clone(), mesh.indices.clone()))
			else {
				continue;
			};
			// A mesh too big to be read this way is left out.
			if vertex_buffer.size() > most || index_buffer.size() > most {
				continue;
			}
			let group = ctx.bind_group(
				&pull_layout,
				&[
					wgpu::BindGroupEntry {
						binding: 0,
						resource: vertex_buffer.as_entire_binding(),
					},
					wgpu::BindGroupEntry {
						binding: 1,
						resource: index_buffer.as_entire_binding(),
					},
					wgpu::BindGroupEntry {
						binding: 2,
						resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
							buffer: &starts,
							offset: 0,
							size: wgpu::BufferSize::new(size_of::<Start>() as u64),
						}),
					},
				],
			);
			self.items.push(DrawItem {
				pipeline,
				list,
				batch,
				mesh,
				submeshes: 0..0,
				posed,
				material: mesh,
				instances,
				pulled: Some((group, vertices, place)),
			});
		}
	}

	fn pipeline(
		&self,
		ctx: &mut PrepareContext<'_>,
		look: Look,
		layout: LayoutId,
		double_sided: bool,
	) -> Option<PipelineId> {
		let shader = ctx.cache.named_shader(shaders::DEBUG_MESH)?;
		let (vertex_entry, entry, second, vertex_buffers) = match look {
			Look::Wire => ("vs_wire", "fs_wire", self.pull_layout?, vec![InstanceData::LAYOUT]),
			Look::Mips | Look::Overdraw => (
				"vs_main",
				if look == Look::Mips { "fs_mips" } else { "fs_overdraw" },
				ctx.cache.material_layout(),
				vec![GpuMesh::LAYOUT, InstanceData::LAYOUT],
			),
		};
		let add = wgpu::BlendComponent {
			src_factor: wgpu::BlendFactor::One,
			dst_factor: wgpu::BlendFactor::One,
			operation: wgpu::BlendOperation::Add,
		};
		// Every surface counts, also those behind another.
		let counts = look == Look::Overdraw;
		let key = PipelineKey {
			vertex_entry,
			fragment_entry: Some(entry),
			layouts: vec![layout, second],
			vertex_buffers,
			targets: vec![Some(wgpu::ColorTargetState {
				format: COLOR_FORMAT,
				blend: counts.then_some(wgpu::BlendState { color: add, alpha: add }),
				write_mask: wgpu::ColorWrites::ALL,
			})],
			depth_stencil: Some(wgpu::DepthStencilState {
				format: DEPTH_FORMAT,
				depth_write_enabled: Some(!counts),
				depth_compare: Some(if counts {
					wgpu::CompareFunction::Always
				} else {
					crate::depth::COMPARE_STRICT
				}),
				stencil: wgpu::StencilState::default(),
				bias: wgpu::DepthBiasState::default(),
			}),
			primitive: wgpu::PrimitiveState {
				cull_mode: (!double_sided).then_some(wgpu::Face::Back),
				..wgpu::PrimitiveState::default()
			},
			..PipelineKey::new(shader, COLOR_FORMAT)
		};
		Some(ctx.cache.pipeline(&key))
	}

	pub fn exec(&self, ctx: &mut ExecContext<'_>) {
		let (Some((color, depth)), Some(group)) = (&self.target, &self.group) else {
			return;
		};
		let cache = ctx.cache;
		let lists = LISTS.map(|slot| ctx.data::<MeshesData>(slot));
		let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("debug meshes"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: color,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations {
					load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
					store: wgpu::StoreOp::Store,
				},
			})],
			depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
				view: depth,
				depth_ops: Some(wgpu::Operations {
					load: wgpu::LoadOp::Clear(crate::depth::CLEAR),
					store: wgpu::StoreOp::Discard,
				}),
				stencil_ops: None,
			}),
			occlusion_query_set: None,
			timestamp_writes: None,
			multiview_mask: None,
		});
		pass.set_bind_group(0, group, &[]);
		for item in &self.items {
			let (Some(pipeline), Some(mesh), Some(meshes)) = (
				cache.get_pipeline(item.pipeline),
				cache.mesh(item.mesh),
				lists.get(item.list).copied().flatten(),
			) else {
				continue;
			};
			let Some(instances) = &meshes.instances else {
				continue;
			};
			pass.set_pipeline(pipeline);
			if let Some((buffers, vertices, start)) = &item.pulled {
				pass.set_bind_group(1, buffers, &[*start]);
				pass.set_vertex_buffer(0, instances.slice(..));
				pass.draw(0..*vertices, item.instances.clone());
				continue;
			}
			let Some(material) = cache.material(item.material) else {
				continue;
			};
			pass.set_bind_group(1, &material.bind_group, &[]);
			cache.bind_mesh(&mut pass, mesh, item.posed);
			draw_batch(
				&mut pass,
				mesh.drawn(&item.submeshes),
				instances,
				item.batch,
				&item.instances,
				meshes.indirect.as_ref(),
			);
		}
	}
}
