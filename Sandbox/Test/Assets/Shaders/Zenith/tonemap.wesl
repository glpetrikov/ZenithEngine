// zenith-shader: Zenith/tonemap 2
// Brings an HDR picture into the range of the screen.

struct Params {
	exposure: f32,
	// 0: aces, 1: reinhard, 2: none, 3: agx, 4: neutral (Khronos PBR Neutral).
	mode: u32,
	// How dark the corners get, 0..1.
	vignette: f32,
	_pad0: u32,
}

@group(0) @binding(0) var hdr: texture_2d<f32>;
@group(0) @binding(1) var hdr_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;
// x: the multiplier of the automatic exposure (1 without it).
@group(0) @binding(3) var<storage, read> auto_exposure: vec4<f32>;

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

// One triangle that covers the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: VertexOutput;
	out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
	out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
	return out;
}

// Narkowicz's fit of the ACES curve.
fn aces(x: vec3<f32>) -> vec3<f32> {
	return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The minimal fit of AgX (Benjamin Wrensch): into the AgX space, a curve on the
// logarithm, and back to linear for an sRGB target.
fn agx(x: vec3<f32>) -> vec3<f32> {
	let inset = mat3x3<f32>(
		0.842479062253094, 0.0423282422610123, 0.0423756549057051,
		0.0784335999999992, 0.878468636469772, 0.0784336,
		0.0792237451477643, 0.0791661274605434, 0.879142973793104,
	);
	let outset = mat3x3<f32>(
		1.19687900512017, -0.0528968517574562, -0.0529716355144438,
		-0.0980208811401368, 1.15190312990417, -0.0980434501171241,
		-0.0990297440797205, -0.0989611768448433, 1.15107367264116,
	);
	let min_ev = -12.47393;
	let max_ev = 4.026069;
	var v = inset * max(x, vec3<f32>(1.0e-10));
	v = clamp(log2(v), vec3<f32>(min_ev), vec3<f32>(max_ev));
	v = (v - min_ev) / (max_ev - min_ev);
	let v2 = v * v;
	let v4 = v2 * v2;
	v = 15.5 * v4 * v2 - 40.14 * v4 * v + 31.96 * v4 - 6.868 * v2 * v + 0.4298 * v2 + 0.1191 * v - 0.00232;
	v = outset * v;
	return pow(max(v, vec3<f32>(0.0)), vec3<f32>(2.2));
}

// Khronos PBR Neutral: colors below the highlights keep their hue and value.
fn neutral(x: vec3<f32>) -> vec3<f32> {
	let start = 0.8 - 0.04;
	let desaturation = 0.15;
	var color = x;
	let low = min(color.r, min(color.g, color.b));
	let offset = select(0.04, low - 6.25 * low * low, low < 0.08);
	color -= offset;
	let peak = max(color.r, max(color.g, color.b));
	if (peak < start) {
		return color;
	}
	let d = 1.0 - start;
	let new_peak = 1.0 - d * d / (peak + d - start);
	color *= new_peak / peak;
	let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
	return mix(color, vec3<f32>(new_peak), g);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let texel = textureSample(hdr, hdr_sampler, in.uv);
	let color = texel.rgb * params.exposure * auto_exposure.x;
	var mapped = color;
	if (params.mode == 0u) {
		mapped = aces(color);
	} else if (params.mode == 1u) {
		mapped = color / (color + vec3<f32>(1.0));
	} else if (params.mode == 3u) {
		mapped = agx(color);
	} else if (params.mode == 4u) {
		mapped = neutral(color);
	}
	// The distance from the middle, 1 in a corner.
	let from_middle = length(in.uv - vec2<f32>(0.5)) * 1.41421356;
	mapped *= 1.0 - params.vignette * smoothstep(0.35, 1.05, from_middle);
	return vec4<f32>(mapped, texel.a);
}
