// zenith-shader: Zenith/atmosphere 1
// The tables of `zenith.atmosphere` (see `air.wesl`). When the air changes: `way_out`,
// the light that is left on the way from a height out of the air, and `scatter`, the
// light that was scattered more than once. When the sun or the eye goes on: `sky`, the
// sky as the eye sees it, and `picture`, the same as an equirectangular picture, for
// what asks for one (the light of the sky).

import package::Zenith::air::{
	Air, medium_at, height_after, to_ground, to_space, way_out_of, sun_share, walk, sky_direction_of, sky_color,
	texel_share,
};

@group(0) @binding(0) var<uniform> air: Air;
@group(0) @binding(1) var table: sampler;
@group(0) @binding(2) var way_out_table: texture_2d<f32>;
@group(0) @binding(3) var scatter_table: texture_2d<f32>;
@group(0) @binding(4) var sky_table: texture_2d<f32>;
@group(0) @binding(5) var result: texture_storage_2d<rgba16float, write>;

const PI: f32 = 3.14159265;

fn share_of(id: vec2<u32>) -> vec2<f32> {
	return texel_share((vec2<f32>(id) + 0.5) / vec2<f32>(textureDimensions(result)), vec2<f32>(textureDimensions(result)));
}

@compute @workgroup_size(8, 8)
fn way_out(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id.xy >= textureDimensions(result))) {
		return;
	}
	let from_where = way_out_of(air, share_of(id.xy));
	let reach = to_space(air, from_where.x, from_where.y);
	let steps = 64.0;
	var sum = vec3<f32>(0.0);
	for (var i = 0.0; i < steps; i += 1.0) {
		let there = height_after(air, from_where.x, from_where.y, reach * (i + 0.5) / steps);
		sum += medium_at(air, there).extinction;
	}
	textureStore(result, id.xy, vec4<f32>(exp(-sum * reach / steps), 1.0));
}

@compute @workgroup_size(8, 8)
fn scatter(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id.xy >= textureDimensions(result))) {
		return;
	}
	let share = share_of(id.xy);
	let sun = share.x * 2.0 - 1.0;
	let sun_way = vec3<f32>(sqrt(max(1.0 - sun * sun, 0.0)), sun, 0.0);
	let h = max(share.y * air.planet.y, 0.001);
	let radius = air.planet.x + h;
	let even = 1.0 / (4.0 * PI);
	let looks = 64.0;
	let steps = 20.0;
	// The light that was scattered twice, and the share that is scattered again each time.
	var light = vec3<f32>(0.0);
	var again = vec3<f32>(0.0);
	for (var i = 0.0; i < looks; i += 1.0) {
		let y = 1.0 - (2.0 * i + 1.0) / looks;
		let flat_part = sqrt(1.0 - y * y);
		let way = vec3<f32>(cos(i * 2.39996323) * flat_part, y, sin(i * 2.39996323) * flat_part);
		let ground = to_ground(air, h, y);
		let reach = select(to_space(air, h, y), ground, ground > 0.0);
		var left = vec3<f32>(1.0);
		for (var k = 0.0; k < steps; k += 1.0) {
			let t = reach * (k + 0.5) / steps;
			let there = height_after(air, h, y, t);
			let mu = clamp((radius * sun + t * dot(way, sun_way)) / (air.planet.x + there), -1.0, 1.0);
			let medium = medium_at(air, there);
			let past = exp(-medium.extinction * reach / steps);
			let scattered = medium.rayleigh + medium.mie;
			let part = left * scattered * (1.0 - past) / medium.extinction;
			light += part * sun_share(air, way_out_table, table, there, mu) * even;
			again += part;
			left *= past;
		}
		if (ground > 0.0) {
			let mu = clamp((radius * sun + ground * dot(way, sun_way)) / air.planet.x, -1.0, 1.0);
			light += left * sun_share(air, way_out_table, table, 0.0, mu) * max(mu, 0.0) * air.ground.rgb / PI;
		}
	}
	textureStore(result, id.xy, vec4<f32>(light / looks / (1.0 - again / looks), 1.0));
}

@compute @workgroup_size(8, 8)
fn sky(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id.xy >= textureDimensions(result))) {
		return;
	}
	let seen = sky_direction_of(air, share_of(id.xy));
	// From over x to over the sun.
	let flat_sun = air.sun.xz / max(length(air.sun.xz), 1e-5);
	let way = vec3<f32>(
		seen.x * flat_sun.x - seen.z * flat_sun.y, seen.y, seen.x * flat_sun.y + seen.z * flat_sun.x,
	);
	let h = air.planet.z;
	let ground = to_ground(air, h, way.y);
	let reach = select(to_space(air, h, way.y), ground, ground > 0.0);
	let stretch = walk(air, way_out_table, scatter_table, table, h, way, reach, 40.0);
	var light = stretch.light;
	if (ground > 0.0) {
		let mu = clamp(((air.planet.x + h) * air.sun.y + ground * dot(way, air.sun.xyz)) / air.planet.x, -1.0, 1.0);
		light += stretch.left * sun_share(air, way_out_table, table, 0.0, mu) * max(mu, 0.0) * air.ground.rgb / PI;
	}
	textureStore(result, id.xy, vec4<f32>(min(light * air.light.rgb, vec3<f32>(60000.0)), 1.0));
}

@compute @workgroup_size(8, 8)
fn picture(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id.xy >= textureDimensions(result))) {
		return;
	}
	let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(textureDimensions(result));
	let around = (uv.x - 0.5) * 2.0 * PI;
	let down = uv.y * PI;
	let way = vec3<f32>(sin(down) * cos(around), cos(down), sin(down) * sin(around));
	textureStore(result, id.xy, vec4<f32>(sky_color(air, sky_table, table, way), 1.0));
}
