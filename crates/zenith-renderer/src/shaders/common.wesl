// zenith-shader: Zenith/common 23
// The structs the passes that draw meshes agree on with the shaders: the
// camera, the lights and the scene (group 0) and the material (group 1). Their
// Rust twins are `CameraUniform`, `LightsUniform`, `SceneUniform` and
// `MaterialUniform`; change both together.

// The position of a point of a model in the world, relative to the camera, and its
// place on the screen. Every vertex shader that writes depth, or that is
// drawn against the depth of another pass (the pre-pass and the pass that
// shades after it test for an equal depth), takes the position from these two
// functions and marks `@builtin(position)` with `@invariant`: the same
// operations in the same order give the same bits in every shader, and a
// pixel is never lost to the last digit of the depth.
fn world_position(model: mat4x4<f32>, position: vec3<f32>) -> vec4<f32> {
	return model * vec4<f32>(position, 1.0);
}

fn clip_position(view_proj: mat4x4<f32>, world: vec4<f32>) -> vec4<f32> {
	return view_proj * world;
}

// Whether a model that goes over to another level of detail leaves out this
// pixel. `fade` is that of the instance: 0 for one that does not, `f` for the level
// that comes (it has the part `f` of the pixels), `-f` for the one that goes (it has
// the others). `shift`: another pattern, 0 for the one that stands still.
fn is_faded(pixel: vec2<f32>, fade: f32, shift: f32) -> bool {
	if (fade == 0.0) {
		return false;
	}
	let at = floor(pixel) + 5.588238 * shift;
	let noise = fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715))));
	return (noise < abs(fade)) != (fade > 0.0);
}

// Temporal anti-aliasing mixes the patterns of its frames to an even picture. Without
// it (there is no jitter) one pattern stays.
fn fade_shift(camera: Camera) -> f32 {
	let place = camera.jitter.xy * camera.viewport.xy;
	return floor(fract(dot(place, vec2<f32>(3.7, 9.1))) * 64.0);
}

struct Camera {
	view: mat4x4<f32>,
	proj: mat4x4<f32>,
	view_proj: mat4x4<f32>,
	inv_view_proj: mat4x4<f32>,
	// The size of the viewport in pixels, then near and far.
	viewport: vec4<f32>,
	// The matrix of the last frame (relative to where the camera was).
	prev_view_proj: mat4x4<f32>,
	// The jitter of temporal anti-aliasing in clip space: xy of this frame, zw of
	// the last. `view_proj` has it already; the others do not.
	jitter: vec4<f32>,
	// xyz: the place of the camera in the world, less whole steps of 1024 meters. A
	// pattern that repeats in them lies still in the world. w: what is added to the
	// level a texture is read at.
	origin: vec4<f32>,
}

struct DirectionalLight {
	// The way the light travels; w is how strong it is in the fog.
	direction: vec4<f32>,
	// Color times illuminance; w is 1 for the light that casts the shadow.
	color: vec4<f32>,
}

// The kinds of a light in the storage buffer, in the w of its color.
const KIND_SPOT: f32 = 1.0;
const KIND_RECTANGLE: f32 = 2.0;
const KIND_DISC: f32 = 3.0;
const KIND_TUBE: f32 = 4.0;

// A point, a spot or an area light, in the storage buffer.
struct GpuLight {
	// Relative to the camera; w is the range.
	position: vec4<f32>,
	// Color times intensity, or how bright the surface of an area light is; w is 0 for a
	// point light, else a `KIND_`.
	color: vec4<f32>,
	// The way a spot light or an area light shines; w is the cosine of the outer angle of a
	// spot light, and 1 for an area light with two sides.
	direction: vec4<f32>,
	// x: the cosine of the inner angle of a spot light, or the surface of an area light,
	// y: the number of a light that asks for a shadow (its squares are at `(y - 1) * 6`),
	// or 0, z: how strong it is in the fog, w: the radius of a lamp as large as an
	// area light.
	params: vec4<f32>,
	// Of an area light. xyz: the way along it, half as long as it is, w: half its
	// height, or its radius.
	axis: vec4<f32>,
}

// Whether the shadow of the light is in one square, and not in the six of a cube.
fn is_spot(light: GpuLight) -> bool {
	return abs(light.color.w - KIND_SPOT) < 0.5;
}

// How far the light reaches: 1 near it, 0 from its range on.
fn window_of(light: GpuLight, distance: f32) -> f32 {
	let near = clamp(1.0 - pow(distance / max(light.position.w, 1e-3), 4.0), 0.0, 1.0);
	return near * near;
}

