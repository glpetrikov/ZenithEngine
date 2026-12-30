// zenith-shader: Zenith/standard 26
// The standard material, as drawn by `zenith.opaque` and `zenith.transparent`.
//
// Group 0: what the pass was given (camera, lights, scene, environment,
// shadow map). Group 1: the material (`surface.wesl`). Everything is in world
// space relative to the camera, so the view matrix has no translation.
//
// How the light is given back is in `brdf.wesl`. The environment is an
// equirectangular picture with a level for each roughness, for the reflections,
// and spherical harmonics for the matte part. If the graph has no
// `zenith.environment_light` node it is the picture of the sky itself, and a
// blurry look at it (a high mip level) is the ambient light.

import package::Zenith::common::{
	Camera, Lights, GpuLight, Scene, ShadowTile, GRID_X, GRID_Y, GRID_Z, world_position, clip_position,
	BouncedLight, unpack_bounced, sides_of, is_faded, fade_shift, is_spot, lamp_strength, window_of, KIND_SPOT, KIND_TUBE,
};
import package::Zenith::brdf::{
	PI, Facets, facets, reflected, for_ball, is_lit, environment_brdf, widened, main_direction, mirror_occlusion,
};
@if(anisotropy) import package::Zenith::brdf::{stretched, bent_normal};
@if(cloth) import package::Zenith::brdf::with_cloth;
@if(coat) import package::Zenith::brdf::with_coat;
@if(transmission) import package::Zenith::surface::BLENDED;
import package::Zenith::surface::{material, DOUBLE_SIDED, Place, Surface, placed_uv, surface_at, is_cut};
import package::Zenith::area_light::{Lobe, lobe_of, axes_of, shape_of, covered};
@if(in_front) import package::Zenith::mirror_probes::{Probe, from_probe};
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
@group(0) @binding(13) var ambient_occlusion: texture_2d<f32>;
// For `zenith.transparent` the picture without what light goes through, a blurrier one
// at each level. For `zenith.opaque` the three layers of `decals.wesl`.
@group(0) @binding(14) var scene_layers: texture_2d_array<f32>;
// The light from all sides (`pack_bounced`).
@group(0) @binding(15) var bounced_light: texture_2d<u32>;
// What a glossy surface mirrors, and how much of it is known.
@if(!in_front) @group(0) @binding(16) var reflections: texture_2d<f32>;
// What `zenith.transparent` draws is not in the depth the reflections are made of: it
// looks at the probes itself.
@if(in_front) @group(0) @binding(16) var probe_pictures: texture_2d_array<f32>;
// 17 is the table of `area_light.wesl`.
@if(in_front) @group(0) @binding(18) var<uniform> mirror_probes: array<Probe, 16>;

struct Vertex {
	@location(0) position: vec3<f32>,
	@location(1) uv: vec2<f32>,
	@location(2) normal: vec3<f32>,
	@if(tangents) @location(3) tangent: vec4<f32>,
	@if(vertex_color || layer) @location(4) color: vec4<f32>,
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
	@if(tangents) @location(3) tangent: vec3<f32>,
	@if(tangents) @location(4) bitangent: vec3<f32>,
	@if(vertex_color || layer) @location(5) color: vec4<f32>,
	// The place in the space of the thing in meters, and the axes of that space.
	@if(object_planes) @location(6) planar: vec3<f32>,
	@if(object_planes) @location(7) @interpolate(flat) axis_x: vec3<f32>,
	@if(object_planes) @location(8) @interpolate(flat) axis_y: vec3<f32>,
	@if(object_planes) @location(9) @interpolate(flat) axis_z: vec3<f32>,
	// How large the thing is made: its thickness grows with it.
	@if(transmission) @location(10) @interpolate(flat) scale: f32,
	// It goes over to another level of detail: `is_faded`.
	@if(fade) @location(11) @interpolate(flat) fade: f32,
}

