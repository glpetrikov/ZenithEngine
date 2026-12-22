// zenith-shader: Zenith/standard 12
// The standard material, as drawn by `zenith.opaque` and `zenith.transparent`.
//
// Group 0: what the pass was given (camera, lights, scene, environment,
// shadow map). Group 1: the material. Everything is in world space relative
// to the camera, so the view matrix has no translation.
//
// The lighting is Lambert for the diffuse part and Blinn-Phong for the
// specular one, with the shininess taken from the roughness. The environment
// is an equirectangular picture with a level for each roughness, for the
// reflections, and spherical harmonics for the matte part. If the graph has no
// `zenith.environment_light` node it is the picture of the sky itself, and a
// blurry look at it (a high mip level) is the ambient light.

import package::Zenith::common::{
	Camera, Lights, GpuLight, Scene, ShadowTile, Material, GRID_X, GRID_Y, GRID_Z, world_position, clip_position,
};
import package::Zenith::shadows::{pixel_noise, sun_tile_light, point_side, light_tile_light};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> lights: Lights;
@group(0) @binding(2) var<uniform> scene: Scene;
@group(0) @binding(3) var env_texture: texture_2d<f32>;
@group(0) @binding(4) var env_sampler: sampler;
@group(0) @binding(5) var shadow_map: texture_depth_2d;
@group(0) @binding(6) var shadow_sampler: sampler_comparison;
@group(0) @binding(7) var<storage, read> point_lights: array<GpuLight>;
@group(0) @binding(8) var<storage, read> light_grid: array<u32>;
@group(0) @binding(9) var light_shadow_atlas: texture_depth_2d;
@group(0) @binding(10) var<storage, read> light_shadow_tiles: array<ShadowTile>;
@group(0) @binding(11) var<storage, read> sky_harmonics: array<vec4<f32>, 9>;
@group(0) @binding(12) var contact_shadows: texture_2d<f32>;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var base_texture: texture_2d<f32>;
@group(1) @binding(2) var base_sampler: sampler;
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
@group(1) @binding(4) var normal_sampler: sampler;

struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
	@location(2) normal: vec3<f32>,
}

struct Instance {
	@location(5) model_0: vec4<f32>,
	@location(6) model_1: vec4<f32>,
	@location(7) model_2: vec4<f32>,
	@location(8) model_3: vec4<f32>,
	@location(9) normal_0: vec4<f32>,
	@location(10) normal_1: vec4<f32>,
	@location(11) normal_2: vec4<f32>,
}

struct VertexOutput {
	@builtin(position) @invariant clip: vec4<f32>,
	@location(0) uv: vec2<f32>,
	@location(1) normal: vec3<f32>,
	@location(2) world: vec3<f32>,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
	let world = world_position(model, vertex.position);
	var out: VertexOutput;
	out.clip = clip_position(camera.view_proj, world);
	out.uv = vertex.uv;
	out.normal = normalize(normal_matrix * vertex.normal);
	out.world = world.xyz;
	return out;
}

const MASKED: u32 = 1u;
const PI: f32 = 3.14159265;

// The direction as a place in an equirectangular picture.
fn equirect(direction: vec3<f32>) -> vec2<f32> {
	let u = atan2(direction.z, direction.x) / (2.0 * PI) + 0.5;
	let v = acos(clamp(direction.y, -1.0, 1.0)) / PI;
	return vec2<f32>(u, v);
}

// The normal of the surface turned by the normal map, with the frame of the
// surface taken from the derivatives of the position and the uv.
fn perturbed_normal(normal: vec3<f32>, world: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
	let tangent_space = textureSample(normal_texture, normal_sampler, uv).xyz * 2.0 - 1.0;
	let dp1 = dpdx(world);
	let dp2 = dpdy(world);
	let duv1 = dpdx(uv);
	let duv2 = dpdy(uv);
	let dp2perp = cross(dp2, normal);
	let dp1perp = cross(normal, dp1);
	let tangent = dp2perp * duv1.x + dp1perp * duv2.x;
	let bitangent = dp2perp * duv1.y + dp1perp * duv2.y;
	let inv_max = inverseSqrt(max(max(dot(tangent, tangent), dot(bitangent, bitangent)), 1e-12));
	let frame = mat3x3<f32>(tangent * inv_max, bitangent * inv_max, normal);
	return normalize(frame * tangent_space);
}

// How much of the light of a point or a spot light gets past the things
// between.
fn point_light_shadow(light: GpuLight, world: vec3<f32>, normal: vec3<f32>, noise: f32) -> f32 {
	if (light.params.y < 0.5 || light.params.y > scene.light_shadows.x) {
		return 1.0;
	}
	let to_light = light.position.xyz - world;
	var place = (u32(light.params.y) - 1u) * 6u;
	if (light.color.w < 0.5) {
		place += point_side(-to_light);
	}
	let tile = light_shadow_tiles[place];
	if (tile.rect.z <= 0.0) {
		// There was no room for it in the atlas.
		return 1.0;
	}
	return light_tile_light(
		light_shadow_atlas, shadow_sampler, tile, scene.light_shadows, scene.lamps.x, world, normal, to_light, noise,
	);
}