// What the color of a light is multiplied by to get the light on a surface that looks to
// it, from `to_light`, a direction, and `distance`. An area light is a lamp in its middle
// here, as strong as it is seen from there: right from far away, and good enough for the
// air and for walls that are lit by walls.
fn lamp_strength(light: GpuLight, to_light: vec3<f32>, distance: f32) -> f32 {
	let window = window_of(light, distance);
	if (light.color.w > KIND_SPOT + 0.5) {
		var facing = dot(-to_light, light.direction.xyz);
		if (light.color.w > KIND_TUBE - 0.5) {
			let along = dot(to_light, normalize(light.axis.xyz));
			facing = sqrt(max(1.0 - along * along, 0.0));
		} else if (light.direction.w > 0.5) {
			facing = abs(facing);
		}
		let size = light.params.w;
		return window * max(facing, 0.0) * light.params.x / (distance * distance + size * size);
	}
	// A lamp has a size: nothing is nearer to it than a centimeter.
	var strength = window / max(distance * distance, 1e-4);
	if (light.color.w > 0.5) {
		// Full inside the inner cone, nothing outside the outer.
		let cosine = dot(-to_light, light.direction.xyz);
		let cone = clamp((cosine - light.direction.w) / max(light.params.x - light.direction.w, 1e-4), 0.0, 1.0);
		strength *= cone * cone;
	}
	return strength;
}

struct Lights {
	// rgb: the ambient light that does not come from the environment.
	ambient: vec4<f32>,
	// x: directional lights, y: point, spot and area lights (the storage buffer), z: the
	// area lights among them.
	counts: vec4<u32>,
	directional: array<DirectionalLight, 4>,
}

// The grid the lights are sorted into (twins of `prepare/cluster.rs`).
const GRID_X: u32 = 16u;
const GRID_Y: u32 = 9u;
const GRID_Z: u32 = 24u;

// A square of a shadow map: one view of a light.
struct ShadowTile {
	// World space (relative to the camera) to the clip space of the square.
	view_proj: mat4x4<f32>,
	// The corner of the square in the map and its size, in 0..1.
	rect: vec4<f32>,
	// A cascade of the sun: x the depth of the view where it ends, y the size
	// of a texel, z half the side, w the length of the depth, in world units.
	// A point or a spot light: x the near plane, y the size of a texel at a
	// distance of 1, z how far a surface is moved along its normal, w the radius
	// of a soft edge, in world units.
	params: vec4<f32>,
}

// The shadow of the directional light that casts one.
struct SunShadow {
	cascades: array<ShadowTile, 4>,
	// x: the number of cascades (0: no shadow), y: how far a surface is moved
	// along its normal in world units, z: the same in texels, w: the share of a
	// cascade that goes over into the next.
	params: vec4<f32>,
	// x: the filter (0 hard, 1 soft, 2 contact hardening), y: the samples,
	// z: the radius of a soft edge in world units, w: the tangent of the angle
	// of the sun.
	edge: vec4<f32>,
}

struct Scene {
	sun: SunShadow,
	// The environment. x: how strong it is in reflections, y: 0 there is none, 1
	// the picture itself, 2 made ready by `zenith.environment_light` (a level for
	// each roughness, and the harmonics), z: how strong it is on matte surfaces,
	// w: the last mip level of the picture.
	params: vec4<f32>,
	// rgb: the flat ambient light.
	ambient: vec4<f32>,
	// x: near, y: slices per unit of ln(distance), z: 1 if the grid of lights
	// is there (else every light is looked at), w: 1 if there are reflections.
	cluster: vec4<f32>,
	// x, y: the size of the texture drawn into, in pixels, z: 1 if there are
	// contact shadows.
	render: vec4<f32>,
	// The shadows of the point and spot lights. x: how many lights the squares
	// are for (0: none), y: the filter (0 hard, 1 soft, 2 contact hardening),
	// z: the samples, w: how far a surface is moved along its normal, in texels.
	light_shadows: vec4<f32>,
	// x: the radius of the point and spot lights in meters, for the contact
	// hardening of their shadows. The ambient occlusion: y its strength (0: there is
	// none), z its power. w: the levels of the picture seen through a glass (0:
	// there is none, -1: the decals are in its place).
	lamps: vec4<f32>,
}