@vertex
fn vs_main(vertex: Vertex, instance: Instance) -> VertexOutput {
	let model = mat4x4<f32>(instance.model_0, instance.model_1, instance.model_2, instance.model_3);
	let normal_matrix = mat3x3<f32>(instance.normal_0.xyz, instance.normal_1.xyz, instance.normal_2.xyz);
	let world = world_position(model, vertex.position);
	var out: VertexOutput;
	out.clip = clip_position(camera.view_proj, world);
	out.uv = placed_uv(vertex.uv);
	out.normal = normalize(normal_matrix * vertex.normal);
	out.world = world.xyz;
	@if(fade) {
		out.fade = instance.normal_1.w;
	}
	@if(vertex_color || layer) {
		out.color = vertex.color;
	}
	@if(transmission) {
		out.scale = pow(abs(determinant(mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz))), 1.0 / 3.0);
	}
	@if(object_planes) {
		let size = vec3<f32>(length(model[0].xyz), length(model[1].xyz), length(model[2].xyz));
		out.planar = vertex.position * size;
		out.axis_x = model[0].xyz / max(size.x, 1e-9);
		out.axis_y = model[1].xyz / max(size.y, 1e-9);
		out.axis_z = model[2].xyz / max(size.z, 1e-9);
	}
	@if(tangents) {
		let place = mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
		out.tangent = normalize(place * vertex.tangent.xyz);
		out.bitangent = normalize(place * (cross(vertex.normal, vertex.tangent.xyz) * vertex.tangent.w));
	}
	return out;
}

// The direction as a place in an equirectangular picture.
fn equirect(direction: vec3<f32>) -> vec2<f32> {
	let u = atan2(direction.z, direction.x) / (2.0 * PI) + 0.5;
	let v = acos(clamp(direction.y, -1.0, 1.0)) / PI;
	return vec2<f32>(u, v);
}

// How much of the light of a point or a spot light gets past the things
// between.
fn point_light_shadow(light: GpuLight, world: vec3<f32>, normal: vec3<f32>, noise: f32) -> f32 {
	if (light.params.y < 0.5 || light.params.y > scene.light_shadows.x) {
		return 1.0;
	}
	let to_light = light.position.xyz - world;
	var place = (u32(light.params.y) - 1u) * 6u;
	if (!is_spot(light)) {
		place += point_side(-to_light);
	}
	let tile = light_shadow_tiles[place];
	if (tile.rect.z <= 0.0) {
		// There was no room for it in the atlas.
		return 1.0;
	}
	return light_tile_light(
		light_shadow_atlas, shadow_sampler, tile, scene.light_shadows, max(scene.lamps.x, light.params.w), world, normal,
		to_light, noise,
	);
}

// The radius of a lamp in meters, for its highlight: that of a common bulb. Not that of the
// shadows (`scene.lamps.x`), which is only there while a lamp in the picture has some.
const BULB: f32 = 0.03;

// The light of a point or a spot light that the surface gives back. `face` is the
// normal without the normal map.
fn point_light_color(light: GpuLight, world: vec3<f32>, face: vec3<f32>, noise: f32, s: Facets) -> vec3<f32> {
	let offset = light.position.xyz - world;
	let distance = length(offset);
	let to_light = offset / max(distance, 1e-4);
	var strength = lamp_strength(light, to_light, distance);
	if (strength <= 0.0 || !is_lit(s, to_light)) {
		return vec3<f32>(0.0);
	}
	strength *= point_light_shadow(light, world, face, noise);
	return reflected(for_ball(s, BULB, distance), to_light) * light.color.rgb * strength;
}

// The surface of a pixel, ready for the area lights.
struct ForArea {
	axes: mat3x3<f32>,
	lobe: Lobe,
	@if(coat) coat_axes: mat3x3<f32>,
	@if(coat) coat_lobe: Lobe,
}

fn ready_for_area(s: Facets) -> ForArea {
	var out: ForArea;
	out.axes = axes_of(s.normal, s.view);
	out.lobe = lobe_of(sqrt(s.a), s.n_dot_v);
	@if(coat) {
		out.coat_axes = axes_of(s.coat_normal, s.view);
		out.coat_lobe = lobe_of(sqrt(s.coat_a), s.coat_n_dot_v);
	}
	return out;
}

