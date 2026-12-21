// zenith-shader: Zenith/common 5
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
	// x: the cosine of the inner angle of a spot light.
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

struct Scene {
	shadow_matrix: mat4x4<f32>,
	// x: the intensity of the environment, y: 1 if there is one, z: 1 if
	// there is a shadow map, w: the last mip level of the environment.
	params: vec4<f32>,
	// x: the bias, y: the size of a texel of the shadow map in 0..1.
	shadow: vec4<f32>,
	// x: near, y: slices per unit of ln(distance), z: 1 if the grid of lights
	// is there (else every light is looked at).
	cluster: vec4<f32>,
	// x, y: the size of the texture drawn into, in pixels.
	render: vec4<f32>,
}

struct Material {
	base_color: vec4<f32>,
	roughness: f32,
	metallic: f32,
	alpha_cutoff: f32,
	flags: u32,
}
