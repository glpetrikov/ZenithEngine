// zenith-shader: Zenith/bounced_light 3
// The light from all sides on each pixel: what the probes know (`probes.wesl`), and
// on top of it the light that near things on the screen give each other, which is
// finer than the probes.
//
// The steps: `gather` (compute, at half the size: the probes for the pixel, and a few
// short rays through the depth, which take the color of the last frame where they
// hit), `near_keep` (the mean of those rays over the frames), `near_blur` (three
// times, each wider, not over the edge of a thing) and `join` (up to the full size,
// packed for the shading, see `pack_bounced`).
//
// The numbers:
//   p[0]: x the length of a ray in meters, y the rays, z the steps of a ray, w how
//         strong the light of the near things is (0: there are no rays).
//   p[1]: x the number of the frame, y how strong the light is, z the step of the blur
//         in texels, w 1 if there is a history.
//   p[2]: the ambient occlusion: x 1 if there is one, y its strength, z its power; w the
//         brightest light a ray brings back.
//   p[3]: x the share of this frame in the mean of the near light.

import package::Zenith::common::{Camera, BouncedLight, pack_bounced, sides_of};
import package::Zenith::probes::bounced_light;

struct Params {
	p: array<vec4<f32>, 16>,
}

// Group 0 of `gather` is the field.
@group(1) @binding(0) var<uniform> numbers: Params;
@group(1) @binding(1) var<uniform> camera: Camera;
@group(1) @binding(2) var depth: texture_2d<f32>;
@group(1) @binding(3) var normals: texture_2d<f32>;
@group(1) @binding(4) var velocity: texture_2d<f32>;
@group(1) @binding(5) var last_color: texture_2d<f32>;
@group(1) @binding(6) var light_result: texture_storage_2d<rgba16float, write>;
// xy: the leans, w: how far the pixel is.
@group(1) @binding(7) var side_result: texture_storage_2d<rgba16float, write>;
@group(1) @binding(8) var near_result: texture_storage_2d<rgba16float, write>;

fn decode_normal(packed: vec2<f32>) -> vec3<f32> {
	let e = packed * 2.0 - 1.0;
	var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
	if (n.z < 0.0) {
		n = vec3<f32>((1.0 - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)), n.z);
	}
	return normalize(n);
}

// The place in view space of a pixel at a depth (reversed, infinite far). The picture is
// moved a bit each frame for the anti-aliasing: that is taken off.
fn view_position(p: vec2<i32>, d: f32) -> vec3<f32> {
	let uv = (vec2<f32>(p) + 0.5) / vec2<f32>(textureDimensions(depth));
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0) - camera.jitter.xy;
	let z = camera.viewport.z / max(d, 1e-9);
	return vec3<f32>(ndc.x * z / camera.proj[0][0], ndc.y * z / camera.proj[1][1], -z);
}

// Two numbers in 0..1 for a pixel, a ray and a frame. Each pixel begins at another place
// and then goes the same way over the square, which fills it evenly after any number of
// rays. If the frames were pixels of another part of the noise, the rays of a pixel would
// lean to some sides more than to others for good, and leave swirls that do not go away.
fn noise(p: vec2<i32>, i: f32) -> vec2<f32> {
	let along = f32(i32(numbers.p[1].x) & 1023) * numbers.p[0].y + i;
	let at = vec2<f32>(p);
	let first = vec2<f32>(
		fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715)))),
		fract(52.9829189 * fract(dot(at.yx + 31.7, vec2<f32>(0.06711056, 0.00583715)))),
	);
	return fract(first + fract(along * vec2<f32>(0.75487767, 0.56984029)));
}