// The light of an area light that the surface gives back.
fn area_light_color(
	light: GpuLight,
	world: vec3<f32>,
	face: vec3<f32>,
	noise: f32,
	s: Facets,
	area: ForArea,
) -> vec3<f32> {
	let offset = light.position.xyz - world;
	let window = window_of(light, length(offset));
	let behind = dot(offset, light.direction.xyz) >= 0.0;
	if (window <= 0.0 || (behind && light.color.w < KIND_TUBE - 0.5 && light.direction.w < 0.5)) {
		return vec3<f32>(0.0);
	}
	let shape = shape_of(light, world);
	let mirrored = area.lobe.size.x * s.f0 + area.lobe.size.y * (vec3<f32>(s.f90) - s.f0);
	var back = s.diffuse * (vec3<f32>(1.0) - mirrored) * covered(shape, area.axes);
	back += mirrored * s.again * covered(shape, area.lobe.straight * area.axes);
	@if(cloth) {
		// The fibers get it as from a lamp in its middle.
		let distance = length(offset);
		let to_light = offset / max(distance, 1e-4);
		let strength = lamp_strength(light, to_light, distance) / max(window, 1e-4);
		var fibers = s;
		fibers.diffuse = vec3<f32>(0.0);
		fibers.f0 = vec3<f32>(0.0);
		fibers.f90 = 0.0;
		back = back * s.under_cloth + reflected(fibers, to_light) * strength;
	}
	@if(coat) {
		back *= s.under_coat;
		let varnish = area.coat_lobe.size.x * 0.04 + area.coat_lobe.size.y * 0.96;
		back += vec3<f32>(s.coat * varnish * covered(shape, area.coat_lobe.straight * area.coat_axes));
	}
	if (max(back.r, max(back.g, back.b)) <= 0.0) {
		return vec3<f32>(0.0);
	}
	return back * light.color.rgb * (window * point_light_shadow(light, world, face, noise));
}

