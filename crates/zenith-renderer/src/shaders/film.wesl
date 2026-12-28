// zenith-shader: Zenith/film 1
// zenith.film: adds up the pictures one frame of a film is made of, and gives
// their mean.

struct Params {
	// x: 1 if there is a sum so far, y: 1 / how many pictures are in the sum,
	// z: what the light is multiplied by in the file.
	numbers: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(3) var<storage, read> exposure: vec4<f32>;
// Of `add` only.
@group(0) @binding(4) var before: texture_2d<f32>;

struct VertexOutput {
	@builtin(position) position: vec4<f32>,
	@location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
	let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: VertexOutput;
	out.position = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
	out.uv = uv;
	return out;
}

@fragment
fn add(in: VertexOutput) -> @location(0) vec4<f32> {
	let at = vec2<i32>(in.position.xy);
	let color = textureLoad(picture, at, 0);
	if (params.numbers.x < 0.5) {
		return color;
	}
	return color + textureLoad(before, at, 0);
}

// The mean, as the passes after it want it.
@fragment
fn mean(in: VertexOutput) -> @location(0) vec4<f32> {
	return textureLoad(picture, vec2<i32>(in.position.xy), 0) * params.numbers.y;
}

// The mean as it goes into a file: exposed, up to what a half float holds.
@fragment
fn exposed(in: VertexOutput) -> @location(0) vec4<f32> {
	let color = textureLoad(picture, vec2<i32>(in.position.xy), 0) * params.numbers.y;
	return vec4<f32>(min(color.rgb * params.numbers.z * exposure.x, vec3<f32>(65504.0)), color.a);
}
