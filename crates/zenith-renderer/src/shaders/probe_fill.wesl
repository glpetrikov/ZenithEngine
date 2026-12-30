// zenith-shader: Zenith/probe_fill 3
// Fills the probes of `zenith.light_probes`, some of them each frame.
//
// `place` puts a probe on its place, and out of a wall if it is in one. `send`
// sends its rays through the voxels, and lights what they meet: by the sun, by the
// lamps, and by the probes as they were, so light goes on from wall to wall. `keep`
// makes the mean of what came back over many frames: the light a surface gets for
// each side it may look to, and `keep_sight` how far the probe sees there.
//
// Group 0: the field. Group 1: what the lights are, and what is written.

import package::Zenith::common::{Lights, GpuLight, ShadowTile, KIND_SPOT, KIND_TUBE, sides_of, is_spot, lamp_strength};
import package::Zenith::shadows::{point_side, light_tile_light};
import package::Zenith::probes::{
	field, voxels, probes, probe_light, probe_sight, Probe, PROBES, PROBE_COUNT, STEP, VOXELS, LIGHT_SIDE, SIGHT_SIDE, TAU,
	slot_of, probe_index, square_of, voxel_index, color_of, glow_of, from_octahedral, trace, sky_light, bounced_light, air_light_from,
};

struct Lamps {
	// The shadows of the lamps, `light_shadows` of `Scene`; and the radius of a lamp.
	shadows: vec4<f32>,
	size: vec4<f32>,
}

@group(1) @binding(0) var<uniform> lights: Lights;
@group(1) @binding(1) var<storage, read> point_lights: array<GpuLight>;
@group(1) @binding(2) var<uniform> lamps: Lamps;
@group(1) @binding(3) var light_shadow_atlas: texture_depth_2d;
@group(1) @binding(4) var shadow_sampler: sampler_comparison;
@group(1) @binding(5) var<storage, read> light_shadow_tiles: array<ShadowTile>;
@group(1) @binding(6) var<storage, read_write> placed: array<Probe>;
// The light and the length of each ray.
@group(1) @binding(7) var<storage, read_write> rays: array<vec4<f32>>;
@group(1) @binding(8) var light_result: texture_storage_2d<rgba16float, write>;
@group(1) @binding(9) var sight_result: texture_storage_2d<rgba16float, write>;

// The box and the cell in it of the `i`-th probe of this frame.
fn probe_of(i: u32) -> vec4<i32> {
	let all = PROBE_COUNT * u32(field.counts.x);
	let at = (field.work.x + i) % all;
	let slot = vec3<i32>(
		i32(at % PROBE_COUNT) % PROBES.x,
		(i32(at % PROBE_COUNT) / PROBES.x) % PROBES.y,
		i32(at % PROBE_COUNT) / (PROBES.x * PROBES.y),
	);
	let box = at / PROBE_COUNT;
	// The grid goes around: which cell is it now?
	let first = slot_of(field.boxes[box].first.xyz);
	return vec4<i32>(slot_of(slot - first), i32(box));
}

// Where a probe stands before it is moved out of a wall.
fn stand_of(box: u32, cell: vec3<i32>) -> vec3<f32> {
	return field.boxes[box].corner.xyz + (vec3<f32>(cell) + 0.5) * field.boxes[box].corner.w * f32(STEP);
}

fn gap_at(box: u32, cell: vec3<i32>) -> i32 {
	return i32(voxels[voxel_index(box, clamp(cell, vec3<i32>(0), VOXELS - 1))].x >> 24u);
}

// As many fillings as this is the light worth that a new probe takes over from a coarser
// box. With its first rays alone it would light up what is around it, or darken it, as
// they happened to fall, and the light would jump wherever the camera goes.
const TAKEN_OVER: i32 = 4;

// Whether the coarser box around a place knows its light well.
fn is_known(box: u32, world: vec3<f32>) -> bool {
	if (box >= u32(field.counts.x) || field.boxes[box].first.w == 0) {
		return false;
	}
	let cell = vec3<i32>(floor((world - field.boxes[box].corner.xyz) / (field.boxes[box].corner.w * f32(STEP))));
	if (any(cell < vec3<i32>(0)) || any(cell >= PROBES)) {
		return false;
	}
	let number = field.boxes[box].first.xyz + cell;
	let probe = probes[probe_index(box, slot_of(number))];
	return all(probe.number.xyz == number) && probe.moved.w >= f32(TAKEN_OVER);
}