// Sends the short rays of a pixel: the light they bring, and the share that hit.
fn near_light(p: vec2<i32>, place: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
	let size = vec2<f32>(textureDimensions(depth));
	let reach = numbers.p[0].x;
	let rays = numbers.p[0].y;
	let steps = numbers.p[0].z;
	let sides = sides_of(normal);
	var sum = vec4<f32>(0.0);
	for (var i = 0.0; i < rays; i += 1.0) {
		let share = noise(p, i);
		let r = sqrt(share.x);
		let a = share.y * 6.2831853;
		let way = sides[0] * (cos(a) * r) + sides[1] * (sin(a) * r) + normal * sqrt(1.0 - share.x);
		let start = place + normal * (0.002 * -place.z + 0.005);
		let first = fract(share.x * 7.31 + share.y);
		for (var step = 0.0; step < steps; step += 1.0) {
			var t = (step + first) / steps;
			t *= t;
			let at = start + way * (t * reach);
			let far = -at.z;
			if (far <= camera.viewport.z) {
				break;
			}
			let ndc = vec2<f32>(at.x * camera.proj[0][0], at.y * camera.proj[1][1]) / far + camera.jitter.xy;
			let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
			if (any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
				break;
			}
			let q = vec2<i32>(uv * size);
			let d = textureLoad(depth, q, 0).r;
			if (d <= 0.0) {
				continue;
			}
			let behind = far - camera.viewport.z / d;
			if (behind > 0.002 * far && behind < 0.25 * reach) {
				let fade = 1.0 - t * t;
				sum.a += fade;
				let there = decode_normal(textureLoad(normals, q, 0).xy);
				if (dot(there, way) < 0.0) {
					let before = uv - textureLoad(velocity, q, 0).xy;
					if (all(before >= vec2<f32>(0.0)) && all(before < vec2<f32>(1.0))) {
						let light = textureLoad(last_color, vec2<i32>(before * size), 0).rgb;
						sum += vec4<f32>(clamp(light, vec3<f32>(0.0), vec3<f32>(numbers.p[2].w)) * fade, 0.0);
					}
				}
				break;
			}
		}
	}
	return sum / rays;
}

@compute @workgroup_size(8, 8)
fn gather(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(id.xy >= textureDimensions(light_result))) {
		return;
	}
	let at = vec2<i32>(id.xy);
	let p = min(at * 2, vec2<i32>(textureDimensions(depth)) - 1);
	let d = textureLoad(depth, p, 0).r;
	if (d <= 0.0) {
		textureStore(light_result, at, vec4<f32>(0.0));
		textureStore(side_result, at, vec4<f32>(0.0));
		textureStore(near_result, at, vec4<f32>(0.0));
		return;
	}
	let place = view_position(p, d);
	var normal = decode_normal(textureLoad(normals, p, 0).xy);
	if (dot(normal, place) > 0.0) {
		normal = -normal;
	}
	let to_world = transpose(mat3x3<f32>(camera.view[0].xyz, camera.view[1].xyz, camera.view[2].xyz));
	let world_normal = to_world * normal;
	let sides = sides_of(world_normal);
	let world = to_world * place;
	let probes = bounced_light(world, world_normal, normalize(-world), sides[0], sides[1]);
	var near = vec4<f32>(0.0);
	if (numbers.p[0].w > 0.0) {
		near = near_light(p, place, normal);
		if (numbers.p[2].x < 0.5) {
			// Where a ray hit, the light of the probes does not come through. With an ambient
			// occlusion that is taken away there.
			near = vec4<f32>(near.rgb - probes.light * near.a, 0.0);
		}
	}
	textureStore(light_result, at, vec4<f32>(probes.light, probes.known));
	textureStore(side_result, at, vec4<f32>(probes.lean, 0.0, -place.z));
	textureStore(near_result, at, vec4<f32>(near.rgb, 1.0));
}

// The steps that draw. Group 0: 0 the numbers, 1 a linear clamping sampler, then what
// each reads.
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var near_map: texture_2d<f32>;
@group(0) @binding(3) var side_map: texture_2d<f32>;
@group(0) @binding(4) var normal_map: texture_2d<f32>;
// Of `near_keep`: how the pixels moved, and the mean of the frames before. Of `join`: the
// light of the probes, and the ambient occlusion.
@group(0) @binding(5) var third_map: texture_2d<f32>;
@group(0) @binding(6) var fourth_map: texture_2d<f32>;
@group(0) @binding(7) var depth_map: texture_2d<f32>;
@group(0) @binding(8) var<uniform> eye: Camera;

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

fn near_inside(p: vec2<i32>) -> vec2<i32> {
	return clamp(p, vec2<i32>(0), vec2<i32>(textureDimensions(near_map)) - 1);
}

// The normal of a texel of half the size.
fn normal_of(p: vec2<i32>) -> vec3<f32> {
	return decode_normal(textureLoad(normal_map, min(p * 2, vec2<i32>(textureDimensions(normal_map)) - 1), 0).xy);
}

