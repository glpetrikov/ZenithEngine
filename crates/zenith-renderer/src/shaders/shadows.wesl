// zenith-shader: Zenith/shadows 2
// How a shadow map is read: the functions every shader that is lit shares.
//
// A map is cut into squares (`ShadowTile`). The edge of a shadow is filtered
// by many looks around the point, on a spiral that is turned by a noise of the
// pixel, so few looks give a fine grain and not steps. A look a bit to the side
// is compared with the depth the surface has there (its plane), not with that
// of the point: a wide filter does not shade a surface with itself.

import package::Zenith::common::{ShadowTile};

const FILTER_HARD: f32 = 0.0;
const FILTER_CONTACT: f32 = 2.0;

// A number in 0..1 for a pixel (interleaved gradient noise).
fn pixel_noise(pixel: vec2<f32>) -> f32 {
	return fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715))));
}

// The point `i` of `count` on the unit disc, evenly spread, turned by `angle`.
fn disc_point(i: f32, count: f32, angle: f32) -> vec2<f32> {
	let r = sqrt((i + 0.5) / count);
	let a = i * 2.39996323 + angle;
	return vec2<f32>(cos(a), sin(a)) * r;
}

// A place of a square (0..1) kept so far inside that a look there does not
// touch the square beside it.
fn inside(map: texture_depth_2d, rect: vec4<f32>, uv: vec2<f32>) -> vec2<f32> {
	let edge = 0.75 / (vec2<f32>(textureDimensions(map)) * rect.zw);
	return clamp(uv, edge, vec2<f32>(1.0) - edge);
}

// A place of a square (0..1) as a place of the map.
fn tile_place(map: texture_depth_2d, rect: vec4<f32>, uv: vec2<f32>) -> vec2<f32> {
	return rect.xy + inside(map, rect, uv) * rect.zw;
}

// The share of the light that gets to `uv` (a place of the square) past what is
// nearer than `depth`, with looks up to `radius` (in 0..1 of the square) away.
// `slope`: how the depth of the surface changes along the square.
fn filtered(
	map: texture_depth_2d,
	compare: sampler_comparison,
	rect: vec4<f32>,
	uv: vec2<f32>,
	depth: f32,
	slope: vec2<f32>,
	radius: f32,
	count: f32,
	angle: f32,
) -> f32 {
	var lit = 0.0;
	for (var i = 0.0; i < count; i += 1.0) {
		let at = inside(map, rect, uv + disc_point(i, count, angle) * radius);
		lit += textureSampleCompareLevel(map, compare, rect.xy + at * rect.zw, depth + dot(slope, at - uv));
	}
	return lit / count;
}

// How much nearer to the light the casters over `uv` are, in depth, on
// average. 0: there is none.
fn blocker_gap(
	map: texture_depth_2d,
	rect: vec4<f32>,
	uv: vec2<f32>,
	depth: f32,
	slope: vec2<f32>,
	radius: f32,
	count: f32,
	angle: f32,
) -> f32 {
	let size = vec2<f32>(textureDimensions(map));
	var sum = 0.0;
	var found = 0.0;
	for (var i = 0.0; i < count; i += 1.0) {
		let at = inside(map, rect, uv + disc_point(i, count, angle) * radius);
		let stored = textureLoad(map, vec2<i32>((rect.xy + at * rect.zw) * size), 0);
		let gap = stored - (depth + dot(slope, at - uv));
		if (gap > 0.0) {
			sum += gap;
			found += 1.0;
		}
	}
	return sum / max(found, 1.0);
}