@compute @workgroup_size(64)
fn place(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.x >= field.work.y) {
		return;
	}
	let chosen = probe_of(id.x);
	let box = u32(chosen.w);
	if (field.boxes[box].first.w == 0) {
		return;
	}
	let number = field.boxes[box].first.xyz + chosen.xyz;
	let index = probe_index(box, slot_of(number));
	let before = probes[index];
	// Out of the wall: the nearest of the places around that is free on all sides.
	let middle = chosen.xyz * STEP + STEP / 2;
	var best = -1.0;
	var shift = vec3<i32>(0);
	var gap = 0;
	for (var i = 0; i < 27; i++) {
		let step = (vec3<i32>(i % 3, (i / 3) % 3, i / 9) - 1) * 3;
		let free = gap_at(box, middle + step);
		let score = f32(min(free, 3)) - 0.2 * length(vec3<f32>(step)) + 1.0;
		if (free > 0 && score > best) {
			best = score;
			shift = step;
			gap = free;
		}
	}
	var probe: Probe;
	probe.number = vec4<i32>(number, 0);
	probe.moved = vec4<f32>(vec3<f32>(shift) * field.boxes[box].corner.w, 1.0);
	if (all(before.number.xyz == number) && before.moved.w > 0.0) {
		probe.moved.w = min(before.moved.w + 1.0, f32(field.work.z));
		probe.number.w = before.number.w;
	} else if (field.work.z >= u32(TAKEN_OVER) && is_known(box + 1u, stand_of(box, chosen.xyz) + probe.moved.xyz)) {
		probe.number.w = TAKEN_OVER;
	}
	if (field.work.z < u32(TAKEN_OVER)) {
		probe.number.w = 0;
	}
	if (gap == 0) {
		probe.moved.w = -1.0;
	}
	placed[index] = probe;
}

// The ray `i` of `count`, evenly spread and turned as a whole each frame.
fn ray(i: u32, count: u32) -> vec3<f32> {
	let z = 1.0 - (2.0 * f32(i) + 1.0) / f32(count);
	let r = sqrt(max(1.0 - z * z, 0.0));
	let a = f32(i) * 2.39996323;
	let d = vec3<f32>(cos(a) * r, sin(a) * r, z);
	return field.turn[0].xyz * d.x + field.turn[1].xyz * d.y + field.turn[2].xyz * d.z;
}

// How much of a lamp reaches the point.
fn lamp_shadow(light: GpuLight, world: vec3<f32>, normal: vec3<f32>, size: f32) -> f32 {
	if (light.params.y < 0.5) {
		return 1.0;
	}
	let to_light = light.position.xyz - world;
	if (light.params.y <= lamps.shadows.x) {
		var at = (u32(light.params.y) - 1u) * 6u;
		if (!is_spot(light)) {
			at += point_side(-to_light);
		}
		let tile = light_shadow_tiles[at];
		if (tile.rect.z > 0.0) {
			return light_tile_light(
				light_shadow_atlas, shadow_sampler, tile, lamps.shadows, max(lamps.size.x, light.params.w), world, normal,
				to_light, 0.5,
			);
		}
	}
	// It has no map, as its light is not in sight. The voxels are coarse: what is close
	// to the lamp is the lamp.
	let distance = length(to_light);
	let reach = distance - 3.0 * size;
	if (reach <= 0.0) {
		return 1.0;
	}
	return select(0.0, 1.0, trace(world, to_light / distance, 0.0, reach).distance < 0.0);
}

fn lamp_light(light: GpuLight, world: vec3<f32>, normal: vec3<f32>, size: f32) -> vec3<f32> {
	let offset = light.position.xyz - world;
	let distance = length(offset);
	let to_light = offset / max(distance, 1e-4);
	let facing = dot(normal, to_light);
	var share = lamp_strength(light, to_light, distance) * facing;
	if (light.color.w < KIND_SPOT + 0.5) {
		// The voxels are coarse: what is close to a lamp is the shade around it, and has the
		// light of it already. Lit from so near it would light the room more than the lamp.
		share *= smoothstep(1.5 * size, 3.0 * size, distance);
	}
	if (facing <= 0.0 || share <= 0.0) {
		return vec3<f32>(0.0);
	}
	return light.color.rgb * share * lamp_shadow(light, world, normal, size);
}

