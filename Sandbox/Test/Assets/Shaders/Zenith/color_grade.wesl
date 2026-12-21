// zenith-shader: Zenith/color_grade 1
// Color grading of the HDR picture, before the tone mapping. In this order:
// exposure, white balance, contrast around middle gray, lift / gamma / gain
// (the slope, offset and power of the ASC CDL), saturation, and last an
// optional 3D lookup table.
//
// The table is a strip: `size` squares of `size` x `size` pixels side by side
// (a picture `size * size` wide and `size` high); red runs along x inside a
// square, green down y (row 0 is green 0), blue picks the square. It is read in
// a logarithmic encoding of the light, 13 stops around middle gray, so a table
// made for it works on HDR light: black is 1/90 of middle gray, white is 90
// times it. An identity strip leaves the picture as it is.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture, 3 the
// table.
//   p[0]: x the temperature (-1 cool .. 1 warm), y the tint (-1 green .. 1
//         magenta), z the contrast, w the saturation.
//   p[1]: xyz the gain, w the exposure in EV.
//   p[2]: xyz the lift, w the size of the table (0: none).
//   p[3]: xyz the gamma, w how much of the table is used.

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var table: texture_2d<f32>;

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

const MIDDLE_GRAY: f32 = 0.18;
const LOG_RANGE: f32 = 13.0;
const LOG_ORIGIN: f32 = 6.5;

fn luma(c: vec3<f32>) -> f32 {
	return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn encode(c: vec3<f32>) -> vec3<f32> {
	return clamp((log2(max(c, vec3<f32>(1.0e-5)) / MIDDLE_GRAY) + LOG_ORIGIN) / LOG_RANGE, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn decode(v: vec3<f32>) -> vec3<f32> {
	return MIDDLE_GRAY * exp2(v * LOG_RANGE - LOG_ORIGIN);
}

// One square of the strip, read with a linear filter inside it.
fn slice(size: f32, index: f32, rg: vec2<f32>) -> vec3<f32> {
	let x = (index * size + rg.x * (size - 1.0) + 0.5) / (size * size);
	let y = (rg.y * (size - 1.0) + 0.5) / size;
	return textureSampleLevel(table, linear_sampler, vec2<f32>(x, y), 0.0).rgb;
}

fn lookup(c: vec3<f32>, size: f32) -> vec3<f32> {
	let v = encode(c);
	let b = v.b * (size - 1.0);
	let low = floor(b);
	let high = min(low + 1.0, size - 1.0);
	let mixed = mix(slice(size, low, v.rg), slice(size, high, v.rg), b - low);
	return decode(mixed);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let texel = textureLoad(source, vec2<i32>(in.clip.xy), 0);
	var c = max(texel.rgb, vec3<f32>(0.0)) * exp2(params.p[1].w);

	// White balance: warm lifts red and lowers blue, magenta lowers green.
	let temperature = params.p[0].x;
	let tint = params.p[0].y;
	c *= vec3<f32>(1.0 + 0.4 * temperature, 1.0 - 0.3 * tint, 1.0 - 0.4 * temperature);

	// Contrast, around middle gray, on the light as it is (it keeps the hue).
	c = MIDDLE_GRAY * pow(max(c, vec3<f32>(0.0)) / MIDDLE_GRAY, vec3<f32>(params.p[0].z));

	// Slope, offset and power.
	c = max(c * params.p[1].xyz + params.p[2].xyz, vec3<f32>(0.0));
	c = pow(c, 1.0 / max(params.p[3].xyz, vec3<f32>(0.01)));

	// Saturation.
	c = mix(vec3<f32>(luma(c)), c, params.p[0].w);

	let size = params.p[2].w;
	if (size >= 2.0 && params.p[3].w > 0.0) {
		c = mix(c, lookup(c, size), params.p[3].w);
	}
	return vec4<f32>(c, texel.a);
}
