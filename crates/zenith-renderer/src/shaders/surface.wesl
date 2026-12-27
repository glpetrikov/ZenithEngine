// zenith-shader: Zenith/surface 7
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
// - `parallax`: the textures are read where the eye meets a map of heights;
// - `anisotropy`, `cloth`, `coat`: how it gives light back (`brdf.wesl`);
// - `transmission`: light goes through it (`standard.wesl`);
// - `bumps`: one of these has a normal map;
// - `tangents`: one of these needs the tangents of the mesh.
//
// A normal map is read as a slope: how the surface goes up along two
// directions that lie in it. Slopes can be added and mixed, normals cannot. Only
// red and green are read: a compressed one has no blue.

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
// White is the surface, black is the deepest.
@group(1) @binding(15) var height_texture: texture_2d<f32>;
@group(1) @binding(16) var height_sampler: sampler;

const MASKED: u32 = 1u;
const DOUBLE_SIDED: u32 = 2u;
// The textures are not laid on by the uv.
const PLANAR: u32 = 4u;
// The alpha says how much of it is there.
const BLENDED: u32 = 8u;

struct Surface {
	albedo: vec4<f32>,
	normal: vec3<f32>,
	roughness: f32,
	metallic: f32,
	// 1 is open.
	occlusion: f32,
	emissive: vec3<f32>,
	// How much of the material itself is seen: 0 where the layer covers it. The
	// varnish, the fibers and the long highlight are not those of the layer.
	own: f32,
	// The way the highlight is long: a direction in the surface.
	@if(anisotropy) along: vec3<f32>,
}

// Where a surface is looked at.
struct Place {
	uv: vec2<f32>,
	// The normal of the mesh.
	normal: vec3<f32>,
	// To the camera, and how far it is in meters.
	view: vec3<f32>,
	distance: f32,
	// What is added to the level the textures are read at (`Camera.origin.w`).
	bias: f32,
	@if(tangents) tangent: vec3<f32>,
	@if(tangents) bitangent: vec3<f32>,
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
	@if(!triplanar && !parallax) bias: f32,
	// How the uv change from a pixel to the next, without the jumps of the depth.
	@if(parallax) uv_dx: vec2<f32>,
	@if(parallax) uv_dy: vec2<f32>,
	@if(tangents) tangent: vec3<f32>,
	@if(tangents) bitangent: vec3<f32>,
	// The place in units of the textures, how it changes, how much each side counts,
	// and which way it looks.
	@if(triplanar) place: vec3<f32>,
	@if(triplanar) dx: vec3<f32>,
	@if(triplanar) dy: vec3<f32>,
	@if(triplanar) weights: vec3<f32>,
	@if(triplanar) side: vec3<f32>,
	@if(triplanar) axes: mat3x3<f32>,
}

// How much of a thing is seen that is gone `end` meters from the camera (0: it is
// everywhere).
@if(detail || parallax)
fn nearness(distance: f32, end: f32) -> f32 {
	return select(1.0, 1.0 - smoothstep(end * 0.5, end, distance), end > 0.0);
}

@if(parallax)
fn depth_at(uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
	return 1.0 - textureSampleGrad(height_texture, height_sampler, uv, dx, dy).r;
}

// Where the eye meets the surface of the height map: down along the ray in even
// steps until it is under the surface, then the place between the last two.
@if(parallax)
fn sunk_uv(place: Place, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
	let facing = dot(place.view, place.normal);
	let depth = material.parallax.x * nearness(place.distance, material.parallax.z);
	if (facing <= 0.0 || depth <= 0.0) {
		return place.uv;
	}
	// How the uv change on the way to the bottom. At a flat angle it would be far.
	let across = vec2<f32>(-dot(place.view, normalize(place.tangent)), dot(place.view, normalize(place.bitangent)));
	let mesh_way = across * (depth / max(facing, 0.15));
	let way = material.uv_turn.xy * mesh_way.x + material.uv_turn.zw * mesh_way.y;
	let steps = ceil(material.parallax.y * mix(1.0, 0.25, facing));
	var above = 0.0;
	var above_gap = depth_at(place.uv, dx, dy);
	for (var i = 1.0; i <= steps; i += 1.0) {
		let ray = i / steps;
		let gap = depth_at(place.uv + way * ray, dx, dy) - ray;
		if (gap > 0.0) {
			above = ray;
			above_gap = gap;
			continue;
		}
		var under = ray;
		var under_gap = gap;
		for (var j = 0; j < 3; j++) {
			let middle = mix(above, under, above_gap / max(above_gap - under_gap, 1e-5));
			let middle_gap = depth_at(place.uv + way * middle, dx, dy) - middle;
			if (middle_gap > 0.0) {
				above = middle;
				above_gap = middle_gap;
			} else {
				under = middle;
				under_gap = middle_gap;
			}
		}
		return place.uv + way * mix(above, under, above_gap / max(above_gap - under_gap, 1e-5));
	}
	return place.uv + way;
}

