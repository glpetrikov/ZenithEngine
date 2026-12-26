// zenith-shader: Zenith/reflections 2
// What a glossy surface mirrors: things on the screen, and where the screen does not
// have them the pictures of the reflection probes.
//
// The steps: `trace` (a ray for each pixel through the depth, spread by the roughness; it
// takes the color of the last frame where it hits), `keep` (the mean over the frames),
// `blur` (a few times, each wider, the rougher the more) and `join` (to the full size,
// with the probes behind). The alpha is how much is known: the rest is the sky.
//
// Until `join` the color is multiplied by the alpha.
//
// The numbers:
//   p[0]: x the length of a ray in meters, y the most steps, z how thick a thing is in
//         meters, w the roughness from which no ray is sent.
//   p[1]: x the number of the frame, y the step of the blur in texels, z 1 if there is a
//         history, w the pixels of the picture for a texel.
//   p[2]: x how strong the reflections of the screen are, y the brightest light a ray
//         brings back, z the probes, w the last level of their pictures.

import package::Zenith::common::Camera;
import package::Zenith::brdf::main_direction;

struct Params {
	p: array<vec4<f32>, 16>,
}

struct Probe {
	// Where the picture was taken from, relative to the camera; w: how strong it is.
	place: vec4<f32>,
	// The axes of the box.
	axis_x: vec4<f32>,
	axis_y: vec4<f32>,
	axis_z: vec4<f32>,
	// The middle of the box along its axes, seen from the place; w: the blend distance.
	middle: vec4<f32>,
	// Half the sides; w: the layer of the picture.
	half_size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
// Of `trace`.
@group(0) @binding(2) var depth_map: texture_2d<f32>;
@group(0) @binding(3) var gloss_map: texture_2d<f32>;
@group(0) @binding(4) var velocity_map: texture_2d<f32>;
@group(0) @binding(5) var last_color: texture_2d<f32>;
@group(0) @binding(6) var<uniform> camera: Camera;
// Of the others.
@group(0) @binding(5) var picture: texture_2d<f32>;
@group(0) @binding(7) var history: texture_2d<f32>;
@group(0) @binding(7) var probe_pictures: texture_2d_array<f32>;
@group(0) @binding(8) var<uniform> probes: array<Probe, 16>;
// Of `cover`.
@group(0) @binding(2) var bare_gloss: texture_2d<f32>;
@group(0) @binding(3) var decal_layers: texture_2d_array<f32>;
@group(0) @binding(4) var<uniform> eye: Camera;

const PI: f32 = 3.14159265;

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: VertexOutput;
	out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
	return out;
}

fn decode_normal(packed: vec2<f32>) -> vec3<f32> {
	let e = packed * 2.0 - 1.0;
	var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
	if (n.z < 0.0) {
		n = vec3<f32>((1.0 - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)), n.z);
	}
	return normalize(n);
}

// The pixel of the picture a texel stands for.
fn pixel_of(texel: vec2<i32>) -> vec2<i32> {
	return min(texel * i32(params.p[1].w), vec2<i32>(textureDimensions(depth_map)) - 1);
}

// The place in view space of a pixel at a depth (reversed, infinite far), without the
// jitter of the anti-aliasing.
fn view_position(p: vec2<i32>, d: f32) -> vec3<f32> {
	return place_at((vec2<f32>(p) + 0.5) / vec2<f32>(textureDimensions(depth_map)), camera.viewport.z / max(d, 1e-9));
}

// The place in view space that is seen at `uv`, `far` away along the view.
fn place_at(uv: vec2<f32>, far: f32) -> vec3<f32> {
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0) - camera.jitter.xy;
	return vec3<f32>(ndc.x * far / camera.proj[0][0], ndc.y * far / camera.proj[1][1], -far);
}

fn screen_uv(at: vec3<f32>) -> vec2<f32> {
	let ndc = vec2<f32>(at.x * camera.proj[0][0], at.y * camera.proj[1][1]) / -at.z + camera.jitter.xy;
	return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

// Two numbers in 0..1 for a pixel and a frame.
fn noise(p: vec2<i32>) -> vec2<f32> {
	let at = vec2<f32>(p) + 5.588238 * f32(i32(params.p[1].x) & 63);
	return vec2<f32>(
		fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715)))),
		fract(52.9829189 * fract(dot(at.yx + 47.3, vec2<f32>(0.06711056, 0.00583715)))),
	);
}

