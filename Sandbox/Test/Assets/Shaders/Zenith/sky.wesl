// zenith-shader: Zenith/sky 3
// The sky in the direction each pixel looks: an equirectangular picture, or (`fs_air`)
// the tables of `zenith.atmosphere` with the disc of the sun.

import package::Zenith::common::Camera;
import package::Zenith::air::{Air, sky_color, sun_disc};

struct Params {
	intensity: f32,
	pad0: f32,
	pad1: f32,
	pad2: f32,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var env_texture: texture_2d<f32>;
@group(0) @binding(3) var env_sampler: sampler;
// For `fs_air` in the place of the picture.
@group(0) @binding(4) var<uniform> air: Air;
@group(0) @binding(5) var sky_table: texture_2d<f32>;
@group(0) @binding(6) var way_out_table: texture_2d<f32>;

struct VertexOutput {
	@builtin(position) position: vec4<f32>,
	@location(0) clip: vec2<f32>,
}

const PI: f32 = 3.14159265;

@vertex
fn vs_main(@builtin(vertex_index) id: u32) -> VertexOutput {
	// One triangle over the screen, on the far plane (depth 0, reversed-Z): what
	// was drawn before is nearer and keeps its pixels.
	let uv = vec2<f32>(vec2<u32>((id << 1u) & 2u, id & 2u));
	var out: VertexOutput;
	out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
	out.clip = uv * 2.0 - 1.0;
	return out;
}

// The way the pixel looks. The view matrix has no translation, so a point on the near
// plane (depth 1; the far plane is at infinity) is the direction itself.
fn direction_at(clip: vec2<f32>) -> vec3<f32> {
	let near = camera.inv_view_proj * vec4<f32>(clip, 1.0, 1.0);
	return normalize(near.xyz / near.w);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let direction = direction_at(in.clip);
	let u = atan2(direction.z, direction.x) / (2.0 * PI) + 0.5;
	let v = acos(clamp(direction.y, -1.0, 1.0)) / PI;
	let color = textureSampleLevel(env_texture, env_sampler, vec2<f32>(u, v), 0.0).rgb;
	return vec4<f32>(color * params.intensity, 1.0);
}

@fragment
fn fs_air(in: VertexOutput) -> @location(0) vec4<f32> {
	let direction = direction_at(in.clip);
	let color = sky_color(air, sky_table, env_sampler, direction) + sun_disc(air, way_out_table, env_sampler, direction);
	return vec4<f32>(min(color * params.intensity, vec3<f32>(60000.0)), 1.0);
}