const PI: f32 = 3.14159265;
// More lamps than this do not bounce.
const MOST_LAMPS: u32 = 64u;

// What glows this near to a lamp, in meters, is the lamp as it is seen: its bulb.
const BULB: f32 = 0.3;

// Whether what glows in the voxel around `middle` is the bulb of a lamp. The lamp lights
// the room already. The voxel is much larger than the bulb, and as bright: one ray of
// a hundred would hit it and bring back more light than all the others, and the probes
// would jump with every turn of the rays.
fn is_bulb(middle: vec3<f32>, size: f32) -> bool {
	for (var i = 0u; i < min(lights.counts.y, MOST_LAMPS); i++) {
		let light = point_lights[i];
		if (max(light.color.r, max(light.color.g, light.color.b)) <= 0.0) {
			continue;
		}
		var away = middle - light.position.xyz;
		if (light.color.w > KIND_SPOT + 0.5) {
			// From the nearest place of its surface.
			let long = length(light.axis.xyz);
			let along = light.axis.xyz / max(long, 1e-4);
			away -= along * clamp(dot(away, along), -long, long);
			if (light.color.w < KIND_TUBE - 0.5) {
				let across = cross(light.direction.xyz, along);
				away -= across * clamp(dot(away, across), -light.axis.w, light.axis.w);
			}
		}
		if (length(max(abs(away) - size * 0.5, vec3<f32>(0.0))) < BULB) {
			return true;
		}
	}
	return false;
}

@compute @workgroup_size(64)
fn send(@builtin(global_invocation_id) id: vec3<u32>) {
	let count = field.work.w;
	if (id.y >= field.work.y || id.x >= count) {
		return;
	}
	let at = id.y * count + id.x;
	let chosen = probe_of(id.y);
	let box = u32(chosen.w);
	if (field.boxes[box].first.w == 0) {
		return;
	}
	let probe = probes[probe_index(box, slot_of(field.boxes[box].first.xyz + chosen.xyz))];
	if (probe.moved.w < 0.0) {
		rays[at] = vec4<f32>(0.0);
		return;
	}
	let start = stand_of(box, chosen.xyz) + probe.moved.xyz;
	let direction = ray(id.x, count);
	let hit = trace(start, direction, 0.0, 1e6);
	if (hit.distance < 0.0) {
		rays[at] = vec4<f32>(min(sky_light(direction, 0.4), vec3<f32>(field.limits.x)), 1e6);
		return;
	}
	let normal = hit.normal;
	let world = start + direction * hit.distance + normal * hit.size * 0.6;
	var light = vec3<f32>(0.0);
	for (var i = 0u; i < lights.counts.x; i++) {
		let sun = lights.directional[i];
		let to_light = -normalize(sun.direction.xyz);
		let facing = dot(normal, to_light);
		if (facing <= 0.0) {
			continue;
		}
		if (sun.color.w < 0.5 || trace(world, to_light, 0.0, 1e6).distance < 0.0) {
			light += sun.color.rgb * facing;
		}
	}
	for (var i = 0u; i < min(lights.counts.y, MOST_LAMPS); i++) {
		light += lamp_light(point_lights[i], world, normal, hit.size);
	}
	light /= PI;
	let sides = sides_of(normal);
	if (field.limits.z < 0.5) {
		let again = bounced_light(world, normal, -direction, sides[0], sides[1]);
		light += again.light * again.known;
	}
	// Nothing gives back all the light, or it would grow without end.
	let color = min(color_of(hit.voxel.x), vec3<f32>(0.9));
	var back = light * color;
	if (hit.voxel.y != 0u && !is_bulb(hit.middle, hit.size)) {
		back += glow_of(hit.voxel.y);
	}
	rays[at] = vec4<f32>(min(back, vec3<f32>(field.limits.x)), hit.distance);
}