// A direction in which a surface of `roughness` mirrors: the half vectors are those of
// GGX, without the rarest, which would only be noise.
fn mirrored(view: vec3<f32>, normal: vec3<f32>, roughness: f32, share: vec2<f32>) -> vec3<f32> {
	let straight = reflect(-view, normal);
	if (roughness < 0.02) {
		return straight;
	}
	let a2 = roughness * roughness * roughness * roughness;
	let x = share.x * 0.75;
	let up = sqrt((1.0 - x) / (1.0 + (a2 - 1.0) * x));
	let side = sqrt(max(1.0 - up * up, 0.0));
	var helper = vec3<f32>(0.0, 1.0, 0.0);
	if (abs(normal.y) > 0.9) {
		helper = vec3<f32>(1.0, 0.0, 0.0);
	}
	let tangent = normalize(cross(helper, normal));
	let bitangent = cross(normal, tangent);
	let turn = share.y * 2.0 * PI;
	let h = tangent * (side * cos(turn)) + bitangent * (side * sin(turn)) + normal * up;
	let way = reflect(-view, h);
	return select(straight, way, dot(way, normal) > 0.0);
}

// How far the thing at a place of the screen is; very far: there is none.
fn distance_at(uv: vec2<f32>, size: vec2<f32>) -> f32 {
	let d = textureLoad(depth_map, vec2<i32>(uv * size), 0).r;
	return select(1e9, camera.viewport.z / d, d > 0.0);
}

fn encode_normal(n: vec3<f32>) -> vec2<f32> {
	let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
	var e = p;
	if (n.z < 0.0) {
		e = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
	}
	return e * 0.5 + 0.5;
}

// The gloss of the pre-pass with the decals on it: it does not know them
// (`decals.wesl` says what is in the layers).
@fragment
fn cover(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let below = textureLoad(bare_gloss, p, 0);
	let bent = textureLoad(decal_layers, p, 1, 0);
	let rest = textureLoad(decal_layers, p, 2, 0);
	var packed = below.xy;
	if (bent.a < 1.0) {
		let on_top = (eye.view * vec4<f32>(bent.xyz * 2.0 - (1.0 - bent.a), 0.0)).xyz;
		packed = encode_normal(normalize(decode_normal(below.xy) * bent.a + on_top));
	}
	return vec4<f32>(packed, below.z * rest.a + rest.r, below.w);
}

@fragment
fn trace(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = pixel_of(vec2<i32>(in.clip.xy));
	let d = textureLoad(depth_map, p, 0).r;
	let gloss = textureLoad(gloss_map, p, 0);
	let roughest = params.p[0].w;
	if (d <= 0.0 || gloss.z >= roughest) {
		return vec4<f32>(0.0);
	}
	let size = vec2<f32>(textureDimensions(depth_map));
	let near = camera.viewport.z;
	let place = view_position(p, d);
	let view = normalize(-place);
	var normal = decode_normal(gloss.xy);
	let facing = dot(normal, view);
	if (facing < 0.02) {
		normal = normalize(normal + view * (0.02 - facing));
	}
	let share = noise(vec2<i32>(in.clip.xy));
	let way = mirrored(view, normal, gloss.z, share);

	let start = place + normal * (0.002 * -place.z + 0.002);
	var reach = params.p[0].x;
	if (way.z > 0.0) {
		reach = min(reach, (-near * 1.05 - start.z) / way.z);
	}
	if (reach <= 0.0) {
		return vec4<f32>(0.0);
	}
	let end = start + way * reach;
	let from_uv = screen_uv(start);
	let along = screen_uv(end) - from_uv;
	// The part of the way that is on the screen.
	let to_edge = (select(vec2<f32>(0.0), vec2<f32>(1.0), along > vec2<f32>(0.0)) - from_uv)
		/ select(along, vec2<f32>(1e-6), abs(along) < vec2<f32>(1e-6));
	let last = clamp(min(to_edge.x, to_edge.y), 0.0, 1.0);
	let pixels = max(abs(along.x) * size.x, abs(along.y) * size.y) * last;
	let steps = clamp(ceil(pixels), 1.0, params.p[0].y);
	// On the screen one over the distance goes evenly.
	let near_part = 1.0 / -start.z;
	let far_part = 1.0 / -end.z;
	let thick = params.p[0].z;
	var before = 0.0;
	var before_far = -start.z;
	for (var i = 0.0; i < steps; i += 1.0) {
		// Closer steps at the start: what stands on a floor must meet its picture.
		let now = pow((i + 0.3 + 0.7 * share.y) / steps, 1.4) * last;
		let uv = from_uv + along * now;
		if (any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
			break;
		}
		let far = 1.0 / mix(near_part, far_part, now);
		let behind = far - distance_at(uv, size);
		if (behind > 0.0 && behind < thick + abs(far - before_far)) {
			// Between the last two steps: where does it go in?
			var low = before;
			var high = now;
			for (var k = 0; k < 6; k++) {
				let middle = 0.5 * (low + high);
				let deep = 1.0 / mix(near_part, far_part, middle) - distance_at(from_uv + along * middle, size);
				if (deep > 0.0) {
					high = middle;
				} else {
					low = middle;
				}
			}
			let hit_uv = from_uv + along * high;
			let q = vec2<i32>(hit_uv * size);
			let hit_far = 1.0 / mix(near_part, far_part, high);
			let there = decode_normal(textureLoad(gloss_map, q, 0).xy);
			if (abs(hit_far - distance_at(hit_uv, size)) < thick && dot(there, way) < 0.1) {
				let was = hit_uv - textureLoad(velocity_map, q, 0).xy;
				if (any(was < vec2<f32>(0.0)) || any(was >= vec2<f32>(1.0))) {
					return vec4<f32>(0.0);
				}
				let light = textureSampleLevel(last_color, linear_sampler, was, 0.0).rgb;
				// It fades to the edge of the screen, where it would end all at once, to the end of
				// the ray, and where rays are not sent any more.
				let edge = min(hit_uv, 1.0 - hit_uv);
				var known = clamp(min(edge.x, edge.y) / 0.06, 0.0, 1.0);
				known *= 1.0 - smoothstep(0.7, 1.0, distance(place_at(hit_uv, hit_far), start) / params.p[0].x);
				known *= 1.0 - smoothstep(0.7 * roughest, roughest, gloss.z);
				// Of what looks at the camera only the back would be seen.
				known *= 1.0 - smoothstep(0.6, 0.95, way.z);
				known *= params.p[2].x;
				return vec4<f32>(clamp(light, vec3<f32>(0.0), vec3<f32>(params.p[2].y)) * known, known);
			}
		}
		before = now;
		before_far = far;
	}
	return vec4<f32>(0.0);
}

