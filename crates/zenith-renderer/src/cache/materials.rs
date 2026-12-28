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
use crate::{
	assets::{
		AssetId,
		json::{BlendMode, MaterialData, PlanarSpace, UvTransform, VertexColors},
	},
	prepare::ORIGIN_STEP,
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
	/// The uv of the mesh to that of the textures: two rows, the matrix and the
	/// offset.
	pub uv_rows: [[f32; 4]; 2],
	/// The two columns of that matrix, each of length 1.
	pub uv_turn: [f32; 4],
	/// How often the textures repeat in a meter, and how narrow the border
	/// between two sides is ([`Triplanar`](crate::assets::json::Triplanar)).
	pub planar: [f32; 4],
	/// Of the detail or the layer: how often it repeats, how strong its normal
	/// map is, how far from the camera a detail is gone.
	pub second_uv: [f32; 4],
	/// The base color of the layer, or (`w`) how strong the color of the detail
	/// is.
	pub second_color: [f32; 4],
	/// Of the layer: the roughness, the metallic, how hard the border is.
	pub second_surface: [f32; 4],
	/// How deep the height map goes, the most steps, how far it is flat.
	pub parallax: [f32; 4],
	/// The varnish: how strong it is, its roughness.
	pub coat: [f32; 4],
	/// The way the highlight is long, in the picture (y goes down), and how
	/// much longer it is.
	pub stretch: [f32; 4],
	/// The color of the fibers of a cloth and their roughness.
	pub cloth: [f32; 4],
	/// How much light goes through, how thick it is, the index of refraction.
	pub glass: [f32; 4],
	/// How much of each color a meter of it takes, as the exponent.
	pub absorption: [f32; 4],
}

/// The matrix of the uv, as two rows, and its columns, each of length 1.
fn uv_matrix(uv: &UvTransform) -> ([[f32; 4]; 2], [f32; 4]) {
	let (sin, cos) = uv.rotation.to_radians().sin_cos();
	let [x, y] = uv.scale;
	let rows = [
		[cos * x, sin * y, uv.offset[0], 0.0],
		[-sin * x, cos * y, uv.offset[1], 0.0],
	];
	let [x, y] = [x, y].map(|scale| if scale < 0.0 { -1.0 } else { 1.0 });
	(rows, [cos * x, -sin * x, sin * y, cos * y])
}

/// `tiles` as a number that goes up in the steps a pattern of the world needs,
/// to go on where the shaders count anew ([`ORIGIN_STEP`]).
fn whole_tiles(tiles: f32) -> f32 {
	let step = ORIGIN_STEP as f32;
	(tiles * step).round().max(1.0) / step
}

impl MaterialUniform {
	/// The material is `mask`: the shader discards by `alpha_cutoff`.
	pub const MASKED: u32 = 1;
	/// The back of a face is lit as a side of its own.
	pub const DOUBLE_SIDED: u32 = 2;
	/// The textures are laid on by the place in space, not by the uv: the alpha
	/// of the texture does not cut holes.
	pub const PLANAR: u32 = 4;
	/// The alpha of the material says how much of it is there.
	pub const BLENDED: u32 = 8;

	/// Smoother fibers would give back more light at the edges than they get.
	const SMOOTHEST_CLOTH: f32 = 0.3;

