// zenith-shader: Zenith/probes 4
// The light field of `zenith.light_probes`: what the passes read that take the
// bounced light from it.
//
// The world around the camera is kept in boxes, each larger and coarser than the
// one before. A box has a grid of voxels (what is there, its color and the light it
// gives off), through which rays are sent, and a grid of probes, each with the
// light that comes to it from every side and how far it sees there.
//
// Group 0 of every shader that imports this is the field.

struct Box {
	// xyz: the corner of the box, relative to the camera, w: the side of a voxel.
	corner: vec4<f32>,
	// xyz: the number of the first probe, counted from the origin of the world. w: 1
	// if the box is filled.
	first: vec4<i32>,
}

struct Field {
	boxes: array<Box, 3>,
	// x: the boxes, y: how strong the sky is, z: the levels of its picture (0: there is
	// none), w: how many times a probe was filled before it counts.
	counts: vec4<f32>,
	// rgb: the light from everywhere, on top of the sky.
	ambient: vec4<f32>,
	// Which probes are filled in this frame: the first, how many, the most frames a
	// probe remembers, the rays of a probe.
	work: vec4<u32>,
	// How the rays of this frame are turned.
	turn: array<vec4<f32>, 3>,
	// x: the brightest light a ray brings back, y: 1 for a while after the light changed,
	// z: 1 while the light of the probes themselves is still that of before.
	limits: vec4<f32>,
}

struct Probe {
	// xyz: how far it stands from its place, to be out of a wall, in meters. w: how many
	// times it was filled, below 0: it is in a wall.
	moved: vec4<f32>,
	// xyz: which probe of the world it is. w: how many fillings the light counts for that
	// it began with, that of a coarser box.
	number: vec4<i32>,
}

@group(0) @binding(0) var<uniform> field: Field;
// x: the color, and in the top byte how far the next thing is, in voxels (0: here).
// y: the light it gives off.
@group(0) @binding(1) var<storage, read> voxels: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> probes: array<Probe>;
// The mean light a white surface gets that looks to a side: a square for each probe,
// unfolded from an octahedron.
@group(0) @binding(3) var probe_light: texture_2d<f32>;
// How far the probe sees to a side, and the square of it.
@group(0) @binding(4) var probe_sight: texture_2d<f32>;
@group(0) @binding(5) var field_sampler: sampler;
// The sky, a level for each roughness.
@group(0) @binding(6) var field_sky: texture_2d<f32>;

const PROBES: vec3<i32> = vec3<i32>(16, 8, 16);
const PROBE_COUNT: u32 = 2048u;
// Voxels between two probes.
const STEP: i32 = 8;
const VOXELS: vec3<i32> = vec3<i32>(128, 64, 128);
const VOXEL_COUNT: u32 = 1048576u;
// The sides of the squares of a probe, with a border of a texel around.
const LIGHT_SIDE: f32 = 8.0;
const SIGHT_SIDE: f32 = 16.0;

const TAU: f32 = 6.2831853;

