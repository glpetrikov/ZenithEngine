// zenith-shader: Zenith/probe_picture 1
// The six views of a reflection probe as one picture (equirectangular, like the
// sky). `Zenith/environment` blurs it then for each roughness.

struct Params {
	// xy: the size of the picture, z: the brightest light that counts.
	size: vec4<f32>,
	// For each view: to its right, up, and the way it looks.
	views: array<array<vec4<f32>, 3>, 6>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var view_0: texture_2d<f32>;
@group(0) @binding(3) var view_1: texture_2d<f32>;
@group(0) @binding(4) var view_2: texture_2d<f32>;
@group(0) @binding(5) var view_3: texture_2d<f32>;
@group(0) @binding(6) var view_4: texture_2d<f32>;
@group(0) @binding(7) var view_5: texture_2d<f32>;
@group(0) @binding(8) var result: texture_storage_2d<rgba16float, write>;

const PI: f32 = 3.14159265;

fn look(which: u32, uv: vec2<f32>) -> vec3<f32> {
	switch which {
		case 0u: { return textureSampleLevel(view_0, linear_sampler, uv, 0.0).rgb; }
		case 1u: { return textureSampleLevel(view_1, linear_sampler, uv, 0.0).rgb; }
		case 2u: { return textureSampleLevel(view_2, linear_sampler, uv, 0.0).rgb; }
		case 3u: { return textureSampleLevel(view_3, linear_sampler, uv, 0.0).rgb; }
		case 4u: { return textureSampleLevel(view_4, linear_sampler, uv, 0.0).rgb; }
		default: { return textureSampleLevel(view_5, linear_sampler, uv, 0.0).rgb; }
	}
}

@compute @workgroup_size(8, 8)
fn join_views(@builtin(global_invocation_id) id: vec3<u32>) {
	if (any(vec2<f32>(id.xy) >= params.size.xy)) {
		return;
	}
	let uv = (vec2<f32>(id.xy) + 0.5) / params.size.xy;
	let turn = (uv.x - 0.5) * 2.0 * PI;
	let down = uv.y * PI;
	let direction = vec3<f32>(sin(down) * cos(turn), cos(down), sin(down) * sin(turn));
	// The view that looks this way most.
	var best = 0u;
	var most = -1.0;
	for (var i = 0u; i < 6u; i++) {
		let ahead = dot(direction, params.views[i][2].xyz);
		if (ahead > most) {
			most = ahead;
			best = i;
		}
	}
	let at = vec2<f32>(dot(direction, params.views[best][0].xyz), -dot(direction, params.views[best][1].xyz)) / most;
	let light = look(best, at * 0.5 + 0.5);
	textureStore(result, id.xy, vec4<f32>(clamp(light, vec3<f32>(0.0), vec3<f32>(params.size.z)), 1.0));
}
