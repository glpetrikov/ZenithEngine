// zenith-shader: Zenith/bloom 2
// Bloom and lens effects. Every entry reads the texture at binding 2 (the
// source) and writes one pixel; the pass chains them: a bright pass, a chain of
// downsamples, upsamples that add up, the lens effects, and the last add into
// the picture.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the source.
//   p[0]: x threshold, y knee, z unused, w scale of the upsample.
//   p[1]: xy the size of one texel of the source, z scale (for `scale`).
//   p[2]: x the count of ghosts, y their spacing, z the width of the halo,
//         w the chromatic shift.
//   p[3]: x the strength of the ghosts, y of the halo, z of the streak, w its
//         length in texels.
//   p[4]: for `star`: xy from one sample to the next (uv), z what is left of
//         the light after that way, w the strength.

struct Params {
	p: array<vec4<f32>, 16>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;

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

fn luma(c: vec3<f32>) -> f32 {
	return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// What of a color is above the threshold, with a soft knee.
fn bright(c: vec3<f32>) -> vec3<f32> {
	let threshold = params.p[0].x;
	let knee = params.p[0].y * threshold + 1.0e-5;
	let b = max(c.r, max(c.g, c.b));
	var soft = clamp(b - threshold + knee, 0.0, 2.0 * knee);
	soft = soft * soft / (4.0 * knee);
	let contribution = max(soft, b - threshold) / max(b, 1.0e-5);
	return c * contribution;
}

// The picture at half the size: four samples, weighted by 1 / (1 + luma) so a
// single very bright pixel does not make the picture flicker (Karis average).
@fragment
fn prefilter(in: VertexOutput) -> @location(0) vec4<f32> {
	let t = params.p[1].xy;
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	for (var i = 0; i < 4; i++) {
		let o = vec2<f32>(select(-1.0, 1.0, (i & 1) == 1), select(-1.0, 1.0, (i & 2) == 2)) * 0.5;
		let c = bright(min(textureSampleLevel(source, linear_sampler, in.uv + o * t, 0.0).rgb, vec3<f32>(65000.0)));
		let w = 1.0 / (1.0 + luma(c));
		sum += c * w;
		weight += w;
	}
	return vec4<f32>(sum / weight, 1.0);
}

// 13 taps: a smooth half-size picture without blocks.
@fragment
fn down(in: VertexOutput) -> @location(0) vec4<f32> {
	let t = params.p[1].xy;
	let uv = in.uv;
	let a = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-2.0, -2.0), 0.0).rgb;
	let b = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(0.0, -2.0), 0.0).rgb;
	let c = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(2.0, -2.0), 0.0).rgb;
	let d = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-2.0, 0.0), 0.0).rgb;
	let e = textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
	let f = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(2.0, 0.0), 0.0).rgb;
	let g = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-2.0, 2.0), 0.0).rgb;
	let h = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(0.0, 2.0), 0.0).rgb;
	let i = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(2.0, 2.0), 0.0).rgb;
	let j = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-1.0, -1.0), 0.0).rgb;
	let k = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(1.0, -1.0), 0.0).rgb;
	let l = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-1.0, 1.0), 0.0).rgb;
	let m = textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(1.0, 1.0), 0.0).rgb;
	let color = e * 0.125 + (a + c + g + i) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
	return vec4<f32>(color, 1.0);
}

// A tent over 3 x 3 taps, added to what is in the target.
@fragment
fn up(in: VertexOutput) -> @location(0) vec4<f32> {
	let t = params.p[1].xy * params.p[0].w;
	let uv = in.uv;
	var sum = textureSampleLevel(source, linear_sampler, uv, 0.0).rgb * 4.0;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-1.0, 0.0), 0.0).rgb * 2.0;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(1.0, 0.0), 0.0).rgb * 2.0;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(0.0, -1.0), 0.0).rgb * 2.0;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(0.0, 1.0), 0.0).rgb * 2.0;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-1.0, -1.0), 0.0).rgb;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(1.0, -1.0), 0.0).rgb;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(-1.0, 1.0), 0.0).rgb;
	sum += textureSampleLevel(source, linear_sampler, uv + t * vec2<f32>(1.0, 1.0), 0.0).rgb;
	return vec4<f32>(sum / 16.0, 0.0);
}