fn octahedral(n: vec3<f32>) -> vec2<f32> {
	let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
	if (n.z >= 0.0) {
		return p;
	}
	return (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

fn from_octahedral(e: vec2<f32>) -> vec3<f32> {
	var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
	if (n.z < 0.0) {
		n = vec3<f32>((1.0 - abs(e.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), e >= vec2<f32>(0.0)), n.z);
	}
	return normalize(n);
}

// Where a probe is kept: the grid goes around as the camera moves on.
fn slot_of(number: vec3<i32>) -> vec3<i32> {
	return ((number % PROBES) + PROBES) % PROBES;
}

fn probe_index(box: u32, slot: vec3<i32>) -> u32 {
	return box * PROBE_COUNT + u32(slot.x + PROBES.x * (slot.y + PROBES.y * slot.z));
}

// The square of a probe in a picture of squares.
fn square_of(box: u32, slot: vec3<i32>) -> vec2<i32> {
	return vec2<i32>(slot.x + slot.z * PROBES.x, slot.y + i32(box) * PROBES.y);
}

fn square_uv(box: u32, slot: vec3<i32>, direction: vec3<f32>, side: f32) -> vec2<f32> {
	let inside = (octahedral(direction) * 0.5 + 0.5) * (side - 2.0) + 1.0;
	let size = vec2<f32>(f32(PROBES.x * PROBES.z), f32(PROBES.y * 3)) * side;
	return (vec2<f32>(square_of(box, slot)) * side + inside) / size;
}

fn voxel_index(box: u32, cell: vec3<i32>) -> u32 {
	return box * VOXEL_COUNT + u32(cell.x + VOXELS.x * (cell.y + VOXELS.y * cell.z));
}

fn color_of(word: u32) -> vec3<f32> {
	let c = unpack4x8unorm(word).rgb;
	return c * c;
}

fn glow_of(word: u32) -> vec3<f32> {
	if (word == 0u) {
		return vec3<f32>(0.0);
	}
	let c = unpack4x8unorm(word).rgb;
	return c * exp2((f32(word >> 24u) - 128.0) / 8.0);
}

struct Hit {
	// How far it is in meters; below 0: the ray met nothing.
	distance: f32,
	voxel: vec2<u32>,
	// The side of the voxel the ray came in through.
	normal: vec3<f32>,
	// The middle of the voxel, relative to the camera, and its side in meters.
	middle: vec3<f32>,
	size: f32,
}

// Sends a ray from `start` (relative to the camera) as far as `reach`. What is nearer
// than `skip` does not count.
fn trace(start: vec3<f32>, direction: vec3<f32>, skip: f32, reach: f32) -> Hit {
	var hit: Hit;
	hit.distance = -1.0;
	let way = select(direction, vec3<f32>(1e-6), abs(direction) < vec3<f32>(1e-6));
	let forward = way > vec3<f32>(0.0);
	var t = skip;
	var side = -sign(way) * vec3<f32>(vec3<f32>(abs(way)) >= vec3<f32>(max(abs(way.x), max(abs(way.y), abs(way.z)))));
	let boxes = u32(field.counts.x);
	for (var i = 0u; i < boxes; i++) {
		if (field.boxes[i].first.w == 0) {
			continue;
		}
		let size = field.boxes[i].corner.w;
		let begin = (start - field.boxes[i].corner.xyz) / size;
		for (var step = 0; step < 160; step++) {
			let at = begin + way * (t / size);
			let cell = vec3<i32>(floor(at));
			if (any(cell < vec3<i32>(0)) || any(cell >= VOXELS)) {
				break;
			}
			let voxel = voxels[voxel_index(i, cell)];
			let empty = i32(voxel.x >> 24u);
			if (empty == 0) {
				hit.distance = t;
				hit.voxel = voxel;
				hit.normal = side;
				hit.middle = field.boxes[i].corner.xyz + (vec3<f32>(cell) + 0.5) * size;
				hit.size = size;
				return hit;
			}
			// To the end of the empty cube around.
			let end = vec3<f32>(select(cell - (empty - 1), cell + empty, forward));
			let ends = (end - begin) / way;
			let nearest = min(ends.x, min(ends.y, ends.z));
			side = -sign(way) * vec3<f32>(ends <= vec3<f32>(nearest));
			t = max(nearest * size, t) + size * 0.002;
			if (t > reach) {
				return hit;
			}
		}
	}
	return hit;
}

// The sky as a surface of `roughness` sees it, and the light from everywhere.
fn sky_light(direction: vec3<f32>, roughness: f32) -> vec3<f32> {
	var light = field.ambient.rgb;
	if (field.counts.z > 0.0) {
		let level = roughness * (field.counts.z - 1.0);
		let edge = 0.5 / f32(textureDimensions(field_sky, u32(ceil(level))).y);
		let u = atan2(direction.z, direction.x) / TAU + 0.5;
		let v = clamp(acos(clamp(direction.y, -1.0, 1.0)) * 2.0 / TAU, edge, 1.0 - edge);
		light += field.counts.y * textureSampleLevel(field_sky, field_sampler, vec2<f32>(u, v), level).rgb;
	}
	return light;
}

// How far a place is from the edge of the box `i`, in probes; below 0: outside.
fn inside_box(i: u32, world: vec3<f32>) -> f32 {
	let spacing = field.boxes[i].corner.w * f32(STEP);
	let at = (world - field.boxes[i].corner.xyz) / spacing;
	let left = min(at, vec3<f32>(PROBES) - at);
	return min(left.x, min(left.y, left.z));
}

struct Bounced {
	// The mean light a white surface gets, and the share it grows by when the surface
	// leans 45 degrees to each of the two sides given.
	light: vec3<f32>,
	lean: vec2<f32>,
	// How much of it the probes know.
	known: f32,
}

// The light of the probes of a box on a surface at `world`. `view`: to the eye.
fn box_light(
	i: u32,
	world: vec3<f32>,
	normal: vec3<f32>,
	view: vec3<f32>,
	side_a: vec3<f32>,
	side_b: vec3<f32>,
) -> Bounced {
	var out: Bounced;
	let size = field.boxes[i].corner.w;
	let corner = field.boxes[i].corner.xyz;
	let spacing = size * f32(STEP);
	// A bit off the surface, or it would hide the probes from itself.
	let place = world + (normal * 1.2 + view * 0.6) * size;
	let at = (place - corner) / spacing - 0.5;
	let low = vec3<i32>(floor(at));
	let share = at - vec3<f32>(low);
	let lean_a = normalize(normal + side_a);
	let lean_b = normalize(normal + side_b);
	var sum = vec3<f32>(0.0);
	var sums = vec2<f32>(0.0);
	var whole = 0.0;
	var known = 0.0;
	for (var n = 0; n < 8; n++) {
		let pick = vec3<i32>(n & 1, (n >> 1u) & 1, n >> 2u);
		let cell = low + pick;
		if (any(cell < vec3<i32>(0)) || any(cell >= PROBES)) {
			continue;
		}
		let number = field.boxes[i].first.xyz + cell;
		let slot = slot_of(number);
		let probe = probes[probe_index(i, slot)];
		if (probe.moved.w < field.counts.w || any(probe.number.xyz != number)) {
			continue;
		}
		let near = mix(vec3<f32>(1.0) - share, share, vec3<f32>(pick));
		let by_place = near.x * near.y * near.z;
		known += by_place;
		let stands = corner + (vec3<f32>(cell) + 0.5) * spacing + probe.moved.xyz;
		let from_probe = place - stands;
		let distance = max(length(from_probe), 1e-4);
		let to_probe = normalize(stands - world);
		// A probe behind the surface says little about it.
		let facing = (dot(to_probe, normal) + 1.0) * 0.5;
		var weight = facing * facing + 0.05;
		// How likely the probe sees the place, by how far it sees there.
		let sight = textureSampleLevel(
			probe_sight, field_sampler, square_uv(i, slot, from_probe / distance, SIGHT_SIDE), 0.0,
		).rg;
		if (distance > sight.x) {
			let spread = max(abs(sight.y - sight.x * sight.x), size * size * 0.1);
			let past = distance - sight.x;
			let seen = spread / (spread + past * past);
			weight *= max(seen * seen * seen, 0.0002);
		}
		// Small weights are made smaller: they are where light leaks in.
		if (weight < 0.2) {
			weight *= weight * weight / (0.2 * 0.2);
		}
		weight *= by_place + 1e-4;
		let light = textureSampleLevel(probe_light, field_sampler, square_uv(i, slot, normal, LIGHT_SIDE), 0.0).rgb;
		let toward_a = textureSampleLevel(probe_light, field_sampler, square_uv(i, slot, lean_a, LIGHT_SIDE), 0.0).rgb;
		let toward_b = textureSampleLevel(probe_light, field_sampler, square_uv(i, slot, lean_b, LIGHT_SIDE), 0.0).rgb;
		sum += light * weight;
		sums += vec2<f32>(brightness(toward_a), brightness(toward_b)) * weight;
		whole += weight;
	}
	if (whole <= 0.0) {
		return out;
	}
	out.light = sum / whole;
	let middle = max(brightness(out.light), 1e-5);
	out.lean = sums / whole / middle - 1.0;
	out.known = clamp(known * 4.0, 0.0, 1.0);
	return out;
}

fn brightness(c: vec3<f32>) -> f32 {
	return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The bounced light on a surface: from the finest box that knows the place, which
// goes over into the next one at its edge, and at the edge of the last there is no
// more (`known`).
fn bounced_light(
	world: vec3<f32>,
	normal: vec3<f32>,
	view: vec3<f32>,
	side_a: vec3<f32>,
	side_b: vec3<f32>,
) -> Bounced {
	var out: Bounced;
	var left = 1.0;
	let boxes = u32(field.counts.x);
	for (var i = 0u; i < boxes && left > 0.001; i++) {
		if (field.boxes[i].first.w == 0) {
			continue;
		}
		let inside = clamp(inside_box(i, world) - 0.5, 0.0, 1.0);
		if (inside <= 0.0) {
			continue;
		}
		let here = box_light(i, world, normal, view, side_a, side_b);
		let part = left * inside * here.known;
		out.light += here.light * part;
		out.lean += here.lean * part;
		out.known += part;
		left -= part;
	}
	if (out.known > 0.0) {
		out.light /= out.known;
		out.lean /= out.known;
	}
	return out;
}

// The light that comes to a point of the air from the half of the world around `side`
// (rgb), and how much of it the probes know (a). It is `bounced_light` for no surface.
fn air_light(world: vec3<f32>, side: vec3<f32>) -> vec4<f32> {
	return air_light_from(0u, world, side);
}

// The same without the boxes before `first`.
fn air_light_from(first: u32, world: vec3<f32>, side: vec3<f32>) -> vec4<f32> {
	var out = vec4<f32>(0.0);
	var left = 1.0;
	let boxes = u32(field.counts.x);
	for (var i = first; i < boxes && left > 0.001; i++) {
		if (field.boxes[i].first.w == 0) {
			continue;
		}
		let inside = clamp(inside_box(i, world) - 0.5, 0.0, 1.0);
		if (inside <= 0.0) {
			continue;
		}
		let size = field.boxes[i].corner.w;
		let corner = field.boxes[i].corner.xyz;
		let spacing = size * f32(STEP);
		let at = (world - corner) / spacing - 0.5;
		let low = vec3<i32>(floor(at));
		let share = at - vec3<f32>(low);
		var sum = vec3<f32>(0.0);
		var whole = 0.0;
		var known = 0.0;
		for (var n = 0; n < 8; n++) {
			let pick = vec3<i32>(n & 1, (n >> 1u) & 1, n >> 2u);
			let cell = low + pick;
			if (any(cell < vec3<i32>(0)) || any(cell >= PROBES)) {
				continue;
			}
			let number = field.boxes[i].first.xyz + cell;
			let slot = slot_of(number);
			let probe = probes[probe_index(i, slot)];
			if (probe.moved.w < field.counts.w || any(probe.number.xyz != number)) {
				continue;
			}
			let near = mix(vec3<f32>(1.0) - share, share, vec3<f32>(pick));
			var weight = near.x * near.y * near.z;
			known += weight;
			let from_probe = world - (corner + (vec3<f32>(cell) + 0.5) * spacing + probe.moved.xyz);
			let distance = max(length(from_probe), 1e-4);
			let sight = textureSampleLevel(
				probe_sight, field_sampler, square_uv(i, slot, from_probe / distance, SIGHT_SIDE), 0.0,
			).rg;
			if (distance > sight.x) {
				let spread = max(abs(sight.y - sight.x * sight.x), size * size * 0.1);
				let past = distance - sight.x;
				let seen = spread / (spread + past * past);
				weight *= max(seen * seen * seen, 0.0002);
			}
			weight += 1e-6;
			let light = textureSampleLevel(probe_light, field_sampler, square_uv(i, slot, side, LIGHT_SIDE), 0.0).rgb;
			sum += light * weight;
			whole += weight;
		}
		if (whole > 0.0) {
			let part = left * inside * clamp(known * 4.0, 0.0, 1.0);
			out += vec4<f32>(sum / whole, 1.0) * part;
			left -= part;
		}
	}
	return vec4<f32>(out.rgb / max(out.a, 1e-5), out.a);
}
