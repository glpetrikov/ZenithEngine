// zenith-shader: Zenith/fxaa 1
// FXAA (after Timothy Lottes' 3.11): looks for edges in the brightness of the
// picture and moves the sample across them. It runs on HDR light, so the
// brightness is compressed first (x / (1 + x)), the way the eye sees it.
//
// Group 0: 0 the numbers, 1 a linear clamping sampler, 2 the picture.
//   p[0]: x the contrast that makes an edge (0.125 sharp .. 0.063 soft),
//         y the least contrast looked at, z the strength of the subpixel blend.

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

fn seen(c: vec3<f32>) -> f32 {
	let l = dot(min(c, vec3<f32>(65000.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
	return l / (1.0 + l);
}

fn fetch(uv: vec2<f32>) -> vec3<f32> {
	return textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
}

fn luma_at(uv: vec2<f32>) -> f32 {
	return seen(fetch(uv));
}

const STEPS: i32 = 12;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let size = vec2<f32>(textureDimensions(source));
	let texel = 1.0 / size;
	var pos = in.uv;
	let rgb_m = fetch(pos);
	let luma_m = seen(rgb_m);
	let luma_s = luma_at(pos + vec2<f32>(0.0, texel.y));
	let luma_n = luma_at(pos + vec2<f32>(0.0, -texel.y));
	let luma_w = luma_at(pos + vec2<f32>(-texel.x, 0.0));
	let luma_e = luma_at(pos + vec2<f32>(texel.x, 0.0));
	let range_max = max(max(luma_n, luma_w), max(luma_e, max(luma_s, luma_m)));
	let range_min = min(min(luma_n, luma_w), min(luma_e, min(luma_s, luma_m)));
	let range = range_max - range_min;
	if (range < max(params.p[0].y, range_max * params.p[0].x)) {
		return vec4<f32>(rgb_m, 1.0);
	}
	let luma_nw = luma_at(pos + vec2<f32>(-texel.x, -texel.y));
	let luma_ne = luma_at(pos + vec2<f32>(texel.x, -texel.y));
	let luma_sw = luma_at(pos + vec2<f32>(-texel.x, texel.y));
	let luma_se = luma_at(pos + vec2<f32>(texel.x, texel.y));
	let luma_ns = luma_n + luma_s;
	let luma_we = luma_w + luma_e;
	let subpix_nswe = luma_ns + luma_we;
	let edge_horz1 = -2.0 * luma_m + luma_ns;
	let edge_vert1 = -2.0 * luma_m + luma_we;
	let luma_nese = luma_ne + luma_se;
	let luma_nwne = luma_nw + luma_ne;
	let edge_horz2 = -2.0 * luma_e + luma_nese;
	let edge_vert2 = -2.0 * luma_n + luma_nwne;
	let luma_nwsw = luma_nw + luma_sw;
	let luma_swse = luma_sw + luma_se;
	let edge_horz4 = abs(edge_horz1) * 2.0 + abs(edge_horz2);
	let edge_vert4 = abs(edge_vert1) * 2.0 + abs(edge_vert2);
	let edge_horz3 = -2.0 * luma_w + luma_nwsw;
	let edge_vert3 = -2.0 * luma_s + luma_swse;
	let edge_horz = abs(edge_horz3) + edge_horz4;
	let edge_vert = abs(edge_vert3) + edge_vert4;
	let subpix_nwswnese = luma_nwsw + luma_nese;
	let horz_span = edge_horz >= edge_vert;
	var length_sign = select(texel.x, texel.y, horz_span);
	let subpix_a = subpix_nswe * 2.0 + subpix_nwswnese;
	var luma_n2 = luma_n;
	var luma_s2 = luma_s;
	if (!horz_span) {
		luma_n2 = luma_w;
		luma_s2 = luma_e;
	}
	let subpix_b = subpix_a * (1.0 / 12.0) - luma_m;
	let gradient_n = luma_n2 - luma_m;
	let gradient_s = luma_s2 - luma_m;
	var luma_nn = luma_n2 + luma_m;
	let luma_ss = luma_s2 + luma_m;
	let pair_n = abs(gradient_n) >= abs(gradient_s);
	let gradient = max(abs(gradient_n), abs(gradient_s));
	if (pair_n) {
		length_sign = -length_sign;
	}
	let subpix_c = clamp(abs(subpix_b) / range, 0.0, 1.0);
	var pos_b = pos;
	let off_np = select(vec2<f32>(0.0, texel.y), vec2<f32>(texel.x, 0.0), horz_span);
	if (!horz_span) {
		pos_b.x += length_sign * 0.5;
	} else {
		pos_b.y += length_sign * 0.5;
	}
	var pos_n = pos_b - off_np;
	var pos_p = pos_b + off_np;
	let subpix_d = -2.0 * subpix_c + 3.0;
	var luma_end_n = luma_at(pos_n);
	let subpix_e = subpix_c * subpix_c;
	var luma_end_p = luma_at(pos_p);
	if (!pair_n) {
		luma_nn = luma_ss;
	}
	let gradient_scaled = gradient * 0.25;
	let luma_mm = luma_m - luma_nn * 0.5;
	let subpix_f = subpix_d * subpix_e;
	let luma_m_lt_zero = luma_mm < 0.0;
	luma_end_n -= luma_nn * 0.5;
	luma_end_p -= luma_nn * 0.5;
	var done_n = abs(luma_end_n) >= gradient_scaled;
	var done_p = abs(luma_end_p) >= gradient_scaled;
	if (!done_n) {
		pos_n -= off_np;
	}
	if (!done_p) {
		pos_p += off_np;
	}
	for (var i = 0; i < STEPS; i++) {
		if (done_n && done_p) {
			break;
		}
		if (!done_n) {
			luma_end_n = luma_at(pos_n) - luma_nn * 0.5;
		}
		if (!done_p) {
			luma_end_p = luma_at(pos_p) - luma_nn * 0.5;
		}
		done_n = abs(luma_end_n) >= gradient_scaled;
		done_p = abs(luma_end_p) >= gradient_scaled;
		if (!done_n) {
			pos_n -= off_np;
		}
		if (!done_p) {
			pos_p += off_np;
		}
	}
	let dst_n = select(pos.y - pos_n.y, pos.x - pos_n.x, horz_span);
	let dst_p = select(pos_p.y - pos.y, pos_p.x - pos.x, horz_span);
	let direction_n = dst_n < dst_p;
	let luma_end_g = select(luma_end_p, luma_end_n, direction_n);
	let span_length = dst_n + dst_p;
	let dst = select(dst_p, dst_n, direction_n);
	let span_length_rcp = 1.0 / span_length;
	let good_span = (luma_end_g < 0.0) != luma_m_lt_zero;
	let pixel_offset = dst * -span_length_rcp + 0.5;
	let pixel_offset_good = select(0.0, pixel_offset, good_span);
	let pixel_offset_subpix = max(pixel_offset_good, subpix_f * subpix_f * params.p[0].z);
	if (!horz_span) {
		pos.x += pixel_offset_subpix * length_sign;
	} else {
		pos.y += pixel_offset_subpix * length_sign;
	}
	return vec4<f32>(fetch(pos), 1.0);
}