// The source times a number: how the bloom and the lens effects get into the
// picture.
@fragment
fn scale(in: VertexOutput) -> @location(0) vec4<f32> {
	return vec4<f32>(textureSampleLevel(source, linear_sampler, in.uv, 0.0).rgb * params.p[1].z, 0.0);
}

fn ring(uv: vec2<f32>) -> f32 {
	// 1 in the middle of the picture, 0 at the corners: the ghosts fade out
	// toward the edge, where a lens would not show them.
	let w = 1.0 - length(vec2<f32>(0.5) - uv) / 0.70710678;
	return w * w * w;
}

fn fetch(uv: vec2<f32>, shift: vec2<f32>) -> vec3<f32> {
	let r = textureSampleLevel(source, linear_sampler, uv + shift, 0.0).r;
	let g = textureSampleLevel(source, linear_sampler, uv, 0.0).g;
	let b = textureSampleLevel(source, linear_sampler, uv - shift, 0.0).b;
	return vec3<f32>(r, g, b);
}

// Ghosts and a halo, mirrored through the middle of the picture: the light of a
// bright spot bounces between the lenses (John Chapman's approach).
@fragment
fn flare(in: VertexOutput) -> @location(0) vec4<f32> {
	let uv = vec2<f32>(1.0) - in.uv;
	let ghost_count = i32(params.p[2].x);
	let ghost_vec = (vec2<f32>(0.5) - uv) * params.p[2].y;
	let dir = normalize(ghost_vec + vec2<f32>(1.0e-6));
	let shift = dir * params.p[2].w * params.p[1].x;
	var ghosts = vec3<f32>(0.0);
	for (var i = 0; i < ghost_count; i++) {
		let offset = fract(uv + ghost_vec * f32(i));
		ghosts += fetch(offset, shift) * ring(offset);
	}
	let halo_vec = dir * params.p[2].z;
	let halo_at = fract(uv + halo_vec);
	let halo = fetch(halo_at, shift) * ring(halo_at);
	return vec4<f32>(ghosts * params.p[3].x + halo * params.p[3].y, 0.0);
}

// A step of a ray of a star: the light goes along the ray and fades. The next
// step reads this one four times as far apart. The weights add up to 1, so a
// ray has the light of the point it comes from.
@fragment
fn star(in: VertexOutput) -> @location(0) vec4<f32> {
	let fade = params.p[4].z;
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	var w = 1.0;
	for (var i = 0; i < 4; i++) {
		let at = in.uv - params.p[4].xy * f32(i);
		// There is no light outside of the picture: the sampler would repeat
		// its edge.
		if (all(at >= vec2<f32>(0.0)) && all(at <= vec2<f32>(1.0))) {
			sum += textureSampleLevel(source, linear_sampler, at, 0.0).rgb * w;
		}
		weight += w;
		w *= fade;
	}
	return vec4<f32>(sum / weight * params.p[4].w, 0.0);
}

// A streak along x (an anamorphic lens): the bright spots, stretched.
@fragment
fn streak(in: VertexOutput) -> @location(0) vec4<f32> {
	let length_texels = params.p[3].w;
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	for (var i = -16; i <= 16; i++) {
		let x = f32(i) / 16.0;
		let w = exp(-x * x * 3.0);
		let at = in.uv + vec2<f32>(x * length_texels * params.p[1].x, 0.0);
		sum += textureSampleLevel(source, linear_sampler, at, 0.0).rgb * w;
		weight += w;
	}
	return vec4<f32>(sum / weight * params.p[3].z, 0.0);
}
