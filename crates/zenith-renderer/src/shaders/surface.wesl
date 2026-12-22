// zenith-shader: Zenith/surface 2
// The material (group 1) and what its textures say about a point.
//
// A material is compiled with the parts it uses, and pays for no other. The
// conditions are chosen from the material (`features` in `cache/materials.rs`):
//
// - `normal_map`, `orm_map`, `emissive_map`: it has the texture;
// - `vertex_color`: the colors of the vertices are multiplied with the base color;
// - `detail`: small textures on top of the others, seen from near;
// - `layer`: a second surface where the red of the vertices says so;
// - `triplanar`: the textures are laid on from three sides, by the place in
//   space, and the uv of the mesh is not used;
// - `bumps`: one of these has a normal map.
//
// A normal map is read as a slope: how the surface goes up along two
// directions that lie in it. Slopes can be added and mixed, normals cannot.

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
// Those of the detail or of the layer.
@group(1) @binding(9) var second_texture: texture_2d<f32>;
@group(1) @binding(10) var second_sampler: sampler;
@group(1) @binding(11) var second_normal_texture: texture_2d<f32>;
@group(1) @binding(12) var second_normal_sampler: sampler;
@group(1) @binding(13) var second_orm_texture: texture_2d<f32>;
@group(1) @binding(14) var second_orm_sampler: sampler;

const MASKED: u32 = 1u;
const DOUBLE_SIDED: u32 = 2u;
// The textures are not laid on by the uv.
const PLANAR: u32 = 4u;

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
	// From the camera, in meters.
	distance: f32,
	@if(bumps && !triplanar) tangent: vec3<f32>,
	@if(bumps && !triplanar) bitangent: vec3<f32>,
	@if(vertex_color || layer) color: vec4<f32>,
	// The place in the space of the planes in meters, how it changes from a pixel to
	// the next, and the axes of that space in the world.
	@if(triplanar) planar: vec3<f32>,
	@if(triplanar) planar_dx: vec3<f32>,
	@if(triplanar) planar_dy: vec3<f32>,
	@if(triplanar) axes: mat3x3<f32>,
}

// The uv of the mesh as a place in the textures.
fn placed_uv(uv: vec2<f32>) -> vec2<f32> {
	return vec2<f32>(dot(material.uv_u.xy, uv) + material.uv_u.z, dot(material.uv_v.xy, uv) + material.uv_v.z);
}

// The alpha of the point is under the cutoff of a masked material. `uv` is that of
// `placed_uv`. The test is at level 0 of the texture: every pass that draws the
// mesh makes the same one and keeps the same pixels.
fn is_cut(uv: vec2<f32>) -> bool {
	if ((material.flags & MASKED) == 0u) {
		return false;
	}
	var alpha = material.base_color.a;
	if ((material.flags & PLANAR) == 0u) {
		alpha *= textureSampleLevel(base_texture, base_sampler, uv, 0.0).a;
	}
	return alpha < material.alpha_cutoff;
}

// Where the textures are read.
struct Look {
	@if(!triplanar) uv: vec2<f32>,
	@if(bumps && !triplanar) tangent: vec3<f32>,
	@if(bumps && !triplanar) bitangent: vec3<f32>,
	// The place in units of the textures, how it changes, how much each side counts,
	// and which way it looks.
	@if(triplanar) place: vec3<f32>,
	@if(triplanar) dx: vec3<f32>,
	@if(triplanar) dy: vec3<f32>,
	@if(triplanar) weights: vec3<f32>,
	@if(triplanar) side: vec3<f32>,
	@if(triplanar) axes: mat3x3<f32>,
}

fn look_at(place: Place) -> Look {
	var at: Look;
	@if(!triplanar) {
		at.uv = place.uv;
	}
	@if(bumps && !triplanar) {
		at.tangent = place.tangent;
		at.bitangent = place.bitangent;
	}
	@if(triplanar) {
		let tiles = material.planar.x;
		at.place = place.planar * tiles;
		at.dx = place.planar_dx * tiles;
		at.dy = place.planar_dy * tiles;
		let normal = place.normal * place.axes;
		at.side = select(vec3<f32>(-1.0), vec3<f32>(1.0), normal >= vec3<f32>(0.0));
		// A side that is seen at a steep angle does not count, and is not read.
		let weights = pow(max(abs(normal) - 0.1, vec3<f32>(0.0)), vec3<f32>(material.planar.y));
		at.weights = weights / max(weights.x + weights.y + weights.z, 1e-6);
		at.axes = place.axes;
	}
	return at;
}

// A place, seen from the side of an axis: the picture stands upright on the walls
// and is not mirrored.
@if(triplanar)
fn from_x(p: vec3<f32>, side: f32) -> vec2<f32> {
	return vec2<f32>(-p.z * side, -p.y);
}

@if(triplanar)
fn from_y(p: vec3<f32>, side: f32) -> vec2<f32> {
	return vec2<f32>(p.x * side, p.z);
}

@if(triplanar)
fn from_z(p: vec3<f32>, side: f32) -> vec2<f32> {
	return vec2<f32>(p.x * side, -p.y);
}

@if(triplanar)
struct Sides {
	x: vec4<f32>,
	y: vec4<f32>,
	z: vec4<f32>,
}

