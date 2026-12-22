// zenith-shader: Zenith/contact_shadows 1
// Contact shadows: from every pixel a short ray goes toward the sun, through
// the depth of the picture. If it gets behind something that is seen, the pixel
// is in the shadow. A shadow map is too coarse for the foot of a chair or a
// pebble; this has the detail of the picture, but knows only what is in it.
//
// Two steps: `first_sample` (one depth a pixel, for a multisampled picture
// only) and `march` (1: lit, 0: in the shadow).
//
// Group 0: 0 the numbers, 1 a sampler (not used), 2 the depth (each step reads
// one of the two), 3 the camera.
//   p[0]: xyz the way to the sun in view space, w the length of the ray.
//   p[1]: x how thick things are taken to be, y the bias, z the steps,
//         w how strong the shadow is.
//   p[2]: x the distance from the camera where the shadows end.

import package::Zenith::common::Camera;
import package::Zenith::shadows::pixel_noise;

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var depth: texture_2d<f32>;
@group(0) @binding(2) var depth_samples: texture_depth_multisampled_2d;
@group(0) @binding(3) var<uniform> camera: Camera;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn first_sample(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	return vec4<f32>(textureLoad(depth_samples, vec2<i32>(position.xy), 0), 0.0, 0.0, 1.0);
}

// The z in view space (negative in front of the camera) of a depth, for a
// perspective and for an orthographic camera.
fn view_z(d: f32) -> f32 {
	let m = camera.proj;
	return (m[3].z - d * m[3].w) / (d * m[2].w - m[2].z);
}

fn load(p: vec2<i32>) -> f32 {
	return textureLoad(depth, clamp(p, vec2<i32>(0), vec2<i32>(textureDimensions(depth)) - 1), 0).r;
}

// The depth of what is seen at a place in pixels: the farther one of the
// nearest pixel and of the four around, mixed. The depth of a plane changes
// evenly over the picture, so the mix is exact there and a plane is never in
// front of itself. At the edge of a thing a mix would be a surface that is not
// there; it does not count unless the nearest pixel is in front too.
fn seen_depth(at: vec2<f32>) -> vec2<f32> {
	let corner = floor(at - 0.5);
	let part = at - 0.5 - corner;
	let c = vec2<i32>(corner);
	let near = load(vec2<i32>(floor(at)));
	let above = mix(load(c), load(c + vec2<i32>(1, 0)), part.x);
	let below = mix(load(c + vec2<i32>(0, 1)), load(c + vec2<i32>(1, 1)), part.x);
	return vec2<f32>(min(near, mix(above, below, part.y)), near);
}

@fragment
fn march(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let lit = vec4<f32>(1.0);
	let d = load(vec2<i32>(position.xy));
	if (d <= 0.0) {
		return lit;
	}
	let m = camera.proj;
	let size = vec2<f32>(textureDimensions(depth));
	let z = view_z(d);
	let end = params.p[2].x;
	let fade = clamp((end + z) / (0.2 * end), 0.0, 1.0);
	if (fade <= 0.0) {
		return lit;
	}
	let ndc = vec2<f32>(position.x / size.x * 2.0 - 1.0, 1.0 - position.y / size.y * 2.0);
	let w = z * m[2].w + m[3].w;
	let start = vec3<f32>((ndc * w - m[2].xy * z - m[3].xy) / vec2<f32>(m[0].x, m[1].y), z);

	// Not behind the camera.
	let to_sun = params.p[0].xyz;
	var reach = params.p[0].w;
	let room = -z - camera.viewport.z * 1.01;
	if (to_sun.z * reach > room) {
		reach = max(room, 0.0) / to_sun.z;
	}
	let clip = m * vec4<f32>(start + to_sun * reach, 1.0);
	let from_px = vec3<f32>(position.xy, d);
	let to_ndc = clip.xyz / clip.w;
	let to_px = vec3<f32>((to_ndc.x * 0.5 + 0.5) * size.x, (0.5 - to_ndc.y * 0.5) * size.y, to_ndc.z);
	// In pixels and depth the ray is a straight line.
	let pixels = length(to_px.xy - from_px.xy);
	if (pixels < 1.5) {
		return lit;
	}
	let steps = min(params.p[1].z, ceil(pixels));
	let noise = pixel_noise(position.xy);
	let bias = params.p[1].y - 0.0005 * z;
	for (var i = 0.0; i < steps; i += 1.0) {
		let share = mix(1.0 / pixels, 1.0, (i + noise) / steps);
		let at = mix(from_px, to_px, share);
		if (any(at.xy < vec2<f32>(0.0)) || any(at.xy >= size)) {
			break;
		}
		let seen = seen_depth(at.xy);
		if (seen.x <= 0.0) {
			continue;
		}
		let ray_z = view_z(at.z);
		if (view_z(seen.x) - ray_z > bias && view_z(seen.y) - ray_z < params.p[1].x) {
			// Weaker toward the end of the ray, or the shadow is cut off there.
			let far = clamp((1.0 - share) / 0.3, 0.0, 1.0);
			return vec4<f32>(1.0 - params.p[1].w * fade * far, 0.0, 0.0, 1.0);
		}
	}
	return lit;
}
