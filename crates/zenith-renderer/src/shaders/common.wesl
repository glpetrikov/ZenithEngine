// zenith-shader: Zenith/common 16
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
	// pattern that repeats in them lies still in the world.
	origin: vec4<f32>,
}

struct DirectionalLight {
	// The way the light travels.
	direction: vec4<f32>,
	// Color times illuminance; w is 1 for the light that casts the shadow.
	color: vec4<f32>,
}

// A point or a spot light, in the storage buffer.
struct GpuLight {
	// Relative to the camera; w is the range.
	position: vec4<f32>,
	// Color times intensity; w is 0 for a point light, 1 for a spot light.
	color: vec4<f32>,
	// The way a spot light shines; w is the cosine of its outer angle.
	direction: vec4<f32>,
	// x: the cosine of the inner angle of a spot light, y: the number of a light
	// that asks for a shadow (its squares are at `(y - 1) * 6`), or 0.
	params: vec4<f32>,
}

struct Lights {
	// rgb: the ambient light that does not come from the environment.
	ambient: vec4<f32>,
	// x: directional lights, y: point and spot lights (the storage buffer).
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
	// is there (else every light is looked at).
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
	// there is none).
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