fn inside(p: vec2<i32>) -> vec2<i32> {
	return clamp(p, vec2<i32>(0), vec2<i32>(textureDimensions(picture)) - 1);
}

@fragment
fn keep(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let now = textureLoad(picture, p, 0);
	if (params.p[1].z < 0.5) {
		return now;
	}
	let full = pixel_of(p);
	let before_uv = in.uv - textureLoad(velocity_map, full, 0).xy;
	if (any(before_uv < vec2<f32>(0.0)) || any(before_uv >= vec2<f32>(1.0))) {
		return now;
	}
	// The history may not be farther from this frame than the pixels around are: what
	// is gone does not stay behind as a ghost.
	var mean = vec4<f32>(0.0);
	var squares = vec4<f32>(0.0);
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			let there = textureLoad(picture, inside(p + vec2<i32>(x, y)), 0);
			mean += there;
			squares += there * there;
		}
	}
	mean /= 9.0;
	let spread = sqrt(max(squares / 9.0 - mean * mean, vec4<f32>(0.0))) * 1.5 + 0.002;
	let before = clamp(textureSampleLevel(history, linear_sampler, before_uv, 0.0), mean - spread, mean + spread);
	return mix(before, now, 0.1);
}

// A bright spot counts less: it would be seen as a square.
fn dimmed(c: vec4<f32>) -> f32 {
	return 1.0 / (1.0 + max(c.r, max(c.g, c.b)));
}

@fragment
fn blur(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let middle = textureLoad(picture, p, 0);
	let full = pixel_of(p);
	let gloss = textureLoad(gloss_map, full, 0);
	let d = textureLoad(depth_map, full, 0).r;
	let wide = smoothstep(0.03, 0.3, gloss.z);
	if (d <= 0.0 || wide <= 0.0 || gloss.z >= params.p[0].w) {
		return middle;
	}
	let far = camera.viewport.z / d;
	let normal = decode_normal(gloss.xy);
	let step = i32(params.p[1].y);
	var whole = 4.0 * dimmed(middle);
	var sum = middle * whole;
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			if (x == 0 && y == 0) {
				continue;
			}
			let q = inside(p + vec2<i32>(x, y) * step);
			let q_full = pixel_of(q);
			let q_d = textureLoad(depth_map, q_full, 0).r;
			if (q_d <= 0.0) {
				continue;
			}
			let there = textureLoad(picture, q, 0);
			let q_gloss = textureLoad(gloss_map, q_full, 0);
			var w = f32(4 >> u32(abs(x) + abs(y))) * wide * dimmed(there);
			w *= exp(-abs(camera.viewport.z / q_d - far) / (0.02 * far * f32(step) + 1e-4));
			w *= pow(max(dot(normal, decode_normal(q_gloss.xy)), 0.0), 32.0);
			w *= exp(-abs(q_gloss.z - gloss.z) * 8.0);
			sum += there * w;
			whole += w;
		}
	}
	return sum / whole;
}

