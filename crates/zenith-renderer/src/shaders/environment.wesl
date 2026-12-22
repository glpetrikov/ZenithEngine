// zenith-shader: Zenith/environment 1
// The light of the sky, made ready for the shaders that are lit by it: once for
// a picture, not every frame.
//
// `shrink` makes a small copy of the picture (equirectangular, like the
// picture), `halve` its smaller sizes. `irradiance` turns it into nine numbers
// a color (spherical harmonics): the light a matte surface gets from all the
// sky it sees. `prefilter` blurs it for each roughness, as a glossy surface
// (GGX) mirrors it: a level of the result for each.

struct Params {
	// The size of what is written; z: the looks at the source for a texel, along
	// each side; w: the brightest light that counts.
	size: vec4<f32>,
	// x: the roughness, y: the levels of the source.
	step: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var source: texture_2d<f32>;
@group(0) @binding(3) var result: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var<storage, read_write> harmonics: array<vec4<f32>, 9>;

const PI: f32 = 3.14159265;

fn direction_of(uv: vec2<f32>) -> vec3<f32> {
	let around = (uv.x - 0.5) * 2.0 * PI;
	let down = uv.y * PI;
	return vec3<f32>(sin(down) * cos(around), cos(down), sin(down) * sin(around));
}

fn place_of(direction: vec3<f32>) -> vec2<f32> {
	let u = atan2(direction.z, direction.x) / (2.0 * PI) + 0.5;
	return vec2<f32>(u, acos(clamp(direction.y, -1.0, 1.0)) / PI);
}

@compute @workgroup_size(8, 8)
fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(vec2<f32>(id.xy) >= params.size.xy)) {
		return;
	}
	let count = params.size.z;
	var sum = vec3<f32>(0.0);
	for (var y = 0.0; y < count; y += 1.0) {
		for (var x = 0.0; x < count; x += 1.0) {
			let uv = (vec2<f32>(id.xy) + (vec2<f32>(x, y) + 0.5) / count) / params.size.xy;
			sum += clamp(textureSampleLevel(source, linear_sampler, uv, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(params.size.w));
		}
	}
	textureStore(result, id.xy, vec4<f32>(sum / (count * count), 1.0));
}

@compute @workgroup_size(8, 8)
fn halve(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(vec2<f32>(id.xy) >= params.size.xy)) {
		return;
	}
	let first = vec2<i32>(id.xy) * 2;
	var sum = vec3<f32>(0.0);
	for (var i = 0; i < 4; i++) {
		sum += textureLoad(source, first + vec2<i32>(i & 1, i >> 1u), 0).rgb;
	}
	textureStore(result, id.xy, vec4<f32>(sum * 0.25, 1.0));
}

// The nine functions, times the weights of a cosine lobe over pi: summed with
// the numbers of `irradiance` they give the mean light over the half of the sky
// a surface sees, the color a white matte surface has.
@compute @workgroup_size(1)
fn irradiance() {
	let size = textureDimensions(source);
	var sums = array<vec3<f32>, 9>();
	var whole = 0.0;
	for (var y = 0u; y < size.y; y++) {
		// The rows get shorter toward the poles.
		let weight = sin((f32(y) + 0.5) / f32(size.y) * PI);
		for (var x = 0u; x < size.x; x++) {
			let d = direction_of((vec2<f32>(f32(x), f32(y)) + 0.5) / vec2<f32>(size));
			let light = textureLoad(source, vec2<u32>(x, y), 0).rgb * weight;
			whole += weight;
			sums[0] += light * 0.282095;
			sums[1] += light * 0.488603 * d.y;
			sums[2] += light * 0.488603 * d.z;
			sums[3] += light * 0.488603 * d.x;
			sums[4] += light * 1.092548 * d.x * d.y;
			sums[5] += light * 1.092548 * d.y * d.z;
			sums[6] += light * 0.315392 * (3.0 * d.z * d.z - 1.0);
			sums[7] += light * 1.092548 * d.x * d.z;
			sums[8] += light * 0.546274 * (d.x * d.x - d.y * d.y);
		}
	}
	let turn = 4.0 * PI / whole;
	for (var i = 0; i < 9; i++) {
		var lobe = 0.25;
		if (i == 0) {
			lobe = 1.0;
		} else if (i < 4) {
			lobe = 2.0 / 3.0;
		}
		harmonics[i] = vec4<f32>(sums[i] * turn * lobe, 0.0);
	}
}

// A point of a spread-out sequence in the unit square.
fn hammersley(i: u32, count: u32) -> vec2<f32> {
	return vec2<f32>((f32(i) + 0.5) / f32(count), f32(reverseBits(i)) * 2.3283064365386963e-10);
}

const LOOKS: u32 = 128u;

@compute @workgroup_size(8, 8)
fn prefilter(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(vec2<f32>(id.xy) >= params.size.xy)) {
		return;
	}
	let normal = direction_of((vec2<f32>(id.xy) + 0.5) / params.size.xy);
	let roughness = params.step.x;
	let last = params.step.y - 1.0;
	if (roughness <= 0.0) {
		textureStore(result, id.xy, textureSampleLevel(source, linear_sampler, place_of(normal), 0.0));
		return;
	}
	var helper = vec3<f32>(0.0, 1.0, 0.0);
	if (abs(normal.y) > 0.9) {
		helper = vec3<f32>(1.0, 0.0, 0.0);
	}
	let tangent = normalize(cross(helper, normal));
	let bitangent = cross(normal, tangent);
	let a = roughness * roughness;
	let a2 = a * a;
	// How much of the sphere a texel of the source covers at its full size.
	let base = vec2<f32>(textureDimensions(source));
	let texel = 4.0 * PI / (base.x * base.y);
	var sum = vec3<f32>(0.0);
	var weight = 0.0;
	for (var i = 0u; i < LOOKS; i++) {
		// A half vector by the distribution of GGX, looked at along the normal.
		let xi = hammersley(i, LOOKS);
		let cos_h = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
		let sin_h = sqrt(max(1.0 - cos_h * cos_h, 0.0));
		let phi = 2.0 * PI * xi.x;
		let h = tangent * (sin_h * cos(phi)) + bitangent * (sin_h * sin(phi)) + normal * cos_h;
		let light = 2.0 * cos_h * h - normal;
		let facing = dot(normal, light);
		if (facing <= 0.0) {
			continue;
		}
		// The rarer the looks around this way, the larger the part of the sky
		// each stands for: a smaller size of the source has its mean.
		let d = cos_h * cos_h * (a2 - 1.0) + 1.0;
		let chance = a2 / (PI * d * d) * 0.25;
		let covers = 1.0 / (f32(LOOKS) * chance);
		let level = clamp(0.5 * log2(covers / texel) + 1.0, 0.0, last);
		var uv = place_of(light);
		let edge = 0.5 / (base.y * exp2(-ceil(level)));
		uv.y = clamp(uv.y, edge, 1.0 - edge);
		sum += textureSampleLevel(source, linear_sampler, uv, level).rgb * facing;
		weight += facing;
	}
	textureStore(result, id.xy, vec4<f32>(sum / max(weight, 1e-4), 1.0));
}
