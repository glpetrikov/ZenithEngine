//! `zenith.decals`: pictures put on top of the surfaces that are already
//! there: dirt, cracks, bullet holes, road marks ([`Decal`]).
//!
//! The boxes of the decals are drawn over the depth of the pre-pass into three
//! layers of a texture ([`DecalsData`]): the base color, the normal, and the
//! roughness with the metallic. `zenith.opaque` mixes them into its surfaces
//! before they are lit, so a decal has the light, the shadows and the
//! reflections of what it is on, and works with every material. (Drawn over the
//! finished picture it would have the light of nothing.)
//!
//! With no decal in sight the node does nothing, and `zenith.opaque` reads
//! nothing. What is see-through takes no decals. The pre-pass does not know
//! them, so link the node to `zenith.reflections` as well: a wet spot mirrors
//! then.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use zenith_error::{ZResult, ZenithError};

use super::inputs::CameraData;
use crate::{
	assets::AssetId,
	cache::{LayoutId, PipelineId, PipelineKey},
	extract::{ExtractedDecal, ExtractedDecals},
	graph::{
		ExecContext, InitContext, InputDesc, OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext,
		RenderPass, SlotKind, pass::data,
	},
	prepare::{
		CameraUniform,
		culling::{Frustum, transformed_box},
	},
	shaders,
};

/// The layers, and what each is drawn as.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const TARGETS: [wgpu::TextureFormat; 3] = [wgpu::TextureFormat::Rgba8UnormSrgb, FORMAT, FORMAT];
/// How many degrees before the last angle a decal begins to fade.
const FADE: f32 = 20.0;

/// The data `decals`.
#[derive(Clone, Debug)]
pub struct DecalsData {
	/// The three layers (`Rgba8Unorm`, the first one in sRGB).
	pub texture: wgpu::TextureView,
}

/// `Decal` of `decals.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct DecalInstance {
	world: [[f32; 4]; 3],
	back: [[f32; 4]; 3],
	strength: [f32; 4],
	angle: [f32; 4],
}

impl DecalInstance {
	const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
		array_stride: size_of::<Self>() as u64,
		step_mode: wgpu::VertexStepMode::Instance,
		attributes: &wgpu::vertex_attr_array![
			0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
			4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4
		],
	};

	/// `None`: it is flat in some direction, or out of sight.
	fn new(decal: &ExtractedDecal, eye: glam::DVec3, frustum: &Frustum, bumpy: bool) -> Option<Self> {
		let offset = (decal.position - eye).as_vec3();
		let world = Mat4::from_translation(offset) * Mat4::from_mat3(decal.linear);
		if world.determinant().abs() < 1e-12 || decal.opacity <= 0.0 {
			return None;
		}
		let (center, half) = transformed_box(world, ([-0.5; 3], [0.5; 3]));
		if !frustum.intersects_box(center, half) {
			return None;
		}
		let nearness = if decal.draw_distance > 0.0 {
			let away = offset.length() / decal.draw_distance;
			((1.0 - away) / 0.2).clamp(0.0, 1.0)
		} else {
			1.0
		};
		let opacity = decal.opacity.min(1.0) * nearness;
		if opacity <= 0.0 {
			return None;
		}
		let back = world.inverse();
		let rows = |matrix: Mat4| [0, 1, 2].map(|row| matrix.row(row).to_array());
		let gone = decal.fade_angle.clamp(1.0, 180.0);
		let share = |share: f32| share.clamp(0.0, 1.0) * opacity;
		Some(Self {
			world: rows(world),
			back: rows(back),
			strength: [
				share(decal.color),
				if bumpy { share(decal.normal) } else { 0.0 },
				share(decal.gloss),
				0.0,
			],
			angle: [
				gone.to_radians().cos(),
				(gone - FADE.min(gone * 0.5)).to_radians().cos(),
				0.0,
				0.0,
			],
		})
	}
}

/// What a view keeps between frames.
#[derive(Default)]
struct ViewDecals {
	size: (u32, u32),
	whole: Option<wgpu::TextureView>,
	layers: Vec<wgpu::TextureView>,
	instances: Option<wgpu::Buffer>,
}

struct DrawItem {
	material: AssetId,
	instances: std::ops::Range<u32>,
}

#[derive(Default)]
pub struct Decals {
	/// For a depth of one sample, and of more.
	layouts: Option<[LayoutId; 2]>,
	pipeline: Option<PipelineId>,
	group: Option<wgpu::BindGroup>,
	layers: Vec<wgpu::TextureView>,
	instances: Option<wgpu::Buffer>,
	items: Vec<DrawItem>,
}

const fn layout_entries(multisampled: bool) -> [wgpu::BindGroupLayoutEntry; 2] {
	[
		wgpu::BindGroupLayoutEntry {
			binding: 0,
			visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
			ty: wgpu::BindingType::Buffer {
				ty: wgpu::BufferBindingType::Uniform,
				has_dynamic_offset: false,
				min_binding_size: wgpu::BufferSize::new(size_of::<CameraUniform>() as u64),
			},
			count: None,
		},
		wgpu::BindGroupLayoutEntry {
			binding: 1,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Depth,
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled,
			},
			count: None,
		},
	]
}