// The light of the sun on a point, by one cascade: 1 in the light, 0 in the
// shadow. `bias` and `edge` are `params` and `filter` of `SunShadow`.
fn sun_tile_light(
	map: texture_depth_2d,
	compare: sampler_comparison,
	tile: ShadowTile,
	bias: vec4<f32>,
	edge: vec4<f32>,
	world: vec3<f32>,
	normal: vec3<f32>,
	to_light: vec3<f32>,
	noise: f32,
) -> f32 {
	let texel = tile.params.y;
	let side = 2.0 * tile.params.z;
	let facing = clamp(dot(normal, to_light), 0.0, 1.0);
	// Moved along the normal, more where the surface is steep to the light.
	let away = bias.y * (3.0 - 2.0 * facing) + bias.z * texel * sqrt(1.0 - facing * facing);
	let ndc = (tile.view_proj * vec4<f32>(world + normal * away, 1.0)).xyz;
	let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
	if (ndc.z < 0.0 || any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
		return 1.0;
	}
	if (edge.x == FILTER_HARD) {
		return textureSampleCompareLevel(map, compare, tile_place(map, tile.rect, uv), ndc.z);
	}

	// The plane of the surface in the square. A step across the square is
	// `side` in the world, and the depth goes over `params.w`.
	let m = tile.view_proj;
	let across = normalize(vec3<f32>(m[0].x, m[1].x, m[2].x));
	let up = normalize(vec3<f32>(m[0].y, m[1].y, m[2].y));
	let slope = vec2<f32>(-dot(normal, across), dot(normal, up)) / max(facing, 0.1) * side / tile.params.w;

	let angle = noise * 6.2831853;
	var radius = edge.z;
	if (edge.x == FILTER_CONTACT) {
		let gap = blocker_gap(map, tile.rect, uv, ndc.z, slope, radius / side, edge.y, angle);
		if (gap <= 0.0) {
			return 1.0;
		}
		radius = min(gap * tile.params.w * edge.w, radius);
	}
	// Not less than a texel, or its steps are seen.
	radius = max(radius, texel);
	return filtered(map, compare, tile.rect, uv, ndc.z, slope, radius / side, edge.y, angle);
}

// The side of a point light (its square after the first) that sees `offset`,
// the way from the light: +X, -X, +Y, -Y, +Z, -Z.
fn point_side(offset: vec3<f32>) -> u32 {
	let a = abs(offset);
	if (a.x >= a.y && a.x >= a.z) {
		return select(0u, 1u, offset.x < 0.0);
	}
	if (a.y >= a.z) {
		return select(2u, 3u, offset.y < 0.0);
	}
	return select(4u, 5u, offset.z < 0.0);
}

// The light of a point or a spot light on a point, by one of its squares: 1 in
// the light, 0 in the shadow. `edge` is `light_shadows` of `Scene`, `size` the
// radius of the light, `to_light` the way to the light with its length.
fn light_tile_light(
	atlas: texture_depth_2d,
	compare: sampler_comparison,
	tile: ShadowTile,
	edge: vec4<f32>,
	size: f32,
	world: vec3<f32>,
	normal: vec3<f32>,
	to_light: vec3<f32>,
	noise: f32,
) -> f32 {
	let distance = max(length(to_light), 1e-4);
	let facing = clamp(dot(normal, to_light) / distance, 0.0, 1.0);
	let depth = (tile.view_proj * vec4<f32>(world, 1.0)).w;
	// A texel gets larger with the distance.
	let texel = tile.params.y * depth;
	let away = tile.params.z * (3.0 - 2.0 * facing) + edge.w * texel * sqrt(1.0 - facing * facing);
	let clip = tile.view_proj * vec4<f32>(world + normal * away, 1.0);
	if (clip.w <= tile.params.x) {
		return 1.0;
	}
	let ndc = clip.xyz / clip.w;
	let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
	if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
		return 1.0;
	}
	if (edge.y == FILTER_HARD) {
		return textureSampleCompareLevel(atlas, compare, tile_place(atlas, tile.rect, uv), ndc.z);
	}
	// The depth is `near / w`, and over a plane that changes evenly along the
	// square: the same as for the sun, with the axes of the square at a distance
	// of 1.
	let m = tile.view_proj;
	let row_x = vec3<f32>(m[0].x, m[1].x, m[2].x);
	let row_y = vec3<f32>(m[0].y, m[1].y, m[2].y);
	let across = row_x / dot(row_x, row_x);
	let up = row_y / dot(row_y, row_y);
	let slope = vec2<f32>(-dot(normal, across), dot(normal, up)) * 2.0 * tile.params.x / (max(facing, 0.1) * distance);
	// From world units to a share of the square, not less than a texel.
	let side = 2.0 * length(across) * clip.w;
	let angle = noise * 6.2831853;
	var radius = tile.params.w;
	if (edge.y == FILTER_CONTACT) {
		let search = clamp(max(radius, texel) / side, 0.0, 0.1);
		let gap = blocker_gap(atlas, tile.rect, uv, ndc.z, slope, search, edge.z, angle);
		if (gap <= 0.0) {
			return 1.0;
		}
		// The half shadow behind an edge is as wide as the light, times the way
		// from the edge to here over the way from the light to the edge. With a
		// depth of `near / w` that is the gap over the depth here.
		radius = min(size * gap / ndc.z, radius);
	}
	radius = clamp(max(radius, texel) / side, 0.0, 0.1);
	return filtered(atlas, compare, tile.rect, uv, ndc.z, slope, radius, edge.z, angle);
}