// The alpha is how far the pixel is: the next frame knows by it whether it is still the
// same thing.
@fragment
fn near_keep(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let far = textureLoad(side_map, p, 0).w;
	let now = textureLoad(near_map, p, 0).rgb;
	if (params.p[1].w < 0.5 || far <= 0.0) {
		return vec4<f32>(now, far);
	}
	let full = min(p * 2, vec2<i32>(textureDimensions(third_map)) - 1);
	let moved = textureLoad(third_map, full, 0).xy;
	let size = vec2<f32>(textureDimensions(near_map));
	let came = vec2<f32>(p) - moved * size;
	let low = vec2<i32>(floor(came));
	let share = came - vec2<f32>(low);
	var sum = vec3<f32>(0.0);
	var whole = 0.0;
	for (var i = 0; i < 4; i++) {
		let pick = vec2<i32>(i & 1, i >> 1u);
		let q = low + pick;
		if (any(q < vec2<i32>(0)) || any(q >= vec2<i32>(size))) {
			continue;
		}
		let before = textureLoad(fourth_map, q, 0);
		if (abs(before.a - far) > 0.1 * far) {
			continue;
		}
		let w = mix(vec2<f32>(1.0) - share, share, vec2<f32>(pick));
		sum += before.rgb * (w.x * w.y);
		whole += w.x * w.y;
	}
	if (whole < 0.05) {
		return vec4<f32>(now, far);
	}
	return vec4<f32>(mix(sum / whole, now, params.p[3].x), far);
}

@fragment
fn near_blur(in: VertexOutput) -> @location(0) vec4<f32> {
	let p = vec2<i32>(in.clip.xy);
	let middle = textureLoad(near_map, p, 0);
	let far = textureLoad(side_map, p, 0).w;
	if (far <= 0.0) {
		return middle;
	}
	let normal = normal_of(p);
	let step = i32(params.p[1].z);
	var sum = middle.rgb * 4.0;
	var whole = 4.0;
	for (var y = -1; y <= 1; y++) {
		for (var x = -1; x <= 1; x++) {
			if (x == 0 && y == 0) {
				continue;
			}
			let q = near_inside(p + vec2<i32>(x, y) * step);
			let there = textureLoad(side_map, q, 0).w;
			var w = f32(4 >> u32(abs(x) + abs(y)));
			w *= exp(-abs(there - far) / (0.02 * far * f32(step) + 1e-4));
			w *= pow(max(dot(normal, normal_of(q)), 0.0), 16.0);
			sum += textureLoad(near_map, q, 0).rgb * w;
			whole += w;
		}
	}
	return vec4<f32>(sum / whole, middle.a);
}

@fragment
fn join(in: VertexOutput) -> @location(0) vec4<u32> {
	let p = vec2<i32>(in.clip.xy);
	let d = textureLoad(depth_map, p, 0).r;
	if (d <= 0.0) {
		return vec4<u32>(0u);
	}
	let far = eye.viewport.z / d;
	let normal = decode_normal(textureLoad(normal_map, p, 0).xy);
	let low = p / 2;
	let share = vec2<f32>(p & vec2<i32>(1)) * 0.5;
	var light = vec4<f32>(0.0);
	var sides = vec2<f32>(0.0);
	var near = vec3<f32>(0.0);
	var whole = 0.0;
	for (var i = 0; i < 4; i++) {
		let pick = vec2<i32>(i & 1, i >> 1u);
		let q = near_inside(low + pick);
		let side = textureLoad(side_map, q, 0);
		let part = mix(vec2<f32>(1.0) - share, share, vec2<f32>(pick));
		var w = part.x * part.y + 0.001;
		if (side.w <= 0.0) {
			continue;
		}
		w *= exp(-abs(side.w - far) / (0.01 * far)) + 1e-5;
		w *= pow(max(dot(normal, normal_of(q)), 0.0), 8.0) + 1e-4;
		light += textureLoad(third_map, q, 0) * w;
		sides += side.xy * w;
		near += textureLoad(near_map, q, 0).rgb * w;
		whole += w;
	}
	if (whole <= 0.0) {
		return vec4<u32>(0u);
	}
	light /= whole;
	sides /= whole;
	near *= params.p[0].w / whole;
	// What the near things hide is taken away by the occlusion, here or when the surface is
	// shaded; what they give comes on top.
	if (params.p[2].x > 0.5) {
		let open = mix(1.0, pow(textureLoad(fourth_map, p, 0).r, params.p[2].z), params.p[2].y);
		light = vec4<f32>(light.rgb + near / max(open, 0.2), light.a);
	} else {
		light = vec4<f32>(max(light.rgb + near, vec3<f32>(0.0)), light.a);
	}
	var out: BouncedLight;
	out.light = light.rgb * params.p[1].y;
	out.lean = sides;
	out.known = light.a;
	return pack_bounced(out);
}