impl RenderPass for Decals {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.decals", "Decals", PassCategory::Geometry)
			.input(InputDesc::read("depth", SlotKind::Depth))
			.output(OutputDesc::data("decals", data::DECALS))
	}

	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		if ctx.cache.named_shader(shaders::DECALS).is_none() {
			return Err(ZenithError::Other(format!("no shader {}", shaders::DECALS)));
		}
		self.layouts = Some([false, true].map(|many| ctx.cache.layout(&layout_entries(many))));
		Ok(())
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		self.items.clear();
		if self.prepare_draw(ctx).is_some() {
			PassAction::Run
		} else {
			self.items.clear();
			PassAction::Skip
		}
	}

	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()> {
		let cache = ctx.cache;
		let nothing = wgpu::Operations {
			load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
			store: wgpu::StoreOp::Store,
		};
		let targets: Vec<_> = self
			.layers
			.iter()
			.map(|view| {
				Some(wgpu::RenderPassColorAttachment {
					view,
					resolve_target: None,
					depth_slice: None,
					ops: nothing,
				})
			})
			.collect();
		let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("decals"),
			color_attachments: &targets,
			depth_stencil_attachment: None,
			occlusion_query_set: None,
			timestamp_writes: None,
			multiview_mask: None,
		});
		let (Some(pipeline), Some(group), Some(instances)) = (
			self.pipeline.and_then(|id| cache.get_pipeline(id)),
			&self.group,
			&self.instances,
		) else {
			return Ok(());
		};
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, group, &[]);
		pass.set_vertex_buffer(0, instances.slice(..));
		for item in &self.items {
			if let Some(material) = cache.material(item.material) {
				pass.set_bind_group(1, &material.bind_group, &[]);
				pass.draw(0..36, item.instances.clone());
			}
		}
		Ok(())
	}
}

impl Decals {
	fn prepare_draw(&mut self, ctx: &mut PrepareContext<'_>) -> Option<()> {
		let decals = ctx.world.get_resource::<ExtractedDecals>()?;
		if decals.list.is_empty() {
			return None;
		}
		let camera = ctx.data::<CameraData>("camera").cloned()?;
		let frustum = Frustum::from_view_proj(Mat4::from_cols_array_2d(&camera.uniform.view_proj));
		let mut instances: Vec<DecalInstance> = Vec::new();
		for decal in &decals.list {
			let Some(material) = ctx.cache.material(decal.material) else {
				continue;
			};
			let bumpy = material.features.contains(&("normal_map", true));
			let Some(instance) = DecalInstance::new(decal, camera.position, &frustum, bumpy) else {
				continue;
			};
			let at = u32::try_from(instances.len()).ok()?;
			instances.push(instance);
			match self.items.last_mut() {
				Some(last) if last.material == decal.material => last.instances.end = at + 1,
				_ => self.items.push(DrawItem {
					material: decal.material,
					instances: at..at + 1,
				}),
			}
		}
		if instances.is_empty() {
			return None;
		}

		let size = ctx.texture_size("depth")?;
		let many = ctx.texture_samples("depth")? > 1;
		let depth = ctx.texture("depth").cloned()?;
		let layout_id = self.layouts?[usize::from(many)];
		let layout = ctx.cache.get_layout(layout_id).cloned()?;
		let shader = ctx.cache.named_shader(shaders::DECALS)?;
		let (device, queue) = (ctx.device, ctx.queue);
		let bytes: &[u8] = bytemuck::cast_slice(&instances);
		let state = ctx.view_state::<ViewDecals>();
		if state.size != size || state.layers.is_empty() {
			state.make_layers(device, size);
		}
		if state
			.instances
			.as_ref()
			.is_none_or(|buffer| buffer.size() < bytes.len() as u64)
		{
			state.instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
				label: Some("Zenith Decals"),
				size: (bytes.len() as u64).next_power_of_two(),
				usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
				mapped_at_creation: false,
			}));
		}
		let buffer = state.instances.clone()?;
		queue.write_buffer(&buffer, 0, bytes);
		self.instances = Some(buffer);
		self.layers.clone_from(&state.layers);
		let texture = state.whole.clone()?;

		self.group = Some(ctx.bind_group(
			&layout,
			&[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: camera.buffer.as_entire_binding(),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&depth),
				},
			],
		));
		let blend = wgpu::BlendState {
			color: wgpu::BlendComponent {
				src_factor: wgpu::BlendFactor::SrcAlpha,
				dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
				operation: wgpu::BlendOperation::Add,
			},
			// What is left of the surface below.
			alpha: wgpu::BlendComponent {
				src_factor: wgpu::BlendFactor::Zero,
				dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
				operation: wgpu::BlendOperation::Add,
			},
		};
		let material_layout = ctx.cache.material_layout();
		self.pipeline = Some(
			ctx.cache.pipeline(&PipelineKey {
				layouts: vec![layout_id, material_layout],
				vertex_buffers: vec![DecalInstance::LAYOUT],
				fragment_entry: Some(if many { "fs_many" } else { "fs_one" }),
				targets: TARGETS
					.map(|format| {
						Some(wgpu::ColorTargetState {
							format,
							blend: Some(blend),
							write_mask: wgpu::ColorWrites::ALL,
						})
					})
					.to_vec(),
				// The far sides: they are there also when the camera is in the
				// box.
				primitive: wgpu::PrimitiveState {
					cull_mode: Some(wgpu::Face::Front),
					..wgpu::PrimitiveState::default()
				},
				..PipelineKey::new(shader, FORMAT)
			}),
		);
		ctx.set_data("decals", DecalsData { texture });
		Some(())
	}
}