// The light of a point or a spot light on the surface: the diffuse and the
// specular part, times the color and the way the light fades. `face` is the
// normal without the normal map.
fn point_light_color(
	light: GpuLight,
	world: vec3<f32>,
	face: vec3<f32>,
	noise: f32,
	normal: vec3<f32>,
	view_dir: vec3<f32>,
	diffuse_color: vec3<f32>,
	specular_color: vec3<f32>,
	shininess: f32,
	normalization: f32,
) -> vec3<f32> {
	let offset = light.position.xyz - world;
	let distance = length(offset);
	let to_light = offset / max(distance, 1e-4);
	let range = max(light.position.w, 1e-3);
	let window = clamp(1.0 - pow(distance / range, 4.0), 0.0, 1.0);
	var attenuation = window * window / (distance * distance + 1.0);
	if (light.color.w > 0.5) {
		// A spot light: full inside the inner cone, nothing outside the outer.
		let cos_angle = dot(-to_light, light.direction.xyz);
		let cone = clamp((cos_angle - light.direction.w) / max(light.params.x - light.direction.w, 1e-4), 0.0, 1.0);
		attenuation *= cone * cone;
	}
	let n_dot_l = max(dot(normal, to_light), 0.0);
	if (n_dot_l * attenuation <= 0.0) {
		return vec3<f32>(0.0);
	}
	attenuation *= point_light_shadow(light, world, face, noise);
	let half_vector = normalize(to_light + view_dir);
	let specular = specular_color * normalization * pow(max(dot(normal, half_vector), 0.0), shininess);
	return (diffuse_color / PI + specular) * light.color.rgb * n_dot_l * attenuation;
}

// The place of the bits of the cell of a pixel in `light_grid`.
fn cell_start(frag: vec4<f32>, world: vec3<f32>) -> u32 {
	let view_z = -(camera.view * vec4<f32>(world, 1.0)).z;
	// Slice 0 is up to `cluster.x`, the logarithm starts there.
	var slice = 0u;
	if (view_z >= scene.cluster.x) {
		let past = floor(log(view_z / scene.cluster.x) * scene.cluster.y);
		slice = 1u + u32(clamp(past, 0.0, f32(GRID_Z - 2u)));
	}
	let tile_x = u32(clamp(frag.x / scene.render.x * f32(GRID_X), 0.0, f32(GRID_X - 1u)));
	let tile_y = u32(clamp(frag.y / scene.render.y * f32(GRID_Y), 0.0, f32(GRID_Y - 1u)));
	let words = arrayLength(&light_grid) / (GRID_X * GRID_Y * GRID_Z);
	return ((slice * GRID_Y + tile_y) * GRID_X + tile_x) * words;
}

fn cascade_light(i: u32, world: vec3<f32>, normal: vec3<f32>, to_light: vec3<f32>, noise: f32) -> f32 {
	return sun_tile_light(
		shadow_map, shadow_sampler, scene.sun.cascades[i], scene.sun.params, scene.sun.edge, world, normal, to_light, noise,
	);
}

// How much of the light of the sun reaches the point: 1 in the light, 0 in the
// shadow.
fn sun_light(world: vec3<f32>, normal: vec3<f32>, to_light: vec3<f32>, noise: f32) -> f32 {
	let count = u32(scene.sun.params.x);
	let view_z = -(camera.view * vec4<f32>(world, 1.0)).z;
	var start = 0.0;
	for (var i = 0u; i < count; i++) {
		let far = scene.sun.cascades[i].params.x;
		if (view_z < far) {
			let lit = cascade_light(i, world, normal, to_light, noise);
			// The end of a cascade goes over into the next one, and the end of
			// the last into the light.
			let width = max((far - start) * scene.sun.params.w, 1e-4);
			let over = clamp((view_z - far + width) / width, 0.0, 1.0);
			if (over <= 0.0) {
				return lit;
			}
			var next = 1.0;
			if (i + 1u < count) {
				next = cascade_light(i + 1u, world, normal, to_light, noise);
			}
			return mix(lit, next, over);
		}
		start = far;
	}
	return 1.0;
}

// The light of the sky on a white matte surface that looks along `n`.
fn sky_irradiance(n: vec3<f32>) -> vec3<f32> {
	let light = sky_harmonics[0].rgb * 0.282095
		+ (sky_harmonics[1].rgb * n.y + sky_harmonics[2].rgb * n.z + sky_harmonics[3].rgb * n.x) * 0.488603
		+ (sky_harmonics[4].rgb * n.x * n.y + sky_harmonics[5].rgb * n.y * n.z + sky_harmonics[7].rgb * n.x * n.z) * 1.092548
		+ sky_harmonics[6].rgb * 0.315392 * (3.0 * n.z * n.z - 1.0)
		+ sky_harmonics[8].rgb * 0.546274 * (n.x * n.x - n.y * n.y);
	return max(light, vec3<f32>(0.0));
}

