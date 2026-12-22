//! Materials on the GPU: bind group 1 of every pass that draws meshes.
//!
//! The layout is fixed here, once, and the shaders follow it:
//!
//! ```wgsl
//! struct Material {        // `Zenith/common` has the rest of it
//!     base_color: vec4f,   // linear RGBA
//!     roughness: f32,
//!     metallic: f32,
//!     alpha_cutoff: f32,   // 0 unless the material is `mask`
//!     flags: u32,          // MaterialUniform::MASKED, ...
//! }
//! @group(1) @binding(0) var<uniform> material: Material;
//! @group(1) @binding(1) var base_color_texture: texture_2d<f32>;
//! @group(1) @binding(2) var base_color_sampler: sampler;
//! @group(1) @binding(3) var normal_texture: texture_2d<f32>;
//! // ... a texture and its sampler for each [`TextureSlot`]
//! ```
//!
//! The layout is the same for every material; a slot that is not used has a
//! texture of one pixel. What a material pays for is its shader: it is compiled
//! with the parts the material uses ([`features`]) and no other.

use wgpu::util::DeviceExt;

use super::textures::GpuTexture;
use crate::assets::{
	AssetId,
	json::{BlendMode, MaterialData},
};

/// The group of the material in the passes that draw meshes.
pub const MATERIAL_GROUP: u32 = 1;

/// The uniform buffer of a material (binding 0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MaterialUniform {
	pub base_color: [f32; 4],
	pub roughness: f32,
	pub metallic: f32,
	/// Pixels with less alpha are not drawn; 0 unless the material is `mask`.
	pub alpha_cutoff: f32,
	pub flags: u32,
	/// The light it gives off; `w`: what it mirrors at a right angle if it is
	/// no metal.
	pub emissive: [f32; 4],
	/// The strength of the normal map and that of the occlusion.
	pub maps: [f32; 4],
}

impl MaterialUniform {
	/// The material is `mask`: the shader discards by `alpha_cutoff`.
	pub const MASKED: u32 = 1;
	/// The back of a face is lit as a side of its own.
	pub const DOUBLE_SIDED: u32 = 2;

	pub fn of(data: &MaterialData) -> Self {
		let masked = data.blend == BlendMode::Mask;
		let [r, g, b] = data.emissive.map(|channel| channel * data.emissive_intensity);
		// The Fresnel of a border to air.
		let border = (data.ior.max(1.0) - 1.0) / (data.ior.max(1.0) + 1.0);
		Self {
			base_color: data.base_color,
			roughness: data.roughness,
			metallic: data.metallic,
			alpha_cutoff: if masked { data.alpha_cutoff } else { 0.0 },
			flags: if masked { Self::MASKED } else { 0 } | if data.double_sided { Self::DOUBLE_SIDED } else { 0 },
			emissive: [r, g, b, (border * border * data.specular).clamp(0.0, 1.0)],
			maps: [data.normal_scale, data.occlusion_strength.clamp(0.0, 1.0), 0.0, 0.0],
		}
	}
}

/// The places for textures in a material. Its texture is at binding
/// `1 + 2 * slot`, the sampler of it after that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureSlot {
	BaseColor,
	Normal,
	/// The occlusion in red, the roughness in green, the metallic in blue.
	Orm,
	Emissive,
}

impl TextureSlot {
	pub const ALL: [Self; 4] = [Self::BaseColor, Self::Normal, Self::Orm, Self::Emissive];

	/// The texture of `data` in this slot.
	pub const fn of(self, data: &MaterialData) -> Option<AssetId> {
		match self {
			Self::BaseColor => data.base_color_texture,
			Self::Normal => data.normal_texture,
			Self::Orm => data.orm_texture,
			Self::Emissive => data.emissive_texture,
		}
	}

	/// Are the pixels of it sRGB colors? The slot says so, not the texture: one
	/// that was imported as the other kind is read right too.
	pub const fn is_srgb(self) -> bool {
		matches!(self, Self::BaseColor | Self::Emissive)
	}

	/// The name of it, for a message.
	pub const fn name(self) -> &'static str {
		match self {
			Self::BaseColor => "base color",
			Self::Normal => "normal",
			Self::Orm => "occlusion, roughness and metallic",
			Self::Emissive => "emissive",
		}
	}
}

/// The conditions a material can ask for.
#[cfg(test)]
pub(crate) const FEATURES: [&str; 3] = ["normal_map", "orm_map", "emissive_map"];

/// The shaders that are compiled with them.
#[cfg(test)]
pub(crate) const MATERIAL_SHADERS: [&str; 1] = [crate::shaders::STANDARD];

/// The conditions (`@if(...)`) the shader of `data` is compiled with: the parts
/// it uses.
pub fn features(data: &MaterialData) -> Vec<(&'static str, bool)> {
	[
		("normal_map", data.normal_texture.is_some()),
		("orm_map", data.orm_texture.is_some()),
		("emissive_map", data.emissive_texture.is_some()),
	]
	.into_iter()
	.filter(|&(_, used)| used)
	.collect()
}