// The texel of the inside of a square that a texel of its border repeats, and its
// direction: the octahedron is folded over at the edges.
fn direction_at(texel: vec2<i32>, side: i32) -> vec3<f32> {
	var at = texel - 1;
	let last = side - 3;
	let out_x = at.x < 0 || at.x > last;
	let out_y = at.y < 0 || at.y > last;
	at = clamp(at, vec2<i32>(0), vec2<i32>(last));
	if (out_x && out_y) {
		at = vec2<i32>(last) - at;
	} else if (out_x) {
		at.y = last - at.y;
	} else if (out_y) {
		at.x = last - at.x;
	}
	return from_octahedral((vec2<f32>(at) + 0.5) / f32(side - 2) * 2.0 - 1.0);
}

@compute @workgroup_size(8, 8)
fn keep(@builtin(global_invocation_id) id: vec3<u32>) {
	if (id.z >= field.work.y) {
		return;
	}
	let chosen = probe_of(id.z);
	let box = u32(chosen.w);
	let slot = slot_of(field.boxes[box].first.xyz + chosen.xyz);
	let probe = probes[probe_index(box, slot)];
	if (probe.moved.w < 0.0 || field.boxes[box].first.w == 0) {
		return;
	}
	let direction = direction_at(vec2<i32>(id.xy), i32(LIGHT_SIDE));
	let count = field.work.w;
	var sum = vec3<f32>(0.0);
	var whole = 0.0;
	for (var i = 0u; i < count; i++) {
		let weight = dot(direction, ray(i, count));
		if (weight > 0.0) {
			sum += rays[id.z * count + i].rgb * weight;
			whole += weight;
		}
	}
	let texel = square_of(box, slot) * i32(LIGHT_SIDE) + vec2<i32>(id.xy);
	let now = sum / max(whole, 1e-4);
	var before = textureLoad(probe_light, texel, 0).rgb;
	var share = 1.0 / min(probe.moved.w + f32(probe.number.w), f32(max(field.work.z, 1u)));
	if (probe.moved.w < 1.5 && probe.number.w > 0) {
		let taken = air_light_from(box + 1u, stand_of(box, chosen.xyz) + probe.moved.xyz, direction);
		before = select(now, taken.rgb, taken.a > 0.0);
	}
	let was = max(before.r, max(before.g, before.b));
	let is = max(now.r, max(now.g, now.b));
	if (field.limits.y > 0.5 && was > 3.0 * is) {
		// Right after a change what it remembers may be a thousand times too bright (the
		// sun went down, a lamp went out): there is nothing to keep of it.
		share = 1.0;
	}
	textureStore(light_result, texel, vec4<f32>(mix(before, now, share), 1.0));
}

@compute @workgroup_size(8, 8)
fn keep_sight(@builtin(global_invocation_id) id: vec3<u32>) {
	let which = id.z;
	if (which >= field.work.y) {
		return;
	}
	let chosen = probe_of(which);
	let box = u32(chosen.w);
	let slot = slot_of(field.boxes[box].first.xyz + chosen.xyz);
	let probe = probes[probe_index(box, slot)];
	if (probe.moved.w < 0.0 || field.boxes[box].first.w == 0) {
		return;
	}
	let direction = direction_at(vec2<i32>(id.xy), i32(SIGHT_SIDE));
	let count = field.work.w;
	let farthest = field.boxes[box].corner.w * f32(STEP) * 2.0;
	var sum = vec2<f32>(0.0);
	var whole = 0.0;
	for (var i = 0u; i < count; i++) {
		let cosine = dot(direction, ray(i, count));
		if (cosine > 0.0) {
			let weight = pow(cosine, 50.0);
			let length = min(rays[which * count + i].w, farthest);
			sum += vec2<f32>(length, length * length) * weight;
			whole += weight;
		}
	}
	let texel = square_of(box, slot) * i32(SIGHT_SIDE) + vec2<i32>(id.xy);
	let before = textureLoad(probe_sight, texel, 0).rg;
	let now = select(before, sum / max(whole, 1e-6), whole > 1e-5);
	textureStore(sight_result, texel, vec4<f32>(mix(before, now, 1.0 / probe.moved.w), 0.0, 1.0));
}