// The sky and the pictures of the probes: around, and down.
fn place_in_picture(direction: vec3<f32>, level: f32) -> vec2<f32> {
	let edge = 0.5 / f32(textureDimensions(probe_pictures, u32(ceil(level))).y);
	return vec2<f32>(
		fract(atan2(direction.z, direction.x) / (2.0 * PI) + 0.5),
		clamp(acos(clamp(direction.y, -1.0, 1.0)) / PI, edge, 1.0 - edge),
	);
}

// What the probes have for a surface at `world` that mirrors to `way`, times how much
// they know.
fn from_probes(world: vec3<f32>, normal: vec3<f32>, way: vec3<f32>, roughness: f32) -> vec4<f32> {
	let level = roughness * params.p[2].w;
	var sum = vec3<f32>(0.0);
	var left = 1.0;
	let count = u32(params.p[2].z);
	for (var i = 0u; i < count && left > 0.001; i++) {
		let probe = probes[i];
		let box = mat3x3<f32>(probe.axis_x.xyz, probe.axis_y.xyz, probe.axis_z.xyz);
		let half_size = probe.half_size.xyz;
		let blend = max(probe.middle.w, 1e-3);
		let at = (world - probe.place.xyz) * box - probe.middle.xyz;
		// The outside of a wall is not of the room, the inside is.
		let from_wall = at + normal * box * blend;
		let gap = length(max(abs(from_wall) - half_size, vec3<f32>(0.0)));
		let share = clamp(1.0 - gap / blend, 0.0, 1.0) * left;
		if (share <= 0.0) {
			continue;
		}
		// Where the ray meets the wall, seen from where the picture was taken.
		let to = way * box;
		let safe = select(to, vec3<f32>(1e-5), abs(to) < vec3<f32>(1e-5));
		let from_here = clamp(at, -half_size, half_size);
		let ends = (sign(safe) * half_size - from_here) / safe;
		let seen = from_here + to * min(ends.x, min(ends.y, ends.z)) + probe.middle.xyz;
		let direction = normalize(box * seen);
		let light = textureSampleLevel(
			probe_pictures, linear_sampler, place_in_picture(direction, level), i32(probe.half_size.w), level,
		).rgb;
		sum += light * (probe.place.w * share);
		left -= share;
	}
	return vec4<f32>(sum, 1.0 - left);
}

@fragment
fn join(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let d = textureLoad(depth_map, p, 0).r;
	if (d <= 0.0) {
		return vec4<f32>(0.0);
	}
	let gloss = textureLoad(gloss_map, p, 0);
	let normal = decode_normal(gloss.xy);
	let place = view_position(p, d);
	var seen = vec4<f32>(0.0);
	if (params.p[2].x > 0.0 && gloss.z < params.p[0].w) {
		let scale = i32(params.p[1].w);
		let low = p / scale;
		let share = vec2<f32>(p - low * scale) / f32(scale);
		var whole = 0.0;
		for (var i = 0; i < 4; i++) {
			let pick = vec2<i32>(i & 1, i >> 1u);
			let q = inside(low + pick);
			let part = mix(vec2<f32>(1.0) - share, share, vec2<f32>(pick));
			let q_full = pixel_of(q);
			let q_d = textureLoad(depth_map, q_full, 0).r;
			if (q_d <= 0.0) {
				continue;
			}
			var w = part.x * part.y + 0.0005;
			w *= exp(-abs(camera.viewport.z / q_d + place.z) / (0.01 * -place.z)) + 1e-5;
			w *= pow(max(dot(normal, decode_normal(textureLoad(gloss_map, q_full, 0).xy)), 0.0), 16.0) + 1e-4;
			seen += textureLoad(picture, q, 0) * w;
			whole += w;
		}
		seen /= max(whole, 1e-9);
	}
	if (params.p[2].z > 0.5 && seen.a < 0.999) {
		let to_world = transpose(mat3x3<f32>(camera.view[0].xyz, camera.view[1].xyz, camera.view[2].xyz));
		let world = to_world * place;
		let up = to_world * normal;
		let way = main_direction(up, normalize(-world), gloss.z);
		seen += from_probes(world, up, way, gloss.z) * (1.0 - seen.a);
	}
	return vec4<f32>(seen.rgb / max(seen.a, 1e-4), seen.a);
}
