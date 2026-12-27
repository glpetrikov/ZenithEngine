//! Assets built into the engine: the primitive meshes and the default
//! material. They have fixed ids and never touch the project.

use zenith_error::{ZResult, ZenithError};

use super::{
	AssetId,
	import::mesh::{self, MeshData, ModelImport},
	json::MaterialData,
};

pub const CUBE: AssetId = AssetId::from_bytes([
	0x6c, 0x58, 0x58, 0xfc, 0xf0, 0x90, 0x48, 0x11, 0xab, 0xb2, 0xca, 0xda, 0x61, 0x68, 0xed, 0xc6,
]);
pub const SPHERE: AssetId = AssetId::from_bytes([
	0x89, 0x34, 0xf7, 0xdd, 0x77, 0x3f, 0x49, 0x3b, 0xba, 0xe9, 0x65, 0xd1, 0xdc, 0x4b, 0xd0, 0x84,
]);
pub const ICOSPHERE: AssetId = AssetId::from_bytes([
	0x79, 0xea, 0x3a, 0xbf, 0xd3, 0x4b, 0x42, 0xbd, 0xb6, 0x5a, 0x5c, 0xf4, 0xaf, 0xf8, 0xa8, 0x89,
]);
pub const CAPSULE: AssetId = AssetId::from_bytes([
	0xe6, 0x2a, 0xb6, 0x9d, 0x90, 0xb5, 0x44, 0x2d, 0x9d, 0xee, 0x7a, 0x96, 0x90, 0xeb, 0x09, 0xc0,
]);
pub const CYLINDER: AssetId = AssetId::from_bytes([
	0xab, 0x72, 0xfd, 0x40, 0x64, 0xd4, 0x42, 0xf3, 0x92, 0x0f, 0x81, 0xe1, 0xfc, 0xf9, 0x2a, 0x37,
]);
pub const CONE: AssetId = AssetId::from_bytes([
	0xcc, 0xd5, 0x35, 0x80, 0x94, 0x04, 0x48, 0xa9, 0x99, 0xca, 0x0c, 0xf9, 0x16, 0x10, 0x3a, 0xd4,
]);
pub const PLANE: AssetId = AssetId::from_bytes([
	0x11, 0xe1, 0x77, 0xd3, 0xbc, 0x34, 0x4c, 0xe3, 0x95, 0xd6, 0x19, 0x19, 0x8a, 0x84, 0x06, 0xd8,
]);
pub const MATERIAL: AssetId = AssetId::from_bytes([
	0x5e, 0x9c, 0x77, 0x52, 0x89, 0x97, 0x4e, 0xcd, 0xbb, 0x5d, 0x8f, 0x38, 0x1f, 0x79, 0xe0, 0xae,
]);
/// Not a material: it stands for those the file of a model has for its parts.
pub const OWN_MATERIALS: AssetId = AssetId::from_bytes([
	0x8d, 0x2b, 0x14, 0xc6, 0x57, 0x0e, 0x4f, 0x39, 0xa1, 0x7c, 0x63, 0xe8, 0x92, 0x4d, 0xf0, 0x15,
]);
/// Every built-in mesh: its id, its name in menus and its glb bytes.
pub const MESHES: [(AssetId, &str, &[u8]); 7] = [
	(CUBE, "Cube", include_bytes!("../../assets/primitives/cube.glb")),
	(SPHERE, "Sphere", include_bytes!("../../assets/primitives/sphere.glb")),
	(
		ICOSPHERE,
		"Icosphere",
		include_bytes!("../../assets/primitives/icosphere.glb"),
	),
	(
		CAPSULE,
		"Capsule",
		include_bytes!("../../assets/primitives/capsule.glb"),
	),
	(
		CYLINDER,
		"Cylinder",
		include_bytes!("../../assets/primitives/cylinder.glb"),
	),
	(CONE, "Cone", include_bytes!("../../assets/primitives/cone.glb")),
	(PLANE, "Plane", include_bytes!("../../assets/primitives/plane.glb")),
];

/// The built-in mesh `id`, or `None` if `id` is not one.
pub fn mesh(id: AssetId) -> Option<ZResult<MeshData>> {
	let (_, name, bytes) = MESHES.iter().find(|(mesh, ..)| *mesh == id)?;
	let settings = ModelImport {
		source_format: "glb".into(),
		// Blender primitives are 2 m across, the engine ones are 1 m.
		scale: 0.5,
		..ModelImport::default()
	};
	Some(mesh::parse(bytes, &settings).map_err(|e| ZenithError::InvalidAsset(format!("built-in {name}: {e}"))))
}

/// The default material: light gray.
pub fn material(id: AssetId) -> Option<MaterialData> {
	(id == MATERIAL).then(|| MaterialData {
		base_color: [0.8, 0.8, 0.8, 1.0],
		..MaterialData::new(MATERIAL)
	})
}