/// The entries of the layout of group 1.
pub fn layout_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
	let texture = |binding| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Texture {
			sample_type: wgpu::TextureSampleType::Float { filterable: true },
			view_dimension: wgpu::TextureViewDimension::D2,
			multisampled: false,
		},
		count: None,
	};
	let sampler = |binding| wgpu::BindGroupLayoutEntry {
		binding,
		visibility: wgpu::ShaderStages::FRAGMENT,
		ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
		count: None,
	};
	let mut entries = vec![wgpu::BindGroupLayoutEntry {
		binding: 0,
		visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
		ty: wgpu::BindingType::Buffer {
			ty: wgpu::BufferBindingType::Uniform,
			has_dynamic_offset: false,
			min_binding_size: wgpu::BufferSize::new(size_of::<MaterialUniform>() as u64),
		},
		count: None,
	}];
	for slot in TextureSlot::ALL {
		let binding = 1 + 2 * slot as u32;
		entries.extend([texture(binding), sampler(binding + 1)]);
	}
	entries
}

/// A material on the GPU.
#[derive(Debug)]
pub struct GpuMaterial {
	pub bind_group: wgpu::BindGroup,
	pub uniform: wgpu::Buffer,
	/// For the key of the pipeline: blending and culling.
	pub blend: BlendMode,
	pub double_sided: bool,
	/// The name of its shader, and the conditions it is compiled with.
	pub shader: String,
	pub features: Vec<(&'static str, bool)>,
	/// The textures it uses: they are kept while it is used.
	pub textures: Vec<AssetId>,
}

impl GpuMaterial {
	/// A material of `data` with these textures, in the order of
	/// [`TextureSlot::ALL`] (stand-ins for the ones it has not, or that could
	/// not be loaded).
	pub fn create(
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		label: &str,
		data: &MaterialData,
		textures: [&GpuTexture; TextureSlot::ALL.len()],
	) -> Self {
		let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
			label: Some(label),
			contents: bytemuck::bytes_of(&MaterialUniform::of(data)),
			usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
		});
		let views = TextureSlot::ALL.map(|slot| textures[slot as usize].view_as(slot.is_srgb()));
		let mut entries = vec![wgpu::BindGroupEntry {
			binding: 0,
			resource: uniform.as_entire_binding(),
		}];
		for ((binding, texture), view) in (0..).zip(textures).zip(&views) {
			entries.push(wgpu::BindGroupEntry {
				binding: 1 + 2 * binding,
				resource: wgpu::BindingResource::TextureView(view),
			});
			entries.push(wgpu::BindGroupEntry {
				binding: 2 + 2 * binding,
				resource: wgpu::BindingResource::Sampler(&texture.sampler),
			});
		}
		let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some(label),
			layout,
			entries: &entries,
		});
		Self {
			bind_group,
			uniform,
			blend: data.blend,
			double_sided: data.double_sided,
			shader: data.shader.clone(),
			features: features(data),
			textures: TextureSlot::ALL.iter().filter_map(|slot| slot.of(data)).collect(),
		}
	}

	/// What it takes of the memory of the GPU (its textures are counted on
	/// their own).
	pub fn bytes(&self) -> u64 {
		self.uniform.size()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_cutoff_is_for_a_masked_material_only() {
		let opaque = MaterialUniform::of(&MaterialData::default());
		assert_eq!(opaque.flags, 0);
		assert!(opaque.alpha_cutoff.abs() < f32::EPSILON, "nothing is discarded");
		let masked = MaterialUniform::of(&MaterialData {
			blend: BlendMode::Mask,
			alpha_cutoff: 0.3,
			..MaterialData::default()
		});
		assert_eq!(masked.flags, MaterialUniform::MASKED);
		assert!((masked.alpha_cutoff - 0.3).abs() < f32::EPSILON);
		assert_eq!(size_of::<MaterialUniform>() % 16, 0, "a WGSL struct of vec4s");
	}

	#[test]
	fn glass_and_plastic_mirror_a_twenty_fifth() {
		let plain = MaterialUniform::of(&MaterialData::default());
		assert!((plain.emissive[3] - 0.04).abs() < 1e-6, "{plain:?}");
		let lamp = MaterialUniform::of(&MaterialData {
			emissive: [1.0, 0.5, 0.0],
			emissive_intensity: 4.0,
			specular: 0.0,
			..MaterialData::default()
		});
		assert_eq!(lamp.emissive, [4.0, 2.0, 0.0, 0.0]);
	}

	#[test]
	fn a_material_is_compiled_with_the_parts_it_uses() {
		assert_eq!(features(&MaterialData::default()), [], "a plain one has none");
		let data = MaterialData {
			orm_texture: Some(AssetId::from_bytes([1; 16])),
			..MaterialData::default()
		};
		assert_eq!(features(&data), [("orm_map", true)]);
	}
}