fn look_at(place: Place) -> Look {
	var at: Look;
	@if(!triplanar) {
		at.uv = place.uv;
	}
	@if(!triplanar && !parallax) {
		at.bias = place.bias;
	}
	@if(parallax) {
		at.uv_dx = dpdx(place.uv) * exp2(place.bias);
		at.uv_dy = dpdy(place.uv) * exp2(place.bias);
		at.uv = sunk_uv(place, at.uv_dx, at.uv_dy);
	}
	@if(tangents) {
		at.tangent = place.tangent;
		at.bitangent = place.bitangent;
	}
	@if(triplanar) {
		let tiles = material.planar.x;
		at.place = place.planar * tiles;
		at.dx = place.planar_dx * tiles * exp2(place.bias);
		at.dy = place.planar_dy * tiles * exp2(place.bias);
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
	@if(parallax) {
		return textureSampleGrad(map, map_sampler, at.uv * scale, at.uv_dx * scale, at.uv_dy * scale);
	}
	@if(!triplanar && !parallax) {
		return textureSampleBias(map, map_sampler, at.uv * scale, at.bias);
	}
}

// The slope of a normal of the length 1, from two of its three numbers.
fn slope_of(n: vec2<f32>) -> vec2<f32> {
	return n / max(sqrt(max(1.0 - dot(n, n), 0.0)), 0.05);
}

// How a texel of a normal map goes up to the right and up the picture.
@if(bumps)
fn rise(texel: vec4<f32>) -> vec2<f32> {
	return slope_of(texel.xy * 2.0 - 1.0);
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
		let up = rise(read_map(map, map_sampler, at, scale));
		// The picture may be turned on the mesh. Its v goes down.
		let down = vec2<f32>(up.x, -up.y);
		return at.tangent * dot(down, material.uv_turn.xy) - at.bitangent * dot(down, material.uv_turn.zw);
	}
}

// The way the highlight is long, in the world. It turns with the textures.
@if(anisotropy)
fn way_along(at: Look, normal: vec3<f32>) -> vec3<f32> {
	let way = material.stretch.xy;
	@if(triplanar) {
		let w = at.weights;
		let raw = at.axes * vec3<f32>(
			way.x * (w.y * at.side.y + w.z * at.side.z),
			-way.y * (w.x + w.z),
			-way.x * w.x * at.side.x + way.y * w.y,
		);
	}
	@if(!triplanar) {
		let raw = at.tangent * dot(way, material.uv_turn.xy) - at.bitangent * dot(way, material.uv_turn.zw);
	}
	let flat_way = raw - normal * dot(raw, normal);
	return flat_way / max(length(flat_way), 1e-5);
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
	s.own = 1.0;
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
			let near = nearness(place.distance, material.second_uv.w);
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
			s.own = 1.0 - over;
			slope = mix(slope, bump, over);
		}
	}
	s.normal = place.normal;
	@if(bumps) {
		// What of a slope is not in the surface does not count.
		s.normal = normalize(place.normal + slope - place.normal * dot(place.normal, slope));
	}
	@if(anisotropy) {
		s.along = way_along(at, s.normal);
	}
	s.roughness = clamp(s.roughness, 0.0, 1.0);
	s.metallic = clamp(s.metallic, 0.0, 1.0);
	return s;
}
