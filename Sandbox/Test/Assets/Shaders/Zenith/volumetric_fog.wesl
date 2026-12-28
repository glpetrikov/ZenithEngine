// zenith-shader: Zenith/volumetric_fog 3
// Fog that is lit: the sun and the lamps are seen in it, with the shadows of what
// stands in their way.
//
// What the camera sees is cut into cells (a 3D texture): tiles on the screen, and
// slices that get thicker with the distance. The steps:
//   `scatter` (compute): how thick the fog of a cell is and how much light it sends to
//     the eye. One look a frame, at another place in the cell each time; the mean is
//     made over the frames. `scatter_field` is the same with the light that goes from
//     wall to wall (`probes.wesl`).
//   `integrate` (compute): from the eye outward, the light that comes from all cells up
//     to a slice, and what is left of the light behind it.
//   `apply`: the picture through the fog, by the depth of each pixel. Past the last
//     slice the fog goes on by a formula, lit as it is there.

import package::Zenith::common::{
	Camera, Lights, GpuLight, ShadowTile, SunShadow, GRID_X, GRID_Y, GRID_Z, is_spot, lamp_strength,
};
import package::Zenith::shadows::{sun_tile_light, light_tile_light, point_side};
import package::Zenith::probes::air_light;

// The twin of `FogUniform`.
struct Fog {
	sun: SunShadow,
	// World space, relative to the camera of the last frame, to its clip space.
	before: mat4x4<f32>,
	// The same to the depth of its view: a dot product with (place, 1).
	before_depth: vec4<f32>,
	// xyz: how far the camera went since the last frame, w: the share of the cells of
	// the last frame in those of this one.
	moved: vec4<f32>,
	// xyz: how many cells there are, w: the number of the frame.
	cells: vec4<f32>,
	// The slices. x: the depth from which on they grow evenly with it, y: where the last
	// ends, z: ln(1 + y / x).
	reach: vec4<f32>,
	// x: how thick the fog is at the base height per meter, y: how fast it thins out
	// upward, z: the base height relative to the camera, w: how much the light goes on
	// forward.
	medium: vec4<f32>,
	// rgb: the share of the light the fog does not swallow, w: the strength of the light
	// from all sides.
	color: vec4<f32>,
	// rgb: the flat ambient light, w: the strength of the light of the sky.
	ambient: vec4<f32>,
	// `light_shadows` of `Scene`.
	lamp_shadows: vec4<f32>,
	// The first three of `cluster` of `Scene`; w: the radius of the lamps.
	cluster: vec4<f32>,
}

// Group 0 of `scatter_field` is the light field.
@group(1) @binding(0) var<uniform> fog: Fog;
@group(1) @binding(1) var<uniform> camera: Camera;
@group(1) @binding(2) var<uniform> lights: Lights;
@group(1) @binding(3) var<storage, read> point_lights: array<GpuLight>;
@group(1) @binding(4) var<storage, read> light_grid: array<u32>;
@group(1) @binding(5) var shadow_map: texture_depth_2d;
@group(1) @binding(6) var shadow_sampler: sampler_comparison;
@group(1) @binding(7) var light_shadow_atlas: texture_depth_2d;
@group(1) @binding(8) var<storage, read> light_shadow_tiles: array<ShadowTile>;
@group(1) @binding(9) var<storage, read> sky_harmonics: array<vec4<f32>, 9>;
@group(1) @binding(10) var depth: texture_depth_2d;
// The cells of the last frame for `scatter`, those of this frame for `integrate`. rgb:
// the light a meter of the fog sends to the eye, a: the share a meter takes away.
@group(1) @binding(11) var cells: texture_3d<f32>;
@group(1) @binding(12) var cell_sampler: sampler;
@group(1) @binding(13) var result: texture_storage_3d<rgba16float, write>;

const PI: f32 = 3.14159265;