	pub fn of(data: &MaterialData) -> Self {
		let masked = data.blend == BlendMode::Mask;
		let [r, g, b] = data
			.emissive
			.map(|channel| channel * data.emissive_intensity / crate::units::NITS);
		// The Fresnel of a border to air.
		let border = (data.ior.max(1.0) - 1.0) / (data.ior.max(1.0) + 1.0);
		let mut flags = 0;
		for (flag, on) in [
			(Self::MASKED, masked),
			(Self::DOUBLE_SIDED, data.double_sided),
			(Self::PLANAR, data.triplanar.is_some()),
			(Self::BLENDED, data.blend == BlendMode::Blend),
		] {
			flags |= if on { flag } else { 0 };
		}
		let (uv_rows, uv_turn) = uv_matrix(&data.uv);
		let tiles = data.triplanar.map(|planes| whole_tiles(planes.tiles));
		let (mut second_uv, mut second_color, mut second_surface) = ([1.0, 1.0, 1.0, 0.0], [1.0; 4], [0.0; 4]);
		match (&data.layer, &data.detail) {
			(Some(layer), _) => {
				second_uv = [layer.scale[0], layer.scale[1], layer.normal_scale, 0.0];
				second_color = layer.base_color;
				second_surface = [layer.roughness, layer.metallic, layer.sharpness.max(1.0), 0.0];
			}
			(None, Some(detail)) => {
				second_uv = [
					detail.scale[0],
					detail.scale[1],
					detail.normal_scale,
					detail.distance.max(0.0),
				];
				// Without a picture of its own it has bumps only.
				second_color[3] = detail.base_color_texture.map_or(0.0, |_| detail.strength);
			}
			(None, None) => {}
		}
		if let Some(tiles) = tiles {
			for scale in &mut second_uv[..2] {
				*scale = whole_tiles(tiles * *scale) / tiles;
			}
		}
		Self {
			base_color: data.base_color,
			roughness: data.roughness,
			metallic: data.metallic,
			alpha_cutoff: if masked { data.alpha_cutoff } else { 0.0 },
			flags,
			emissive: [r, g, b, (border * border * data.specular).clamp(0.0, 1.0)],
			maps: [data.normal_scale, data.occlusion_strength.clamp(0.0, 1.0), 0.0, 0.0],
			uv_rows,
			uv_turn,
			planar: [
				tiles.unwrap_or(1.0),
				data.triplanar.map_or(1.0, |planes| planes.sharpness.max(1.0)),
				0.0,
				0.0,
			],
			second_uv,
			second_color,
			second_surface,
			parallax: data.parallax.map_or([0.0; 4], |parallax| {
				[
					parallax.depth.max(0.0),
					parallax.steps.clamp(4, 256) as f32,
					parallax.distance.max(0.0),
					0.0,
				]
			}),
			coat: data.clear_coat.map_or([0.0; 4], |coat| {
				[coat.strength.clamp(0.0, 1.0), coat.roughness.clamp(0.0, 1.0), 0.0, 0.0]
			}),
			stretch: data.anisotropy.map_or([0.0; 4], |given| {
				let (sin, cos) = given.rotation.to_radians().sin_cos();
				[cos, -sin, given.strength.clamp(0.0, 1.0), 0.0]
			}),
			cloth: data.cloth.map_or([0.0; 4], |cloth| {
				let [r, g, b] = cloth.color.map(|channel| channel.clamp(0.0, 1.0));
				[r, g, b, cloth.roughness.clamp(Self::SMOOTHEST_CLOTH, 1.0)]
			}),
			glass: data.transmission.map_or([0.0; 4], |glass| {
				let strength = glass.strength.clamp(0.0, 1.0);
				[
					strength,
					glass.thickness.max(0.0),
					data.ior.max(1.0),
					glass.shadow.clamp(0.0, 1.0),
				]
			}),
			absorption: data
				.transmission
				.filter(|glass| glass.attenuation_distance > 0.0)
				.map_or([0.0; 4], |glass| {
					let [r, g, b] = glass
						.attenuation_color
						.map(|left| -left.clamp(1e-4, 1.0).ln() / glass.attenuation_distance);
					[r, g, b, 0.0]
				}),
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
	/// The three of the layer, or of the detail (which has no third).
	SecondColor,
	SecondNormal,
	SecondOrm,
	/// The heights of a parallax.
	Height,
}

impl TextureSlot {
	pub const ALL: [Self; 8] = [
		Self::BaseColor,
		Self::Normal,
		Self::Orm,
		Self::Emissive,
		Self::SecondColor,
		Self::SecondNormal,
		Self::SecondOrm,
		Self::Height,
	];

	/// The texture of `data` in this slot.
	pub const fn of(self, data: &MaterialData) -> Option<AssetId> {
		match self {
			Self::BaseColor => data.base_color_texture,
			Self::Normal => data.normal_texture,
			Self::Orm => data.orm_texture,
			Self::Emissive => data.emissive_texture,
			Self::SecondColor => match (&data.layer, &data.detail) {
				(Some(layer), _) => layer.base_color_texture,
				(None, Some(detail)) => detail.base_color_texture,
				(None, None) => None,
			},
			Self::SecondNormal => match (&data.layer, &data.detail) {
				(Some(layer), _) => layer.normal_texture,
				(None, Some(detail)) => detail.normal_texture,
				(None, None) => None,
			},
			Self::SecondOrm => match &data.layer {
				Some(layer) => layer.orm_texture,
				None => None,
			},
			Self::Height => match &data.parallax {
				Some(parallax) => parallax.height_texture,
				None => None,
			},
		}
	}

	/// Are the pixels of it sRGB colors? The slot says so, not the texture: one
	/// that was imported as the other kind is read right too.
	pub const fn is_srgb(self) -> bool {
		matches!(self, Self::BaseColor | Self::Emissive | Self::SecondColor)
	}

	/// Is it read many times a pixel? The search for the surface of a height
	/// map reads it at every step, and each read of an anisotropic sampler is
	/// up to 16: that is too much for heights, which need not be sharp.
	const fn is_searched(self) -> bool {
		matches!(self, Self::Height)
	}

	/// The name of it, for a message.
	pub const fn name(self) -> &'static str {
		match self {
			Self::BaseColor => "base color",
			Self::Normal => "normal",
			Self::Orm => "occlusion, roughness and metallic",
			Self::Emissive => "emissive",
			Self::SecondColor => "second base color",
			Self::SecondNormal => "second normal",
			Self::SecondOrm => "second occlusion, roughness and metallic",
			Self::Height => "height",
		}
	}
}

/// Materials with every part alone, with every two of them, and with all.
#[cfg(test)]
pub(crate) fn examples() -> Vec<MaterialData> {
	use crate::assets::json::{Anisotropy, ClearCoat, Cloth, Detail, Layer, Parallax, Transmission, Triplanar};
	const TEXTURE: Option<AssetId> = Some(AssetId::from_bytes([1; 16]));
	let parts: [fn(&mut MaterialData); 13] = [
		|data| data.transmission = Some(Transmission::default()),
		|data| data.clear_coat = Some(ClearCoat::default()),
		|data| data.anisotropy = Some(Anisotropy::default()),
		|data| data.cloth = Some(Cloth::default()),
		|data| {
			data.parallax = Some(Parallax {
				height_texture: TEXTURE,
				..Parallax::default()
			});
		},
		|data| data.normal_texture = TEXTURE,
		|data| data.orm_texture = TEXTURE,
		|data| data.emissive_texture = TEXTURE,
		|data| data.vertex_colors = VertexColors::Multiply,
		|data| data.detail = Some(Detail::default()),
		|data| data.layer = Some(Layer::default()),
		|data| data.triplanar = Some(Triplanar::default()),
		|data| {
			data.triplanar = Some(Triplanar {
				space: PlanarSpace::Object,
				..Triplanar::default()
			});
		},
	];
	let mut out = vec![MaterialData::default(); parts.len() * parts.len() + 1];
	for (at, data) in out.iter_mut().enumerate() {
		if let Some(first) = parts.get(at / parts.len()) {
			first(data);
			parts[at % parts.len()](data);
		} else {
			for part in &parts {
				part(data);
			}
		}
	}
	out
}

/// The shaders that are compiled with them.
#[cfg(test)]
pub(crate) const MATERIAL_SHADERS: [&str; 1] = [crate::shaders::STANDARD];

/// The condition of a material that light goes through.
const TRANSMISSION: &str = "transmission";

/// The conditions (`@if(...)`) the shader of `data` is compiled with: the parts
/// it uses.
pub fn features(data: &MaterialData) -> Vec<(&'static str, bool)> {
	let layer = data.layer.is_some();
	// The two have the same textures.
	let detail = data.detail.is_some() && !layer;
	let normal_map = data.normal_texture.is_some();
	let bumps = normal_map || detail || layer;
	let triplanar = data.triplanar.is_some();
	// A height map is looked at along the uv.
	let parallax = data.parallax.is_some_and(|parallax| parallax.height_texture.is_some()) && !triplanar;
	let anisotropy = data.anisotropy.is_some_and(|given| given.strength > 0.0);
	[
		(
			TRANSMISSION,
			data.transmission.is_some_and(|glass| glass.strength > 0.0),
		),
		("coat", data.clear_coat.is_some_and(|coat| coat.strength > 0.0)),
		("anisotropy", anisotropy),
		(
			"cloth",
			data.cloth
				.is_some_and(|cloth| cloth.color.iter().any(|channel| *channel > 0.0)),
		),
		("normal_map", normal_map),
		("orm_map", data.orm_texture.is_some()),
		("emissive_map", data.emissive_texture.is_some()),
		("vertex_color", data.vertex_colors == VertexColors::Multiply),
		("detail", detail),
		("layer", layer),
		("bumps", bumps),
		("tangents", (bumps || parallax || anisotropy) && !triplanar),
		("parallax", parallax),
		("triplanar", triplanar),
		(
			"object_planes",
			data.triplanar.is_some_and(|planes| planes.space == PlanarSpace::Object),
		),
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
	/// The textures it uses, in the order of [`TextureSlot::ALL`]: they are
	/// kept while it is used.
	pub textures: [Option<AssetId>; TextureSlot::ALL.len()],
	label: String,
	shading_glass: bool,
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
		Self {
			shading_glass: data
				.transmission
				.is_some_and(|glass| glass.strength > 0.0 && glass.shadow > 0.0),
			bind_group: Self::group(device, layout, label, &uniform, textures),
			uniform,
			blend: data.blend,
			double_sided: data.double_sided,
			shader: data.shader.clone(),
			features: features(data),
			textures: TextureSlot::ALL.map(|slot| slot.of(data)),
			label: label.to_owned(),
		}
	}

	/// Uses `textures` as they are now: their samplers changed. In the order
	/// of [`TextureSlot::ALL`], as in [`GpuMaterial::create`].
	pub(crate) fn bind_again(
		&mut self,
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		textures: [&GpuTexture; TextureSlot::ALL.len()],
	) {
		self.bind_group = Self::group(device, layout, &self.label, &self.uniform, textures);
	}

	fn group(
		device: &wgpu::Device,
		layout: &wgpu::BindGroupLayout,
		label: &str,
		uniform: &wgpu::Buffer,
		textures: [&GpuTexture; TextureSlot::ALL.len()],
	) -> wgpu::BindGroup {
		let views = TextureSlot::ALL.map(|slot| textures[slot as usize].view_as(slot.is_srgb()));
		let mut entries = vec![wgpu::BindGroupEntry {
			binding: 0,
			resource: uniform.as_entire_binding(),
		}];
		for (((binding, slot), texture), view) in (0..).zip(TextureSlot::ALL).zip(textures).zip(&views) {
			let sampler = if slot.is_searched() {
				&texture.plain_sampler
			} else {
				&texture.sampler
			};
			entries.push(wgpu::BindGroupEntry {
				binding: 1 + 2 * binding,
				resource: wgpu::BindingResource::TextureView(view),
			});
			entries.push(wgpu::BindGroupEntry {
				binding: 2 + 2 * binding,
				resource: wgpu::BindingResource::Sampler(sampler),
			});
		}
		device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some(label),
			layout,
			entries: &entries,
		})
	}

	/// Light goes through it: it is drawn after the opaque things, over a copy
	/// of their picture (`zenith.scene_color`).
	pub fn is_glass(&self) -> bool {
		self.features.contains(&(TRANSMISSION, true))
	}

	/// Whether it is a glass with a shadow
	/// ([`Transmission::shadow`](crate::assets::json::Transmission)).
	pub const fn is_shading_glass(&self) -> bool {
		self.shading_glass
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
			emissive_intensity: 4.0 * crate::units::NITS,
			specular: 0.0,
			..MaterialData::default()
		});
		assert_eq!(lamp.emissive, [4.0, 2.0, 0.0, 0.0]);
	}

	#[test]
	fn the_uv_are_scaled_then_turned_then_moved() {
		let uniform = MaterialUniform::of(&MaterialData {
			uv: UvTransform {
				scale: [2.0, 3.0],
				offset: [0.5, 0.25],
				rotation: 90.0,
			},
			..MaterialData::default()
		});
		let at = |u: f32, v: f32| {
			uniform
				.uv_rows
				.map(|[x, y, offset, _]| x.mul_add(u, y.mul_add(v, offset)))
		};
		// Counter-clockwise, and v goes down: the right goes up.
		for (found, wanted) in [
			(at(0.0, 0.0), [0.5, 0.25]),
			(at(1.0, 0.0), [0.5, -1.75]),
			(at(0.0, 1.0), [3.5, 0.25]),
		] {
			let off = (found[0] - wanted[0]).abs() + (found[1] - wanted[1]).abs();
			assert!(off < 1e-5, "{found:?}, not {wanted:?}");
		}
		let plain = MaterialUniform::of(&MaterialData::default());
		assert_eq!(plain.uv_rows, [[1.0, 0.0, 0.0, 0.0], [-0.0, 1.0, 0.0, 0.0]]);
		assert_eq!(plain.uv_turn, [1.0, -0.0, 0.0, 1.0]);
	}

	#[test]
	fn a_pattern_of_the_world_goes_on_past_a_kilometer() {
		use crate::assets::json::{Detail, Triplanar};
		let uniform = MaterialUniform::of(&MaterialData {
			triplanar: Some(Triplanar {
				tiles: 0.3,
				..Triplanar::default()
			}),
			detail: Some(Detail {
				scale: [7.7, 5.0],
				..Detail::default()
			}),
			..MaterialData::default()
		});
		let whole = |tiles: f32| {
			let steps = tiles * 1024.0;
			(steps - steps.round()).abs() < 1e-3
		};
		let tiles = uniform.planar[0];
		assert!((tiles - 0.3).abs() < 1e-3 && whole(tiles), "{tiles}");
		let detail = tiles * uniform.second_uv[0];
		assert!((detail - 2.31).abs() < 5e-3 && whole(detail), "{detail}");
	}

	#[test]
	fn a_layer_takes_the_place_of_a_detail() {
		use crate::assets::json::{Detail, Layer};
		let [first, second] = [1, 2].map(|byte| Some(AssetId::from_bytes([byte; 16])));
		let mut data = MaterialData {
			detail: Some(Detail {
				base_color_texture: first,
				..Detail::default()
			}),
			..MaterialData::default()
		};
		assert_eq!(features(&data), [("detail", true), ("bumps", true), ("tangents", true)]);
		assert_eq!(TextureSlot::SecondColor.of(&data), first);
		data.layer = Some(Layer {
			base_color_texture: second,
			..Layer::default()
		});
		assert_eq!(features(&data), [("layer", true), ("bumps", true), ("tangents", true)]);
		assert_eq!(TextureSlot::SecondColor.of(&data), second);
	}

	#[test]
	fn a_glass_takes_its_color_over_the_distance() {
		use crate::assets::json::Transmission;
		let of = |attenuation_distance| {
			MaterialUniform::of(&MaterialData {
				transmission: Some(Transmission {
					attenuation_color: [0.5, 1.0, 0.0],
					attenuation_distance,
					thickness: 0.2,
					..Transmission::default()
				}),
				..MaterialData::default()
			})
		};
		let left = |uniform: &MaterialUniform, meters: f32| uniform.absorption.map(|takes| (-takes * meters).exp());
		let bottle = of(2.0);
		assert!((left(&bottle, 2.0)[0] - 0.5).abs() < 1e-5, "{bottle:?}");
		assert!((left(&bottle, 4.0)[0] - 0.25).abs() < 1e-5, "{bottle:?}");
		assert!((left(&bottle, 2.0)[1] - 1.0).abs() < 1e-5, "{bottle:?}");
		assert!(left(&bottle, 2.0)[2] < 1e-3 && bottle.absorption[2].is_finite());
		assert_eq!(of(0.0).absorption, [0.0; 4], "clear");
		assert_eq!(bottle.glass, [1.0, 0.2, 1.5, 0.0]);
	}

	#[test]
	fn a_part_that_does_nothing_is_not_compiled() {
		use crate::assets::json::{Anisotropy, ClearCoat, Cloth};
		let of = |coat: f32, long: f32, shine: f32| {
			features(&MaterialData {
				clear_coat: Some(ClearCoat {
					strength: coat,
					..ClearCoat::default()
				}),
				anisotropy: Some(Anisotropy {
					strength: long,
					..Anisotropy::default()
				}),
				cloth: Some(Cloth {
					color: [0.0, shine, 0.0],
					..Cloth::default()
				}),
				..MaterialData::default()
			})
		};
		assert_eq!(of(0.0, 0.0, 0.0), []);
		assert_eq!(of(0.5, 0.0, 0.0), [("coat", true)]);
		assert_eq!(of(0.0, 0.5, 0.0), [("anisotropy", true), ("tangents", true)]);
		assert_eq!(of(0.0, 0.0, 0.5), [("cloth", true)]);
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
