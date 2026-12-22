// zenith-shader: Zenith/surface 1
// The material (group 1) and what its textures say about a point.
//
// A material is compiled with the parts it uses, and pays for no other. The
// conditions are `normal_map`, `orm_map` and `emissive_map`; they are chosen
// from the material (`features` in `cache/materials.rs`).

import package::Zenith::common::Material;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_texture: texture_2d<f32>;
@group(1) @binding(2) var base_sampler: sampler;
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
@group(1) @binding(4) var normal_sampler: sampler;
// The occlusion in red, the roughness in green, the metallic in blue.
@group(1) @binding(5) var orm_texture: texture_2d<f32>;
@group(1) @binding(6) var orm_sampler: sampler;
@group(1) @binding(7) var emissive_texture: texture_2d<f32>;
@group(1) @binding(8) var emissive_sampler: sampler;

const MASKED: u32 = 1u;
const DOUBLE_SIDED: u32 = 2u;

struct Surface {
	albedo: vec4<f32>,
	normal: vec3<f32>,
	roughness: f32,
	metallic: f32,
	// 1 is open.
	occlusion: f32,
	emissive: vec3<f32>,
}

// Where a surface is looked at.
struct Place {
	uv: vec2<f32>,
	// The normal of the mesh.
	normal: vec3<f32>,
	@if(normal_map) tangent: vec3<f32>,
	@if(normal_map) bitangent: vec3<f32>,
}

// The alpha of the point is under the cutoff of a masked material. The test is
// at level 0 of the texture, like that of the pre-pass: the two keep the same
// pixels.
fn is_cut(uv: vec2<f32>) -> bool {
	if ((material.flags & MASKED) == 0u) {
		return false;
	}
	return material.base_color.a * textureSampleLevel(base_texture, base_sampler, uv, 0.0).a < material.alpha_cutoff;
}

@if(normal_map)
fn from_normal_map(texel: vec3<f32>, strength: f32) -> vec3<f32> {
	let n = texel * 2.0 - 1.0;
	return vec3<f32>(n.xy * strength, n.z);
}

fn surface_at(place: Place) -> Surface {
	var s: Surface;
	s.albedo = material.base_color * textureSample(base_texture, base_sampler, place.uv);
	s.roughness = material.roughness;
	s.metallic = material.metallic;
	s.occlusion = 1.0;
	@if(orm_map) {
		let orm = textureSample(orm_texture, orm_sampler, place.uv);
		s.occlusion = mix(1.0, orm.r, material.maps.y);
		s.roughness *= orm.g;
		s.metallic *= orm.b;
	}
	s.emissive = material.emissive.rgb;
	@if(emissive_map) {
		s.emissive *= textureSample(emissive_texture, emissive_sampler, place.uv).rgb;
	}
	s.normal = place.normal;
	@if(normal_map) {
		let bump = from_normal_map(textureSample(normal_texture, normal_sampler, place.uv).xyz, material.maps.x);
		s.normal = normalize(place.tangent * bump.x + place.bitangent * bump.y + place.normal * bump.z);
	}
	s.roughness = clamp(s.roughness, 0.0, 1.0);
	s.metallic = clamp(s.metallic, 0.0, 1.0);
	return s;
}