// The depth of the view where the share `t` (0..1) of the slices ends, and back.
fn depth_of(t: f32, reach: vec4<f32>) -> f32 {
	return reach.x * (exp(t * reach.z) - 1.0);
}

fn slice_share(z: f32, reach: vec4<f32>) -> f32 {
	return log(1.0 + max(z, 0.0) / reach.x) / reach.z;
}

// The place (relative to the camera) at the depth `z` of the view behind a point of the
// screen: for a camera with a perspective and for one without.
fn place_at(ndc: vec2<f32>, z: f32) -> vec3<f32> {
	let p = camera.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
	let q = camera.inv_view_proj * vec4<f32>(ndc, 0.5, 1.0);
	let a = p.xyz / p.w;
	let b = q.xyz / q.w;
	let first = -(camera.view * vec4<f32>(a, 1.0)).z;
	let second = -(camera.view * vec4<f32>(b, 1.0)).z;
	return a + (b - a) * ((z - first) / (second - first));
}

fn screen_to_ndc(uv: vec2<f32>) -> vec2<f32> {
	return vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
}

// How thick the fog is at a height relative to the camera.
fn thickness(y: f32, medium: vec4<f32>) -> f32 {
	return medium.x * exp(min(-medium.y * (y - medium.z), 20.0));
}

// The share of the light that goes on at the angle with this cosine (Henyey and
// Greenstein); over all sides it is 1.
fn phase(cosine: f32, g: f32) -> f32 {
	let k = max(1.0 + g * g - 2.0 * g * cosine, 1e-4);
	return (1.0 - g * g) / (4.0 * PI * k * sqrt(k));
}

// Three numbers in 0..1, others for each cell and each frame, evenly spread over the
// frames.
fn cell_noise(id: vec3<u32>, frame: f32) -> vec3<f32> {
	let at = vec2<f32>(id.xy) + 5.588238 * f32(id.z & 63u);
	let first = fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715))));
	let second = fract(52.9829189 * fract(dot(at.yx + 47.0, vec2<f32>(0.06711056, 0.00583715))));
	return fract(vec3<f32>(first, second, first + second) + frame * vec3<f32>(0.81917251, 0.67104360, 0.54970048));
}

// How much of the sun gets to a point of the air.
fn sun_light(world: vec3<f32>, view_z: f32) -> f32 {
	let count = u32(fog.sun.params.x);
	for (var i = 0u; i < count; i++) {
		if (view_z < fog.sun.cascades[i].params.x) {
			// No surface, so nothing to move along a normal; and one look is enough.
			return sun_tile_light(
				shadow_map, shadow_sampler, fog.sun.cascades[i], vec4<f32>(0.0), vec4<f32>(0.0), world,
				vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), 0.5,
			);
		}
	}
	return 1.0;
}

// The light of a lamp that goes on to the eye from a point of the air, in a cell that is
// `wide` meters wide.
fn lamp_light(light: GpuLight, world: vec3<f32>, ray: vec3<f32>, wide: f32) -> vec3<f32> {
	if (light.params.z <= 0.0) {
		return vec3<f32>(0.0);
	}
	let offset = light.position.xyz - world;
	let distance = length(offset);
	let to_light = offset / max(distance, 1e-4);
	var strength = lamp_strength(light, to_light, distance);
	// The light grows without an end toward a lamp, and the cells cannot show a peak that is
	// narrower than they are: one of them would shine as a square.
	strength *= distance * distance / (distance * distance + wide * wide);
	if (strength <= 0.0) {
		return vec3<f32>(0.0);
	}
	if (light.params.y > 0.5 && light.params.y <= fog.lamp_shadows.x) {
		var at = (u32(light.params.y) - 1u) * 6u;
		if (!is_spot(light)) {
			at += point_side(-offset);
		}
		let tile = light_shadow_tiles[at];
		if (tile.rect.z > 0.0) {
			strength *= light_tile_light(
				light_shadow_atlas, shadow_sampler, tile, vec4<f32>(0.0), fog.cluster.w, world, vec3<f32>(0.0),
				offset, 0.5,
			);
		}
	}
	return light.color.rgb * (strength * light.params.z * phase(dot(to_light, ray), fog.medium.w));
}