// A texture from the three sides (zero for one that does not count).
@if(triplanar)
fn read_sides(map: texture_2d<f32>, map_sampler: sampler, at: Look, scale: vec2<f32>) -> Sides {
	var s: Sides;
	let side = at.side;
	if (at.weights.x > 0.0) {
		s.x = textureSampleGrad(
			map, map_sampler, from_x(at.place, side.x) * scale, from_x(at.dx, side.x) * scale, from_x(at.dy, side.x) * scale,
		);
	}
	if (at.weights.y > 0.0) {
		s.y = textureSampleGrad(
			map, map_sampler, from_y(at.place, side.y) * scale, from_y(at.dx, side.y) * scale, from_y(at.dy, side.y) * scale,
		);
	}
	if (at.weights.z > 0.0) {
		s.z = textureSampleGrad(
			map, map_sampler, from_z(at.place, side.z) * scale, from_z(at.dx, side.z) * scale, from_z(at.dy, side.z) * scale,
		);
	}
	return s;
}

// A texture that repeats `scale` times where those of the material do once.
fn read_map(map: texture_2d<f32>, map_sampler: sampler, at: Look, scale: vec2<f32>) -> vec4<f32> {
	@if(triplanar) {
		let s = read_sides(map, map_sampler, at, scale);
		return s.x * at.weights.x + s.y * at.weights.y + s.z * at.weights.z;
	}
	@if(!triplanar) {
		return textureSample(map, map_sampler, at.uv * scale);
	}
}

// How a texel of a normal map goes up to the right and up the picture.
@if(bumps)
fn rise(texel: vec4<f32>) -> vec2<f32> {
	let n = texel.xyz * 2.0 - 1.0;
	return n.xy / max(n.z, 0.05);
}

// The slope a normal map gives, in the world.
@if(bumps)
fn read_slope(map: texture_2d<f32>, map_sampler: sampler, at: Look, scale: vec2<f32>) -> vec3<f32> {
	@if(triplanar) {
		let s = read_sides(map, map_sampler, at, scale);
		let x = rise(s.x) * at.weights.x;
		let y = rise(s.y) * at.weights.y;
		let z = rise(s.z) * at.weights.z;
		return at.axes * vec3<f32>(
			y.x * at.side.y + z.x * at.side.z,
			x.y + z.y,
			-x.x * at.side.x - y.y,
		);
	}
	@if(!triplanar) {
		let up = rise(textureSample(map, map_sampler, at.uv * scale));
		// The picture may be turned on the mesh. Its v goes down.
		let down = vec2<f32>(up.x, -up.y);
		return at.tangent * dot(down, material.uv_turn.xy) - at.bitangent * dot(down, material.uv_turn.zw);
	}
}

// How much of the detail is seen.
@if(detail)
fn nearness(distance: f32) -> f32 {
	let end = material.second_uv.w;
	return select(1.0, 1.0 - smoothstep(end * 0.5, end, distance), end > 0.0);
}

fn surface_at(place: Place) -> Surface {
	let at = look_at(place);
	let once = vec2<f32>(1.0);
	var s: Surface;
	s.albedo = material.base_color * read_map(base_texture, base_sampler, at, once);
	@if(vertex_color) {
		s.albedo *= place.color;
	}
	s.roughness = material.roughness;
	s.metallic = material.metallic;
	s.occlusion = 1.0;
	@if(orm_map) {
		let orm = read_map(orm_texture, orm_sampler, at, once);
		s.occlusion = mix(1.0, orm.r, material.maps.y);
		s.roughness *= orm.g;
		s.metallic *= orm.b;
	}
	s.emissive = material.emissive.rgb;
	@if(emissive_map) {
		s.emissive *= read_map(emissive_texture, emissive_sampler, at, once).rgb;
	}
	var slope = vec3<f32>(0.0);
	@if(normal_map) {
		slope = read_slope(normal_texture, normal_sampler, at, once) * material.maps.x;
	}
	@if(detail || layer) {
		let more = material.second_uv.xy;
		let color = read_map(second_texture, second_sampler, at, more);
		let bump = read_slope(second_normal_texture, second_normal_sampler, at, more) * material.second_uv.z;
		@if(detail) {
			let near = nearness(place.distance);
			// The middle gray of a picture is 0.214 of the light.
			let shade = mix(vec3<f32>(1.0), color.rgb * (1.0 / 0.21404), material.second_color.w * near);
			s.albedo = vec4<f32>(clamp(s.albedo.rgb * shade, vec3<f32>(0.0), vec3<f32>(1.0)), s.albedo.a);
			slope += bump * near;
		}
		@if(layer) {
			let over_orm = read_map(second_orm_texture, second_orm_sampler, at, more);
			let over = clamp((place.color.r - 0.5) * material.second_surface.z + 0.5, 0.0, 1.0);
			s.albedo = mix(s.albedo, color * material.second_color, over);
			s.roughness = mix(s.roughness, over_orm.g * material.second_surface.x, over);
			s.metallic = mix(s.metallic, over_orm.b * material.second_surface.y, over);
			s.occlusion = mix(s.occlusion, over_orm.r, over);
			s.emissive *= 1.0 - over;
			slope = mix(slope, bump, over);
		}
	}
	s.normal = place.normal;
	@if(bumps) {
		// What of a slope is not in the surface does not count.
		s.normal = normalize(place.normal + slope - place.normal * dot(place.normal, slope));
	}
	s.roughness = clamp(s.roughness, 0.0, 1.0);
	s.metallic = clamp(s.metallic, 0.0, 1.0);
	return s;
}