impl ViewDecals {
	fn make_layers(&mut self, device: &wgpu::Device, size: (u32, u32)) {
		let texture = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("Zenith Decals"),
			size: wgpu::Extent3d {
				width: size.0.max(1),
				height: size.1.max(1),
				depth_or_array_layers: 3,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: FORMAT,
			usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
			view_formats: &[TARGETS[0]],
		});
		self.size = size;
		self.whole = Some(texture.create_view(&wgpu::TextureViewDescriptor {
			dimension: Some(wgpu::TextureViewDimension::D2Array),
			usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
			..wgpu::TextureViewDescriptor::default()
		}));
		self.layers = (0..)
			.zip(TARGETS)
			.map(|(layer, format)| {
				texture.create_view(&wgpu::TextureViewDescriptor {
					format: Some(format),
					dimension: Some(wgpu::TextureViewDimension::D2),
					usage: Some(wgpu::TextureUsages::RENDER_ATTACHMENT),
					base_array_layer: layer,
					array_layer_count: Some(1),
					..wgpu::TextureViewDescriptor::default()
				})
			})
			.collect();
	}
}

/// The axes of a box that a negative scale has turned inside out, with its
/// sides to the outside again. The picture on it is not mirrored then.
pub(crate) fn unmirrored(linear: glam::Mat3) -> glam::Mat3 {
	if linear.determinant() < 0.0 {
		glam::Mat3::from_cols(-linear.x_axis, linear.y_axis, linear.z_axis)
	} else {
		linear
	}
}

#[cfg(test)]
mod tests {
	use bevy_ecs::entity::Entity;
	use glam::{DVec3, Mat3, Vec3};

	use super::*;
	use crate::components::Projection;

	fn decal(position: DVec3) -> ExtractedDecal {
		ExtractedDecal {
			entity: Entity::PLACEHOLDER,
			material: AssetId::from_bytes([1; 16]),
			position,
			linear: Mat3::from_diagonal(Vec3::new(2.0, 1.0, 0.5)),
			opacity: 0.8,
			color: 1.0,
			normal: 1.0,
			gloss: 0.5,
			fade_angle: 80.0,
			draw_distance: 20.0,
			order: 0,
		}
	}

	fn sight() -> Frustum {
		Frustum::from_view_proj(
			Projection::Perspective {
				fov_y: 1.0,
				near: 0.1,
				far: 100.0,
			}
			.reversed_matrix((100, 100)),
		)
	}

	#[test]
	fn a_place_goes_into_the_box_and_back() {
		let near = decal(DVec3::new(1.0, 0.0, -5.0));
		let instance = DecalInstance::new(&near, DVec3::ZERO, &sight(), true);
		assert!(instance.is_some(), "it is seen");
		let instance = instance.unwrap_or_else(DecalInstance::zeroed);
		let apply = |rows: [[f32; 4]; 3], p: Vec3| rows.map(|[a, b, c, d]| Vec3::new(a, b, c).dot(p) + d);
		let corner = Vec3::from(apply(instance.world, Vec3::splat(0.5)));
		assert!(corner.distance(Vec3::new(2.0, 0.5, -4.75)) < 1e-5, "{corner}");
		let back = Vec3::from(apply(instance.back, corner));
		assert!(back.distance(Vec3::splat(0.5)) < 1e-5, "{back}");
		assert!((instance.strength[2] - 0.4).abs() < 1e-6);
	}

	#[test]
	fn what_is_far_or_behind_is_left_out() {
		let new = |z: f64| DecalInstance::new(&decal(DVec3::new(0.0, 0.0, z)), DVec3::ZERO, &sight(), false);
		assert!(new(-5.0).is_some_and(|decal| (decal.strength[0] - 0.8).abs() < 1e-6 && decal.strength[1] == 0.0));
		assert!(new(-18.0).is_some_and(|decal| (decal.strength[0] - 0.4).abs() < 1e-3));
		assert!(new(-25.0).is_none());
		assert!(new(5.0).is_none());
	}

	#[test]
	fn a_mirrored_box_is_turned_the_right_way_round() {
		let mirrored = Mat3::from_diagonal(Vec3::new(1.0, -1.0, 1.0));
		assert!(unmirrored(mirrored).determinant() > 0.0);
		assert_eq!(unmirrored(Mat3::IDENTITY), Mat3::IDENTITY);
	}
}
