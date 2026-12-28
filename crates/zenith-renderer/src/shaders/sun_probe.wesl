// zenith-shader: Zenith/sun_probe 1
// The mean color of a small disc around the sun, in one pixel: `look` in a picture,
// `look_many` in a multisampled one.
//
// Group 0: 0 the numbers, 1 a sampler (not used), 2 the picture (each reads one of the
// two).
//   p[0]: xy the place of the sun and z the radius, in pixels, w how bright white paper
//         is in the light of the sun: the unit of what comes out.

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(2) var samples: texture_multisampled_2d<f32>;

const LOOKS: u32 = 64u;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn place(i: u32) -> vec2<f32> {
	let far = sqrt((f32(i) + 0.5) / f32(LOOKS));
	let turn = f32(i) * 2.39996323;
	return params.p[0].xy + far * params.p[0].z * vec2<f32>(cos(turn), sin(turn));
}

@fragment
fn look() -> @location(0) vec4<f32> {
	var sum = vec4<f32>(0.0);
	let size = vec2<f32>(textureDimensions(picture));
	for (var i = 0u; i < LOOKS; i++) {
		let at = place(i);
		if (all(at >= vec2<f32>(0.0)) && all(at < size)) {
			sum += vec4<f32>(textureLoad(picture, vec2<u32>(at), 0).rgb, 1.0);
		}
	}
	return vec4<f32>(sum.rgb / max(sum.a, 1.0) / params.p[0].w, 1.0);
}

@fragment
fn look_many() -> @location(0) vec4<f32> {
	var sum = vec4<f32>(0.0);
	let size = vec2<f32>(textureDimensions(samples));
	for (var i = 0u; i < LOOKS; i++) {
		let at = place(i);
		if (all(at >= vec2<f32>(0.0)) && all(at < size)) {
			sum += vec4<f32>(textureLoad(samples, vec2<u32>(at), 0).rgb, 1.0);
		}
	}
	return vec4<f32>(sum.rgb / max(sum.a, 1.0) / params.p[0].w, 1.0);
}