// All the lamps that reach a point of the air.
fn lamps(uv: vec2<f32>, view_z: f32, world: vec3<f32>, ray: vec3<f32>, wide: f32) -> vec3<f32> {
	var sum = vec3<f32>(0.0);
	if (fog.cluster.z < 0.5) {
		for (var i = 0u; i < lights.counts.y; i++) {
			sum += lamp_light(point_lights[i], world, ray, wide);
		}
		return sum;
	}
	var slice = 0u;
	if (view_z >= fog.cluster.x) {
		let past = floor(log(view_z / fog.cluster.x) * fog.cluster.y);
		slice = 1u + u32(clamp(past, 0.0, f32(GRID_Z - 2u)));
	}
	let tile = vec2<u32>(clamp(
		uv * vec2<f32>(f32(GRID_X), f32(GRID_Y)),
		vec2<f32>(0.0),
		vec2<f32>(f32(GRID_X - 1u), f32(GRID_Y - 1u)),
	));
	let stride = arrayLength(&light_grid) / (GRID_X * GRID_Y * GRID_Z);
	let first = ((slice * GRID_Y + tile.y) * GRID_X + tile.x) * stride;
	for (var word = 0u; word < (lights.counts.y + 31u) / 32u; word++) {
		var bits = light_grid[first + word];
		while (bits != 0u) {
			let index = word * 32u + countTrailingZeros(bits);
			bits &= bits - 1u;
			sum += lamp_light(point_lights[index], world, ray, wide);
		}
	}
	return sum;
}

// What a cell is asked about in a frame.
struct Look {
	uv: vec2<f32>,
	view_z: f32,
	world: vec3<f32>,
	// From the eye to it.
	ray: vec3<f32>,
	noise: vec3<f32>,
	// The width of the cell there, in meters.
	wide: f32,
}

fn look_into(id: vec3<u32>) -> Look {
	var out: Look;
	out.noise = cell_noise(id, fog.cells.w);
	out.uv = (vec2<f32>(id.xy) + out.noise.xy) / fog.cells.xy;
	let start = depth_of(f32(id.z) / fog.cells.z, fog.reach);
	out.view_z = depth_of((f32(id.z) + out.noise.z) / fog.cells.z, fog.reach);
	let ndc = screen_to_ndc(out.uv);
	// The look stays in front of what stands there: behind a wall there may be the sun,
	// and a cell is wide enough to reach through.
	let size = vec2<f32>(textureDimensions(depth));
	let d = textureLoad(depth, vec2<i32>(min(out.uv * size, size - 1.0)), 0);
	if (d > 0.0) {
		let hit = camera.inv_view_proj * vec4<f32>(ndc, d, 1.0);
		let there = -(camera.view * vec4<f32>(hit.xyz / hit.w, 1.0)).z;
		if (there < out.view_z) {
			out.view_z = there * 0.98;
			if (there > start) {
				out.view_z = mix(start, out.view_z, out.noise.z);
			}
		}
	}
	out.world = place_at(ndc, out.view_z);
	out.ray = normalize(place_at(ndc, out.view_z + 1.0) - out.world);
	out.wide = length(place_at(ndc + vec2<f32>(2.0 / fog.cells.x, 0.0), out.view_z) - out.world);
	return out;
}

// The light of the sky from all sides, and the flat one.
fn sky_mean() -> vec3<f32> {
	return fog.ambient.rgb + max(sky_harmonics[0].rgb * 0.282095, vec3<f32>(0.0)) * fog.ambient.w;
}