struct Material {
	base_color: vec4<f32>,
	roughness: f32,
	metallic: f32,
	alpha_cutoff: f32,
	flags: u32,
	// rgb: the light it gives off, w: what it mirrors at a right angle if it is no
	// metal.
	emissive: vec4<f32>,
	// x: how strong the normal map is, y: how strong the occlusion.
	maps: vec4<f32>,
	// The uv of the mesh to that of the textures: two rows, xy the matrix, z the
	// offset.
	uv_u: vec4<f32>,
	uv_v: vec4<f32>,
	// The columns of that matrix, each of length 1: how it turns a normal map.
	uv_turn: vec4<f32>,
	// Textures laid on from three sides. x: how often they repeat in a meter, y: how
	// narrow the border between two sides is.
	planar: vec4<f32>,
	// The second set of textures, of the detail or of the layer. xy: how often it
	// repeats where the first does once, z: how strong its normal map is, w: how
	// far from the camera a detail is gone (0: nowhere).
	second_uv: vec4<f32>,
	// The base color of the layer. Of the detail: w how strong its color is.
	second_color: vec4<f32>,
	// Of the layer. x: the roughness, y: the metallic, z: how hard the border is.
	second_surface: vec4<f32>,
	// The depth of the height map. x: how deep black is, in sides of the picture, y:
	// the most steps, z: how far from the camera it is flat (0: nowhere).
	parallax: vec4<f32>,
	// The clear varnish. x: how strong it is, y: its roughness.
	coat: vec4<f32>,
	// xy: the way the highlight is long, in the texture (y goes down), z: how much
	// longer it is.
	stretch: vec4<f32>,
	// The fibers of a cloth. rgb: their color, w: their roughness.
	cloth: vec4<f32>,
	// Light that goes through. x: how much, y: how thick it is, z: the index of
	// refraction.
	glass: vec4<f32>,
	// rgb: how much of each color a meter of it takes, as the exponent.
	absorption: vec4<f32>,
}

// The bounced light of a pixel, in 64 bits (`zenith.bounced_light`).
struct BouncedLight {
	// The mean light a white matte surface gets there, from all sides.
	light: vec3<f32>,
	// The share it grows by when the surface leans 45 degrees to each of `sides_of`.
	lean: vec2<f32>,
	// How much of it is known: the rest is the sky.
	known: f32,
}

// Three numbers with one exponent for all (9 bits each and 5), the known part in 8
// bits and the leans in 12 each.
fn pack_bounced(b: BouncedLight) -> vec4<u32> {
	let c = clamp(b.light, vec3<f32>(0.0), vec3<f32>(65000.0));
	let most = max(max(c.r, max(c.g, c.b)), 1e-6);
	let exponent = clamp(ceil(log2(most)) + 15.0, 0.0, 31.0);
	let digits = vec3<u32>(min(round(c * exp2(15.0 - exponent) * 511.0), vec3<f32>(511.0)));
	let lean = vec2<u32>(round(clamp(b.lean * 0.25 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) * 4095.0));
	let known = u32(round(clamp(b.known, 0.0, 1.0) * 255.0));
	return vec4<u32>(
		digits.r | ((digits.b & 0x7fu) << 9u),
		digits.g | ((digits.b >> 7u) << 9u) | (u32(exponent) << 11u),
		lean.x | ((known & 0xfu) << 12u),
		lean.y | ((known >> 4u) << 12u),
	);
}

fn unpack_bounced(p: vec4<u32>) -> BouncedLight {
	let digits = vec3<u32>(p.x & 0x1ffu, p.y & 0x1ffu, (p.x >> 9u) | (((p.y >> 9u) & 3u) << 7u));
	var out: BouncedLight;
	out.light = vec3<f32>(digits) / 511.0 * exp2(f32(p.y >> 11u) - 15.0);
	out.lean = (vec2<f32>(p.zw & vec2<u32>(0xfffu)) / 4095.0 - 0.5) * 4.0;
	out.known = f32((p.z >> 12u) | ((p.w >> 12u) << 4u)) / 255.0;
	return out;
}

// Two directions that lie in a surface with the normal `n`, the same for all that ask.
// They turn quickly only near one direction in which few surfaces look.
fn sides_of(n: vec3<f32>) -> mat2x3<f32> {
	let a = normalize(cross(n, vec3<f32>(0.36, 0.48, 0.8)) + vec3<f32>(1e-5, 0.0, 0.0));
	return mat2x3<f32>(a, cross(n, a));
}