// The sky as a surface of `roughness` mirrors it along `direction`.
fn sky_reflection(direction: vec3<f32>, roughness: f32) -> vec3<f32> {
	let level = roughness * scene.params.w;
	var uv = equirect(direction);
	// The picture goes around, but not over the poles.
	let edge = 0.5 / f32(textureDimensions(env_texture, u32(ceil(level))).y);
	uv.y = clamp(uv.y, edge, 1.0 - edge);
	return textureSampleLevel(env_texture, env_sampler, uv, level).rgb;
}

// How much of the reflected light a surface gives back, summed over the lobe of
// GGX: x times the color at a right angle, plus y (the fit of Karis to the usual
// lookup table).
fn environment_brdf(roughness: f32, facing: f32) -> vec2<f32> {
	let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
	let a = min(r.x * r.x, exp2(-9.28 * facing)) * r.x + r.y;
	return vec2<f32>(-1.04, 1.04) * a + r.zw;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	// The alpha test is at level 0 of the texture, like the pre-pass: they keep the
	// same pixels.
	let texel = textureSample(base_texture, base_sampler, in.uv);
	let albedo = material.base_color * texel;
	let cut_alpha = material.base_color.a * textureSampleLevel(base_texture, base_sampler, in.uv, 0.0).a;
	let normal = perturbed_normal(normalize(in.normal), in.world, in.uv);
	if ((material.flags & MASKED) != 0u && cut_alpha < material.alpha_cutoff) {
		discard;
	}

	let roughness = clamp(material.roughness, 0.04, 1.0);
	let metallic = clamp(material.metallic, 0.0, 1.0);
	let diffuse_color = albedo.rgb * (1.0 - metallic);
	let specular_color = mix(vec3<f32>(0.04), albedo.rgb, metallic);
	let view_dir = normalize(-in.world);
	let shininess = clamp(2.0 / (roughness * roughness * roughness * roughness) - 2.0, 1.0, 4096.0);
	let normalization = (shininess + 8.0) / (8.0 * PI);

	var color = vec3<f32>(0.0);
	let noise = pixel_noise(in.clip.xy);
	let face = normalize(in.normal);

	for (var i = 0u; i < lights.counts.x; i++) {
		let light = lights.directional[i];
		let to_light = -normalize(light.direction.xyz);
		let n_dot_l = max(dot(normal, to_light), 0.0);
		var visibility = 1.0;
		if (light.color.w > 0.5) {
			visibility = sun_light(in.world, face, to_light, noise);
			if (scene.render.z > 0.5) {
				visibility = min(visibility, textureLoad(contact_shadows, vec2<i32>(in.clip.xy), 0).r);
			}
		}
		let half_vector = normalize(to_light + view_dir);
		let specular = specular_color * normalization * pow(max(dot(normal, half_vector), 0.0), shininess);
		color += (diffuse_color / PI + specular) * light.color.rgb * n_dot_l * visibility;
	}

	// The point and spot lights: those of the cell of the pixel, or all of them
	// if the graph has no grid.
	if (scene.cluster.z > 0.5) {
		let first = cell_start(in.clip, in.world);
		let words = (lights.counts.y + 31u) / 32u;
		for (var word = 0u; word < words; word++) {
			var bits = light_grid[first + word];
			while (bits != 0u) {
				let index = word * 32u + countTrailingZeros(bits);
				bits &= bits - 1u;
				color += point_light_color(
					point_lights[index], in.world, face, noise, normal, view_dir, diffuse_color, specular_color, shininess, normalization,
				);
			}
		}
	} else {
		for (var i = 0u; i < lights.counts.y; i++) {
			color += point_light_color(
				point_lights[i], in.world, face, noise, normal, view_dir, diffuse_color, specular_color, shininess, normalization,
			);
		}
	}

	var ambient = scene.ambient.rgb * diffuse_color;
	if (scene.params.y > 1.5) {
		let brdf = environment_brdf(roughness, max(dot(normal, view_dir), 0.0));
		let given_back = specular_color * brdf.x + brdf.y;
		let reflection = sky_reflection(reflect(-view_dir, normal), roughness);
		// What is mirrored does not go into the matte part.
		ambient += scene.params.z * sky_irradiance(normal) * diffuse_color * (vec3<f32>(1.0) - given_back);
		ambient += scene.params.x * reflection * given_back;
	} else if (scene.params.y > 0.5) {
		let max_lod = scene.params.w;
		let irradiance = textureSampleLevel(env_texture, env_sampler, equirect(normal), max_lod).rgb;
		let reflected = reflect(-view_dir, normal);
		let reflection = textureSampleLevel(env_texture, env_sampler, equirect(reflected), roughness * max_lod).rgb;
		let facing = 1.0 - max(dot(normal, view_dir), 0.0);
		let fresnel = specular_color + (vec3<f32>(1.0) - specular_color) * pow(facing, 5.0) * (1.0 - roughness);
		ambient += scene.params.x * (irradiance * diffuse_color + reflection * fresnel);
	}
	color += ambient;

	return vec4<f32>(color, albedo.a);
}
