// zenith-shader: Zenith/skin 1
// Puts the vertices of a model where its bones and its morph targets are: one
// thread per vertex, once a frame for each model that moves. What draws the
// model afterwards reads the vertices written here and knows nothing of bones.
//
// Group 0: the numbers, the vertices of the model at rest, the bones each
// follows, the pose, the morph targets, the vertices that are drawn, and where
// they were the frame before (for the velocity).

struct Params {
	vertices: u32,
	bones: u32,
	// How many morph targets there are.
	targets: u32,
	// 1: nothing was written yet, so nothing has moved.
	fresh: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> source: array<u32>;
// For each vertex four numbers of bones, then their weights, 16 bits each.
@group(0) @binding(2) var<storage, read> followed: array<vec4<u32>>;
// For each bone the three rows of its matrix; after them the weights of the
// morph targets, four to a vector.
@group(0) @binding(3) var<storage, read> pose: array<vec4<f32>>;
// Where the entries of each vertex begin (and of the one after the last), then
// the entries: the target, how it moves the place and the normal.
@group(0) @binding(4) var<storage, read> morphs: array<u32>;
@group(0) @binding(5) var<storage, read_write> posed: array<u32>;
@group(0) @binding(6) var<storage, read_write> before: array<u32>;

// The words of a vertex (`Vertex` in `assets/import/mesh.rs`): 0 the place, 3
// the uv, 5 the normal, 8 the tangent and its side, 12 the color.
const STRIDE: u32 = 13u;
const ENTRY: u32 = 7u;

fn source_vector(at: u32) -> vec3<f32> {
	return bitcast<vec3<f32>>(vec3<u32>(source[at], source[at + 1u], source[at + 2u]));
}

fn morph_vector(at: u32) -> vec3<f32> {
	return bitcast<vec3<f32>>(vec3<u32>(morphs[at], morphs[at + 1u], morphs[at + 2u]));
}

fn put(at: u32, value: vec3<f32>) {
	let words = bitcast<vec3<u32>>(value);
	posed[at] = words.x;
	posed[at + 1u] = words.y;
	posed[at + 2u] = words.z;
}

// The direction of `v`, or `other` if it has none.
fn direction(v: vec3<f32>, other: vec3<f32>) -> vec3<f32> {
	let length2 = dot(v, v);
	if (length2 > 0.0) {
		return v * inverseSqrt(length2);
	}
	return other;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
	let vertex = id.x;
	if (vertex >= params.vertices) {
		return;
	}
	let at = vertex * STRIDE;
	var place = source_vector(at);
	var normal = source_vector(at + 5u);
	var tangent = source_vector(at + 8u);

	if (params.targets > 0u) {
		let entries = params.vertices + 1u;
		for (var entry = morphs[vertex]; entry < morphs[vertex + 1u]; entry++) {
			let first = entries + entry * ENTRY;
			let of_target = morphs[first];
			let weight = pose[params.bones * 3u + of_target / 4u][of_target % 4u];
			place += weight * morph_vector(first + 1u);
			normal += weight * morph_vector(first + 4u);
		}
	}

	let follows = followed[vertex];
	var row_x = vec4<f32>(0.0);
	var row_y = vec4<f32>(0.0);
	var row_z = vec4<f32>(0.0);
	for (var i = 0u; i < 4u; i++) {
		let shift = (i % 2u) * 16u;
		let weight = f32((follows[2u + i / 2u] >> shift) & 0xffffu) / 65535.0;
		if (weight > 0.0) {
			let bone = ((follows[i / 2u] >> shift) & 0xffffu) * 3u;
			row_x += weight * pose[bone];
			row_y += weight * pose[bone + 1u];
			row_z += weight * pose[bone + 2u];
		}
	}
	let stood = vec4<f32>(place, 1.0);
	let now = vec3<f32>(dot(row_x, stood), dot(row_y, stood), dot(row_z, stood));
	// Normals go by the inverse of the transpose; its length does not matter,
	// its side does.
	let turned_x = cross(row_y.xyz, row_z.xyz);
	let turned_y = cross(row_z.xyz, row_x.xyz);
	let turned_z = cross(row_x.xyz, row_y.xyz);
	let side = select(1.0, -1.0, dot(row_x.xyz, turned_x) < 0.0);
	let faces = side * vec3<f32>(dot(turned_x, normal), dot(turned_y, normal), dot(turned_z, normal));
	let along = vec3<f32>(dot(row_x.xyz, tangent), dot(row_y.xyz, tangent), dot(row_z.xyz, tangent));

	let placed = bitcast<vec3<u32>>(now);
	let was = select(vec3<u32>(posed[at], posed[at + 1u], posed[at + 2u]), placed, params.fresh == 1u);
	before[vertex * 3u] = was.x;
	before[vertex * 3u + 1u] = was.y;
	before[vertex * 3u + 2u] = was.z;

	put(at, now);
	posed[at + 3u] = source[at + 3u];
	posed[at + 4u] = source[at + 4u];
	put(at + 5u, direction(faces, normal));
	put(at + 8u, direction(along, tangent));
	posed[at + 11u] = source[at + 11u];
	posed[at + 12u] = source[at + 12u];
}
