// zenith-shader: Zenith/outline 2
// The frame around the selected entities: a pixel gets the color when it is
// not a selected entity itself, and a selected one is within `radius` texels
// of it in the mask of `outline_mask`. So the frame is outside the object
// and does not cover it.
//
// Where the selected thing is behind something else, the frame is weaker.

struct Params {
	color: vec4<f32>,
	// x, y, width, height of the part of the target the view draws, in pixels.
	viewport: vec4<f32>,
	// x, y: the size of the mask in texels; z: the radius in texels; w: how
	// strong the frame is around what is behind something.
	mask: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var mask: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// 1: a selected entity is seen, 0.5: it is behind something, 0: there is none
// (also outside the picture).
fn mask_at(at: vec2<i32>) -> f32 {
	if (any(at < vec2<i32>(0)) || any(at >= vec2<i32>(params.mask.xy))) {
		return 0.0;
	}
	return textureLoad(mask, at, 0).r;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
	let local = position.xy - params.viewport.xy;
	let center = vec2<i32>(floor(local * params.mask.xy / params.viewport.zw));
	if (mask_at(center) > 0.0) {
		discard;
	}
	let radius = params.mask.z;
	let reach = i32(ceil(radius + 0.5));
	// How far the nearest one is, and the nearest one that is seen.
	var near = 1e6;
	var near_seen = 1e6;
	for (var y = -reach; y <= reach; y++) {
		for (var x = -reach; x <= reach; x++) {
			let value = mask_at(center + vec2<i32>(x, y));
			if (value > 0.0) {
				let distance = length(vec2<f32>(f32(x), f32(y)));
				near = min(near, distance);
				if (value > 0.75) {
					near_seen = min(near_seen, distance);
				}
			}
		}
	}
	// The outer edge is soft over a texel.
	let there = clamp(radius + 0.5 - near, 0.0, 1.0);
	let seen = clamp(radius + 0.5 - near_seen, 0.0, 1.0);
	let strength = max(seen, there * params.mask.w);
	if (strength <= 0.0) {
		discard;
	}
	return vec4<f32>(params.color.rgb, params.color.a * strength);
}
