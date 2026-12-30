//! `zenith.shared_light_field`: the light field of another camera.
//!
//! The pictures of the reflection probes are lit by the light that goes from
//! wall to wall like everything else, but a view of one frame has no time to
//! find it out. So `zenith.light_probes` of the camera that is drawn gives its
//! field away, and this node takes it. Where that field does not reach, or
//! when there is none, the light is that of the sky.

use glam::{DVec3, Vec4};

use super::{
	inputs::CameraData,
	light_probes::{FieldUniform, LightFieldData, entries},
};
use crate::{
	cache::{LayoutId, SamplerKey},
	graph::{OutputDesc, PassAction, PassCategory, PassDesc, PrepareContext, RenderPass, pass::data},
	reflection::ReflectionProbes,
};

/// The field of a camera, for another one.
#[derive(Clone)]
pub struct SharedField {
	pub(super) uniform: FieldUniform,
	/// Where the camera of the field is.
	pub(super) camera: DVec3,
	pub(super) layout: LayoutId,
	pub(super) voxels: wgpu::Buffer,
	pub(super) probes: wgpu::Buffer,
	pub(super) light: wgpu::TextureView,
	pub(super) sight: wgpu::TextureView,
	pub(super) sky: wgpu::TextureView,
}

#[derive(Default)]
struct Kept(Option<wgpu::Buffer>);

#[derive(Default)]
pub struct SharedLightField;

impl RenderPass for SharedLightField {
	fn describe() -> PassDesc {
		PassDesc::new("zenith.shared_light_field", "Shared Light Field", PassCategory::Input)
			.output(OutputDesc::data("light_field", data::LIGHT_FIELD))
	}

	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let (Some(field), Some(camera)) = (
			ctx.world
				.get_resource::<ReflectionProbes>()
				.and_then(ReflectionProbes::shared_field),
			ctx.data::<CameraData>("camera").cloned(),
		) else {
			return PassAction::Skip;
		};
		let Some(layout) = ctx.cache.get_layout(field.layout).cloned() else {
			return PassAction::Skip;
		};
		// The boxes are counted from the camera.
		let mut uniform = field.uniform;
		let away = (field.camera - camera.position).as_vec3().extend(0.0);
		for filled in &mut uniform.boxes {
			filled.corner = (Vec4::from_array(filled.corner) + away).to_array();
		}
		let device = ctx.device;
		let buffer = ctx
			.view_state::<Kept>()
			.0
			.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Shared Light Field"),
					size: size_of::<FieldUniform>() as u64,
					usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
					mapped_at_creation: false,
				})
			})
			.clone();
		ctx.queue.write_buffer(&buffer, 0, bytemuck::bytes_of(&uniform));
		let sampler = ctx.cache.sampler(&SamplerKey {
			address_mode: wgpu::AddressMode::Repeat,
			..SamplerKey::LINEAR_CLAMP
		});
		let view = wgpu::BindingResource::TextureView;
		let group = ctx.bind_group(
			&layout,
			&entries([
				buffer.as_entire_binding(),
				field.voxels.as_entire_binding(),
				field.probes.as_entire_binding(),
				view(&field.light),
				view(&field.sight),
				wgpu::BindingResource::Sampler(&sampler),
				view(&field.sky),
			]),
		);
		ctx.set_data(
			"light_field",
			LightFieldData {
				layout: field.layout,
				group,
				// The picture of a probe has no frame before.
				changed: false,
				relit: false,
			},
		);
		PassAction::Run
	}

	fn exec(&self, _: &mut crate::graph::ExecContext<'_>) -> zenith_error::ZResult<()> {
		Ok(())
	}
}
