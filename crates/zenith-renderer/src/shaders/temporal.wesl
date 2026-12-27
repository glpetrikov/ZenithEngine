// zenith-shader: Zenith/temporal 1
// What the passes share that go on with the picture of the last frame: `zenith.taa` and
// `zenith.upscale`.

import package::Zenith::common::Camera;

// The frames are mixed as they will be seen: a pixel that is ten times as bright as white
// is white, or one of them would make a trail and the edges of the lamps would be stairs.
// `scale` is what makes the middle of the picture gray (`brightness.wesl`): the picture is
// in units of the light, and nobody has exposed it yet.
fn compress(c: vec3<f32>, scale: f32) -> vec3<f32> {
	let seen = min(c * scale, vec3<f32>(1.0e6));
	return seen / (1.0 + dot(seen, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

fn expand(c: vec3<f32>, scale: f32) -> vec3<f32> {
	let l = min(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.99999);
	return c / ((1.0 - l) * scale);
}

// Pulls `color` toward the middle of the box until it is inside.
fn clip_to_box(low: vec3<f32>, high: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
	let middle = 0.5 * (high + low);
	let extent = 0.5 * (high - low) + vec3<f32>(1.0e-5);
	let offset = color - middle;
	let units = abs(offset / extent);
	let m = max(units.x, max(units.y, units.z));
	if (m > 1.0) {
		return middle + offset / m;
	}
	return color;
}

// The motion of a pixel where nothing was drawn (the sky): only the camera
// moved, and the sky is at infinity, so only its turn counts.
fn sky_motion(camera: Camera, uv: vec2<f32>) -> vec2<f32> {
	let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
	let near_point = camera.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
	let far_point = camera.inv_view_proj * vec4<f32>(ndc, 0.001, 1.0);
	let direction = normalize(far_point.xyz / far_point.w - near_point.xyz / near_point.w);
	let before = camera.prev_view_proj * vec4<f32>(direction, 0.0);
	if (before.w <= 0.0) {
		return vec2<f32>(0.0);
	}
	let moved = ndc - before.xy / before.w;
	return vec2<f32>(moved.x * 0.5, -moved.y * 0.5);
}

// How a pixel moved, and how much of the last frame it has to forget (0 to 1).
struct Moved {
	by: vec2<f32>,
	forget: f32,
}

// What is see-through writes no depth and no velocity, so it has a picture of its own:
// `layer` holds how it moved times how much it covers (xy), how much it changes by
// itself (z) and how much it covers (w).
//
// Where it covers most of the pixel, the pixel goes with it. Where both are seen and go
// different ways the last frame is right for neither.
fn with_layer(motion: vec2<f32>, layer: vec4<f32>, size: vec2<f32>) -> Moved {
	var out: Moved;
	out.by = motion;
	out.forget = 0.0;
	if (layer.w < 0.004) {
		out.forget = clamp(layer.z, 0.0, 1.0);
		return out;
	}
	let cover = clamp(layer.w, 0.0, 1.0);
	let own = layer.xy / layer.w;
	let apart = clamp(length((own - motion) * size), 0.0, 1.0);
	out.forget = clamp(max(layer.z, 2.8 * cover * (1.0 - cover) * apart), 0.0, 1.0);
	if (cover > 0.5) {
		out.by = own;
	}
	return out;
}

// Of two pixels of the layer: the one that covers more, with the change of both. A thin
// thing between two pixels is not lost, as with the closest depth.
fn larger(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
	let more = select(a, b, b.w > a.w);
	return vec4<f32>(more.xy, max(a.z, b.z), more.w);
}