// Writes the cell, with `around` the light that comes to it from all sides.
fn keep(id: vec3<u32>, look: Look, around: vec3<f32>) {
	let thick = thickness(look.world.y, fog.medium);
	var light = around * fog.color.w;
	for (var i = 0u; i < lights.counts.x; i++) {
		let sun = lights.directional[i];
		let strength = sun.direction.w * phase(dot(-sun.direction.xyz, look.ray), fog.medium.w);
		if (strength <= 0.0) {
			continue;
		}
		var lit = 1.0;
		if (sun.color.w > 0.5) {
			lit = sun_light(look.world, look.view_z);
		}
		light += sun.color.rgb * (strength * lit);
	}
	light += lamps(look.uv, look.view_z, look.world, look.ray, look.wide);
	var cell = vec4<f32>(min(light * fog.color.rgb * thick, vec3<f32>(60000.0)), thick);

	if (fog.moved.w > 0.0) {
		// Where the middle of the cell was in the last frame.
		let middle = depth_of((f32(id.z) + 0.5) / fog.cells.z, fog.reach);
		let at = place_at(screen_to_ndc((vec2<f32>(id.xy) + 0.5) / fog.cells.xy), middle) + fog.moved.xyz;
		let clip = fog.before * vec4<f32>(at, 1.0);
		let there = clip.xy / clip.w;
		let share = slice_share(dot(fog.before_depth, vec4<f32>(at, 1.0)), fog.reach);
		if (clip.w > 0.0 && all(abs(there) <= vec2<f32>(1.0)) && share <= 1.0) {
			let kept = textureSampleLevel(
				cells, cell_sampler, vec3<f32>(there.x * 0.5 + 0.5, 0.5 - there.y * 0.5, share), 0.0,
			);
			cell = mix(cell, kept, fog.moved.w);
		}
	}
	textureStore(result, id, cell);
}

@compute @workgroup_size(4, 4, 4)
fn scatter(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id >= textureDimensions(result))) {
		return;
	}
	keep(id, look_into(id), sky_mean());
}

@compute @workgroup_size(4, 4, 4)
fn scatter_field(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id >= textureDimensions(result))) {
		return;
	}
	let look = look_into(id);
	// One side a frame: over the frames it is the mean of all.
	let up = 1.0 - 2.0 * look.noise.y;
	let around = look.noise.x * 2.0 * PI;
	let flat_part = sqrt(max(1.0 - up * up, 0.0));
	let known = air_light(look.world, vec3<f32>(cos(around) * flat_part, up, sin(around) * flat_part));
	keep(id, look, mix(sky_mean(), known.rgb, known.a));
}

@compute @workgroup_size(8, 8, 1)
fn integrate(@builtin(global_invocation_id) id: vec3<u32>) {
	let count = textureDimensions(result);
	if (any(id.xy >= count.xy)) {
		return;
	}
	let ndc = screen_to_ndc((vec2<f32>(id.xy) + 0.5) / vec2<f32>(count.xy));
	// The way along the ray for a meter of depth.
	let way = length(place_at(ndc, 2.0) - place_at(ndc, 1.0));
	var light = vec3<f32>(0.0);
	var left = 1.0;
	var start = 0.0;
	for (var k = 0u; k < count.z; k++) {
		let end = depth_of(f32(k + 1u) / f32(count.z), fog.reach);
		let cell = textureLoad(cells, vec3<u32>(id.xy, k), 0);
		let past = exp(-cell.a * (end - start) * way);
		// The light of the cell, dimmed by the cell itself.
		light += left * cell.rgb * (1.0 - past) / max(cell.a, 1e-7);
		left *= past;
		textureStore(result, vec3<u32>(id.xy, k), vec4<f32>(light, left));
		start = end;
	}
}

