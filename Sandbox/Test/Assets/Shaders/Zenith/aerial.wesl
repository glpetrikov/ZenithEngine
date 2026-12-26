// zenith-shader: Zenith/aerial 1
// The air between the eye and what is far away: mountains get pale and blue.
//
// `fill` (compute) works out for the cells of what the camera sees how much light the
// air up to there sends, and what it leaves of the light behind it (the mean of the
// colors in `a`). `apply` draws the picture through it, by the depth of each pixel.

import package::Zenith::common::Camera;
import package::Zenith::air::{Air, medium_at, height_after, rayleigh_phase, mie_phase, sun_share, all_sides};

struct Reach {
	// x: how far the cells go in kilometers, y: how many kilometers a meter counts for.
	size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> air: Air;
@group(0) @binding(1) var<uniform> camera: Camera;
@group(0) @binding(2) var<uniform> reach: Reach;
@group(0) @binding(3) var table: sampler;
@group(0) @binding(4) var way_out: texture_2d<f32>;
@group(0) @binding(5) var scattered: texture_2d<f32>;
@group(0) @binding(6) var result: texture_storage_3d<rgba16float, write>;

fn ray_of(to_world: mat4x4<f32>, uv: vec2<f32>) -> vec3<f32> {
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
	let near = to_world * vec4<f32>(ndc, 1.0, 1.0);
	let far = to_world * vec4<f32>(ndc, 0.5, 1.0);
	return normalize(far.xyz / far.w - near.xyz / near.w);
}

@compute @workgroup_size(8, 8)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
	let size = textureDimensions(result);
	if (any(id.xy >= size.xy)) {
		return;
	}
	let way = ray_of(camera.inv_view_proj, (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size.xy));
	let h = air.planet.z;
	let cosine = dot(way, air.sun.xyz);
	let rayleigh = rayleigh_phase(cosine);
	let mie = mie_phase(cosine, air.mie.w);
	var light = vec3<f32>(0.0);
	var left = vec3<f32>(1.0);
	var start = 0.0;
	let parts = 2u;
	for (var i = 0u; i < size.z * parts; i++) {
		let share = f32(i + 1u) / f32(size.z * parts);
		let end = reach.size.x * share * share;
		let t = 0.5 * (start + end);
		// What stands lower than the ground of the planet is on it.
		let there = max(height_after(air, h, way.y, t), 0.0);
		let mu = clamp(((air.planet.x + h) * air.sun.y + t * cosine) / (air.planet.x + there), -1.0, 1.0);
		let medium = medium_at(air, there);
		let past = exp(-medium.extinction * (end - start));
		let sent = sun_share(air, way_out, table, there, mu) * (medium.rayleigh * rayleigh + medium.mie * mie)
			+ all_sides(air, scattered, table, there, mu) * (medium.rayleigh + medium.mie);
		light += left * sent * (1.0 - past) / medium.extinction;
		left *= past;
		start = end;
		if (i % parts == parts - 1u) {
			let whole = dot(left, vec3<f32>(1.0 / 3.0));
			textureStore(result, vec3<u32>(id.xy, i / parts), vec4<f32>(min(light * air.light.rgb, vec3<f32>(60000.0)), whole));
		}
	}
}

struct Params {
	p: array<vec4<f32>, 16>,
}

// p[0]: x as `Reach`, y too, z the number of slices.
@group(0) @binding(0) var<uniform> numbers: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var volume: texture_3d<f32>;
@group(0) @binding(5) var<uniform> eye: Camera;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn apply(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
	let pixel = vec2<i32>(at.xy);
	let color = textureLoad(source, pixel, 0);
	let d = textureLoad(depth, pixel, 0);
	// The sky has its air already.
	if (d <= 0.0) {
		return color;
	}
	let uv = at.xy / vec2<f32>(textureDimensions(source));
	let p = eye.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
	let away = length(p.xyz / p.w) * numbers.p[0].y;
	let slices = numbers.p[0].z;
	let share = sqrt(clamp(away / numbers.p[0].x, 0.0, 1.0)) * slices;
	let through = textureSampleLevel(volume, linear_sampler, vec3<f32>(uv, (share - 0.5) / slices), 0.0);
	// In the first slice there is as much less of it as it is nearer.
	let part = clamp(share * share, 0.0, 1.0);
	return vec4<f32>(color.rgb * mix(1.0, through.a, part) + through.rgb * part, color.a);
}