// The light of any lamp that the surface gives back.
fn lamp_color(
	light: GpuLight,
	world: vec3<f32>,
	face: vec3<f32>,
	noise: f32,
	s: Facets,
	area: ForArea,
) -> vec3<f32> {
	if (light.color.w > KIND_SPOT + 0.5) {
		return area_light_color(light, world, face, noise, s, area);
	}
	return point_light_color(light, world, face, noise, s);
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

// The light of the lamps: those of the cell of the pixel, or all of them if the
// graph has no grid.
fn lamps(frag: vec4<f32>, world: vec3<f32>, face: vec3<f32>, noise: f32, s: Facets) -> vec3<f32> {
	var color = vec3<f32>(0.0);
	var area: ForArea;
	if (lights.counts.z > 0u) {
		area = ready_for_area(s);
	}
	if (scene.cluster.z > 0.5) {
		let first = cell_start(frag, world);
		let words = (lights.counts.y + 31u) / 32u;
		for (var word = 0u; word < words; word++) {
			var bits = light_grid[first + word];
			while (bits != 0u) {
				let index = word * 32u + countTrailingZeros(bits);
				bits &= bits - 1u;
				color += lamp_color(point_lights[index], world, face, noise, s, area);
			}
		}
	} else {
		for (var i = 0u; i < lights.counts.y; i++) {
			color += lamp_color(point_lights[i], world, face, noise, s, area);
		}
	}
	return color;
}

// How much of the sky a pixel sees, by the occlusion map and by what is around it
// in the picture.
fn openness(frag: vec4<f32>, by_map: f32) -> f32 {
	if (scene.lamps.y <= 0.0) {
		return by_map;
	}
	let around = pow(textureLoad(ambient_occlusion, vec2<i32>(frag.xy), 0).r, scene.lamps.z);
	return min(by_map, mix(1.0, around, scene.lamps.y));
}

// What comes to a point from all sides.
struct Around {
	// The mean light on the matte part, and the flat light that is not mirrored.
	matte: vec3<f32>,
	flat_light: vec3<f32>,
	// What a mirror sees where it does not see the sky, and how much of the sky it does.
	room: vec3<f32>,
	sky: f32,
	// What was found that is mirrored at this pixel, and how much of it is known.
	mirrored: vec4<f32>,
	@if(in_front) world: vec3<f32>,
	@if(in_front) face: vec3<f32>,
}

// The light from all sides at a pixel: that of the probes, and where there are none that
// of the sky. `face` is the normal without the normal map.
fn around(frag: vec4<f32>, world: vec3<f32>, normal: vec3<f32>, face: vec3<f32>) -> Around {
	var out: Around;
	out.flat_light = scene.ambient.rgb;
	out.sky = 1.0;
	@if(!in_front) {
		if (scene.cluster.w > 0.5) {
			out.mirrored = textureLoad(reflections, vec2<i32>(frag.xy), 0);
		}
	}
	@if(in_front) {
		out.world = world;
		out.face = face;
	}
	if (scene.params.y > 0.5) {
		out.matte = scene.params.z * irradiance_at(normal);
	}
	if (scene.render.w < 0.5) {
		return out;
	}
	let known = unpack_bounced(textureLoad(bounced_light, vec2<i32>(frag.xy), 0));
	if (known.known <= 0.0) {
		return out;
	}
	// The probes were asked about the face; a bump leans to one side of it.
	let sides = sides_of(face);
	let lean = vec2<f32>(dot(normal, sides[0]), dot(normal, sides[1])) * 1.41421356;
	let lit = known.light * clamp(1.0 + dot(lean, known.lean), 0.2, 3.0);
	// Where it is darker than under the open sky, a part of the sky is hidden, and a
	// mirror sees what hides it.
	let level = vec3<f32>(0.2126, 0.7152, 0.0722);
	let open = clamp(dot(known.light, level) / max(dot(out.matte + out.flat_light, level), 1e-5), 0.0, 1.0);
	out.sky = mix(1.0, open * open, known.known);
	out.room = lit;
	out.matte = mix(out.matte, lit, known.known);
	out.flat_light *= 1.0 - known.known;
	return out;
}

// The sky as a surface mirrors it, or the room.
fn mirrored_light(direction: vec3<f32>, roughness: f32, light: Around) -> vec3<f32> {
	var sky = vec3<f32>(0.0);
	if (scene.params.y > 0.5) {
		sky = scene.params.x * sky_reflection(direction, roughness);
	}
	var mirrored = light.mirrored;
	@if(in_front) {
		let level = roughness * f32(textureNumLevels(probe_pictures) - 1u);
		for (var i = 0u; i < u32(scene.cluster.w) && mirrored.a < 0.999; i++) {
			mirrored += from_probe(
				mirror_probes[i], probe_pictures, env_sampler, light.world, light.face, direction, level, 1.0 - mirrored.a,
			);
		}
		// The light of the probes is times their share already.
		return mix(light.room, sky, light.sky) * (1.0 - mirrored.a) + mirrored.rgb;
	}
	return mix(mix(light.room, sky, light.sky), mirrored.rgb, mirrored.a);
}

// The light from all sides that a surface gives back. `occlusion` is how open the point
// is, `face` the normal without the normal map, `stretch` how long the highlight is.
fn ambient(s: Facets, face: vec3<f32>, roughness: f32, occlusion: f32, stretch: f32, light: Around) -> vec3<f32> {
	var color = light.flat_light * s.diffuse * occlusion;
	let soft = light.flat_light + light.matte;
	color += sky_on(s, face, roughness, occlusion, stretch, light);
	@if(cloth) {
		color = color * s.under_cloth + soft * s.fiber * (s.fiber_share * occlusion);
	}
	@if(coat) {
		color *= s.under_coat;
		let smoothness = material.coat.y;
		let sky = mirrored_light(main_direction(s.coat_normal, s.view, smoothness), smoothness, light);
		color += sky * (s.coat_share * mirror_occlusion(s.coat_n_dot_v, occlusion, smoothness));
	}
	return color;
}

// The light of the sky on a white matte surface that looks along `normal`, from
// the numbers of the graph or from a blurry look at the picture.
fn irradiance_at(normal: vec3<f32>) -> vec3<f32> {
	if (scene.params.y > 1.5) {
		return sky_irradiance(normal);
	}
	return textureSampleLevel(env_texture, env_sampler, equirect(normal), scene.params.w).rgb;
}

// The light of the sky and of the room that the surface itself gives back.
fn sky_on(
	s: Facets,
	face: vec3<f32>,
	roughness: f32,
	occlusion: f32,
	stretch: f32,
	light: Around,
) -> vec3<f32> {
	let share = environment_brdf(roughness, s.n_dot_v);
	let given_back = (s.f0 * share.x + s.f90 * share.y) * s.again;
	var normal = s.normal;
	@if(anisotropy) {
		normal = bent_normal(s, stretch, roughness);
	}
	let direction = main_direction(normal, s.view, roughness);
	var reflection = mirrored_light(direction, roughness, light);
	@if(bumps) {
		// A bump may lean so far that it would mirror what is under the surface.
		let horizon = clamp(1.0 + dot(direction, face), 0.0, 1.0);
		reflection *= horizon * horizon;
	}
	// What is mirrored does not go into the matte part.
	return light.matte * s.diffuse * (vec3<f32>(1.0) - given_back) * occlusion
		+ reflection * given_back * mirror_occlusion(s.n_dot_v, occlusion, roughness);
}

// The light that comes from behind through a glass of `thickness` meters: the
// picture where the bent ray comes out, as if there was nothing between that
// place and what is seen there. The rougher, the blurrier.
@if(transmission)
fn light_from_behind(s: Facets, world: vec3<f32>, thickness: f32, roughness: f32) -> vec3<f32> {
	let ior = material.glass.z;
	let way = refract(-s.view, s.normal, 1.0 / ior) * thickness;
	let clip = clip_position(camera.view_proj, vec4<f32>(world + way, 1.0));
	let there = clip.xy / max(clip.w, 1e-6) * vec2<f32>(0.5, -0.5) + 0.5;
	// What bends no light does not scatter it either.
	let level = roughness * clamp(ior * 2.0 - 2.0, 0.0, 1.0) * (scene.lamps.w - 1.0);
	let edge = 0.5 / vec2<f32>(textureDimensions(scene_layers, u32(ceil(level))));
	let light = textureSampleLevel(scene_layers, env_sampler, clamp(there, edge, 1.0 - edge), 0, level).rgb;
	return light * exp(-material.absorption.rgb * length(way));
}

// The surface with the decals of the pixel on it.
fn with_decals(below: Surface, frag: vec4<f32>) -> Surface {
	let pixel = vec2<i32>(frag.xy);
	let color = textureLoad(scene_layers, pixel, 0, 0);
	let normal = textureLoad(scene_layers, pixel, 1, 0);
	let rest = textureLoad(scene_layers, pixel, 2, 0);
	var s = below;
	// It is stored as sRGB.
	let linear = select(pow((color.rgb + 0.055) / 1.055, vec3<f32>(2.4)), color.rgb / 12.92, color.rgb <= vec3<f32>(0.04045));
	s.albedo = vec4<f32>(s.albedo.rgb * color.a + linear, s.albedo.a);
	// Its numbers are 0..1 for -1..1, as many as there is of them.
	if (normal.a < 1.0) {
		s.normal = normalize(s.normal * normal.a + normal.xyz * 2.0 - (1.0 - normal.a));
	}
	s.roughness = s.roughness * rest.a + rest.r;
	s.metallic = s.metallic * rest.a + rest.g;
	s.occlusion = s.occlusion * rest.a + rest.b;
	// What gives light under it gives as much less, and so do the varnish and the
	// fibers.
	s.emissive *= color.a;
	s.own *= color.a;
	return s;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
	var place: Place;
	place.uv = in.uv;
	place.normal = normalize(in.normal);
	place.view = normalize(-in.world);
	place.distance = length(in.world);
	place.bias = camera.origin.w;
	@if(tangents) {
		place.tangent = in.tangent;
		place.bitangent = in.bitangent;
	}
	@if(vertex_color || layer) {
		place.color = in.color;
	}
	@if(triplanar && !object_planes) {
		place.planar = in.world + camera.origin.xyz;
		place.planar_dx = dpdx(in.world);
		place.planar_dy = dpdy(in.world);
		place.axes = mat3x3<f32>(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0);
	}
	@if(object_planes) {
		place.planar = in.planar;
		place.planar_dx = dpdx(in.planar);
		place.planar_dy = dpdy(in.planar);
		place.axes = mat3x3<f32>(in.axis_x, in.axis_y, in.axis_z);
	}
	var surface = surface_at(place);
	var face = place.normal;
	if (!front && (material.flags & DOUBLE_SIDED) != 0u) {
		// The back of a thin thing: what stands out of the front goes in here.
		surface.normal = -surface.normal;
		face = -face;
	}
	if (scene.lamps.w < -0.5) {
		surface = with_decals(surface, in.clip);
	}
	let for_lights = widened(surface.roughness, surface.normal);
	@if(coat) {
		let coat_for_lights = widened(material.coat.y, face);
	}
	if (is_cut(in.uv)) {
		discard;
	}
	@if(fade) {
		if (is_faded(in.clip.xy, in.fade, fade_shift(camera))) {
			discard;
		}
	}
	var ready = facets(
		surface.normal,
		place.view,
		surface.albedo.rgb,
		surface.metallic,
		surface.roughness,
		material.emissive.w,
		for_lights,
	);

	var color = surface.emissive;
	@if(transmission) {
		// Of what is not mirrored, this part goes through and the rest is matte.
		let goes_through = material.glass.x * surface.own * (1.0 - surface.metallic);
		let share = environment_brdf(surface.roughness, ready.n_dot_v);
		let mirrored = (ready.f0 * share.x + ready.f90 * share.y) * ready.again;
		var passes = surface.albedo.rgb * (vec3<f32>(1.0) - mirrored) * goes_through;
		ready.diffuse *= 1.0 - goes_through;
	}
	var stretch = 0.0;
	@if(anisotropy) {
		stretch = material.stretch.z * surface.own;
		ready = stretched(ready, surface.along, stretch);
	}
	@if(cloth) {
		ready = with_cloth(ready, material.cloth.rgb * surface.own, material.cloth.w);
		color *= ready.under_cloth;
	}
	@if(coat) {
		ready = with_coat(ready, face, material.coat.x * surface.own, material.coat.y, coat_for_lights);
		color *= ready.under_coat;
	}
	// With temporal anti-aliasing the grain of the shadows is another one in each frame, and
	// the mean of them is smooth. The jitter is as good as the number of the frame.
	let moved = camera.jitter.x * camera.viewport.x * 0.5 + 0.5;
	let noise = fract(pixel_noise(in.clip.xy) + select(0.0, moved, camera.jitter.x != 0.0));
	for (var i = 0u; i < lights.counts.x; i++) {
		let light = lights.directional[i];
		let to_light = -normalize(light.direction.xyz);
		var visibility = 1.0;
		if (light.color.w > 0.5) {
			visibility = sun_light(in.world, face, to_light, noise);
			if (scene.render.z > 0.5) {
				visibility = min(visibility, textureLoad(contact_shadows, vec2<i32>(in.clip.xy), 0).r);
			}
		}
		color += reflected(ready, to_light) * light.color.rgb * visibility;
	}
	color += lamps(in.clip, in.world, face, noise, ready);
	let from_all_sides = around(in.clip, in.world, ready.normal, face);
	color += ambient(ready, face, surface.roughness, openness(in.clip, surface.occlusion), stretch, from_all_sides);
	var alpha = surface.albedo.a;
	@if(transmission) {
		@if(cloth) {
			passes *= ready.under_cloth;
		}
		@if(coat) {
			passes *= ready.under_coat;
		}
		alpha = select(1.0, alpha, (material.flags & BLENDED) != 0u);
		if (scene.lamps.w > 0.5) {
			color += passes * light_from_behind(ready, in.world, material.glass.y * in.scale, surface.roughness);
		} else {
			// There is no picture to read: it lets through what blending can.
			let solid = clamp(1.0 - dot(passes, vec3<f32>(1.0 / 3.0)), 0.02, 1.0);
			color /= solid;
			alpha *= solid;
		}
	}
	return vec4<f32>(color, alpha);
}