// The picture through the fog.
//   p[0]: `reach` of `Fog`; w the number of slices.
//   p[1]: `medium`.
//   p[2]: x how much the sky is fogged past the last slice, y the distance it is taken at.

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> numbers: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var source_depth: texture_depth_2d;
@group(0) @binding(4) var volume: texture_3d<f32>;
@group(0) @binding(5) var scattered: texture_3d<f32>;
@group(0) @binding(6) var<uniform> eye: Camera;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// The volume at a place, smooth across the screen: a cubic B-spline out of four looks.
// Straight lines between the cells show their squares where the light is steep.
fn smooth_volume(at: vec3<f32>) -> vec4<f32> {
	let size = vec2<f32>(textureDimensions(volume).xy);
	let p = at.xy * size - 0.5;
	let low = floor(p);
	let f = p - low;
	let g = 1.0 - f;
	let w0 = g * g * g / 6.0;
	let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
	let w3 = f * f * f / 6.0;
	let w2 = 1.0 - w0 - w1 - w3;
	let first = w0 + w1;
	let second = w2 + w3;
	let a = (low - 0.5 + w1 / first) / size;
	let b = (low + 1.5 + w3 / second) / size;
	return (textureSampleLevel(volume, linear_sampler, vec3<f32>(a, at.z), 0.0) * first.x
		+ textureSampleLevel(volume, linear_sampler, vec3<f32>(b.x, a.y, at.z), 0.0) * second.x) * first.y
		+ (textureSampleLevel(volume, linear_sampler, vec3<f32>(a.x, b.y, at.z), 0.0) * first.x
		+ textureSampleLevel(volume, linear_sampler, vec3<f32>(b, at.z), 0.0) * second.x) * second.y;
}

@fragment
fn apply(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(at.xy);
	let picture = textureLoad(source, pixel, 0);
	let uv = at.xy / vec2<f32>(textureDimensions(source));
	let d = textureLoad(source_depth, pixel, 0);
	let ndc = screen_to_ndc(uv);
	let reach = numbers.p[0];
	let is_sky = d <= 0.0;
	// A point on the ray: that of the surface, or one near the eye.
	let p = eye.inv_view_proj * vec4<f32>(ndc, select(d, 1.0, is_sky), 1.0);
	let place = p.xyz / p.w;
	let q = eye.inv_view_proj * vec4<f32>(ndc, select(1.0, 0.5, d > 0.75 || is_sky), 1.0);
	let other = q.xyz / q.w;
	let place_z = -(eye.view * vec4<f32>(place, 1.0)).z;
	let other_z = -(eye.view * vec4<f32>(other, 1.0)).z;
	// The way along the ray for a meter of depth.
	let step = (other - place) / (other_z - place_z);
	let way = length(step);
	let ray = step / way;

	var z = place_z;
	if (is_sky) {
		z = reach.y;
	}
	let share = slice_share(min(z, reach.y), reach) * reach.w;
	// A cell holds the light up to its far end.
	let through = smooth_volume(vec3<f32>(uv, (share - 0.5) / reach.w));
	var fogged = mix(vec4<f32>(0.0, 0.0, 0.0, 1.0), through, clamp(share, 0.0, 1.0));

	// Past the last slice.
	var rest = max(z - reach.y, 0.0) * way;
	var amount = 1.0;
	if (is_sky) {
		rest = max(numbers.p[2].y - reach.y * way, 0.0);
		amount = numbers.p[2].x;
	}
	if (rest > 0.0 && amount > 0.0) {
		let start = place + step * (reach.y - place_z);
		let x = numbers.p[1].y * rest * ray.y;
		// (1 - exp(-x)) / x, which is 1 where x is 0.
		var shape = 1.0;
		if (abs(x) > 1e-4) {
			shape = (1.0 - exp(min(-x, 40.0))) / x;
		}
		let taken = (1.0 - exp(-thickness(start.y, numbers.p[1]) * rest * shape)) * amount;
		// The light in the last slice goes on.
		let last = textureSampleLevel(scattered, linear_sampler, vec3<f32>(uv, 1.0), 0.0);
		let light = last.rgb / max(last.a, 1e-6);
		fogged = vec4<f32>(fogged.rgb + fogged.a * taken * light, fogged.a * (1.0 - taken));
	}
	return vec4<f32>(picture.rgb * fogged.a + fogged.rgb, picture.a);
}
