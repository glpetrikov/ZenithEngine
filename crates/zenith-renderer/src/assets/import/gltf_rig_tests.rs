//! The arm of `tests/common/rigged.rs`, read as a model and as a rig.

use glam::{Mat4, Vec3};
use zenith_error::{ZResult, ZenithError};

use super::{
	mesh::{MeshData, ModelImport, levels, parse, rig},
	rig::{Rig, sample},
};
use crate::rigged;

fn arm(scale: f32) -> ZResult<(MeshData, Rig)> {
	let settings = ModelImport {
		scale,
		..ModelImport::for_format("glb")
	};
	let glb = rigged::arm();
	let rig = rig(&glb, &settings)?.ok_or_else(|| ZenithError::Other("the arm has a rig".into()))?;
	Ok((parse(&glb, &settings)?, rig))
}

/// The joints in the space of the model, `time` seconds into the clip.
fn joints_at(rig: &Rig, clip: &str, time: f32) -> Vec<Mat4> {
	let mut posed = rig.clone();
	for track in rig
		.clips
		.iter()
		.filter(|of| of.name == clip)
		.flat_map(|clip| &clip.tracks)
	{
		let rest = &mut posed.joints[track.joint].rest;
		rest.translation = sample(&track.translation, time, Vec3::lerp).unwrap_or(rest.translation);
		rest.rotation = sample(&track.rotation, time, |a, b, t| a.slerp(b, t)).unwrap_or(rest.rotation);
		rest.scale = sample(&track.scale, time, Vec3::lerp).unwrap_or(rest.scale);
	}
	posed.rest()
}

/// The place of each vertex of the mesh `name`, skinned the slow way.
fn skinned(data: &MeshData, rig: &Rig, joints: &[Mat4], name: &str) -> Vec<Vec3> {
	let bones: Vec<Mat4> = rig.bones.iter().map(|bone| bone.matrix(joints)).collect();
	let mut places = Vec::new();
	for mesh in data.submeshes.iter().filter(|mesh| mesh.name == name) {
		for (vertex, skin) in mesh.vertices.iter().zip(&mesh.skin) {
			places.push(
				skin.bones
					.iter()
					.zip(skin.weights)
					.map(|(bone, weight)| {
						bones[usize::from(*bone)].transform_point3(Vec3::from_array(vertex.position))
							* (f32::from(weight) / 65535.0)
					})
					.sum(),
			);
		}
	}
	places
}

fn highest(places: &[Vec3]) -> f32 {
	places.iter().map(|place| place.y).fold(f32::MIN, f32::max)
}

#[test]
fn the_vertices_stand_as_the_model_does_at_rest() -> ZResult<()> {
	let (data, rig) = arm(1.0)?;
	let [arm, hat] = data.submeshes.as_slice() else {
		return Err(ZenithError::Other(format!("two meshes, not {}", data.submeshes.len())));
	};
	assert_eq!((arm.name.as_str(), hat.name.as_str()), ("Arm", "Hat"));
	assert_eq!((data.bones, data.morphs), (3, 1));
	assert_eq!((rig.bones.len(), rig.morphs.len()), (3, 1));
	for mesh in [arm, hat] {
		assert_eq!(mesh.skin.len(), mesh.vertices.len(), "{}", mesh.name);
	}
	// In meters, though the file has centimeters, and not where the node is.
	let top = |mesh: &super::mesh::SubMesh| {
		let tops = mesh.vertices.iter().map(|vertex| vertex.position[1]);
		tops.fold(f32::MIN, f32::max)
	};
	assert!((top(arm) - 2.0).abs() < 1e-5, "{}", top(arm));
	assert!((top(hat) - 2.4).abs() < 1e-5, "{}", top(hat));
	// With the joints at rest nothing moves.
	for bone in &rig.bones {
		let matrix = bone.matrix(&rig.rest());
		assert!(matrix.abs_diff_eq(Mat4::IDENTITY, 1e-5), "{matrix}");
	}
	Ok(())
}

#[test]
fn a_joint_comes_after_its_parent_and_has_its_name() -> ZResult<()> {
	let (_, rig) = arm(1.0)?;
	let joints: Vec<(&str, Option<usize>)> = rig
		.joints
		.iter()
		.map(|joint| (joint.name.as_str(), joint.parent))
		.collect();
	assert_eq!(joints, [("Armature", None), ("Lower", Some(0)), ("Upper", Some(1))]);
	assert_eq!(rig.morphs[0].name, "Fat", "the name is in the extras of the mesh");
	Ok(())
}

#[test]
fn a_clip_bends_the_arm_and_takes_the_hat_along() -> ZResult<()> {
	for scale in [1.0, 3.0] {
		let (data, rig) = arm(scale)?;
		let joints = joints_at(&rig, "Bend", 1.0);
		let arm = skinned(&data, &rig, &joints, "Arm");
		// The upper half lies along -x at the height of the joint.
		assert!((highest(&arm) / scale - 1.25).abs() < 1e-4, "{}", highest(&arm));
		let left = arm.iter().map(|place| place.x).fold(f32::MAX, f32::min);
		assert!((left + scale).abs() < 1e-4, "{left}");
		let hat = skinned(&data, &rig, &joints, "Hat");
		let left = hat.iter().map(|place| place.x).fold(f32::MAX, f32::min);
		assert!((left / scale + 1.4).abs() < 1e-4, "{left}");
	}
	Ok(())
}

#[test]
fn a_clip_starts_at_zero() -> ZResult<()> {
	let (_, rig) = arm(1.0)?;
	let clips: Vec<(&str, f32)> = rig
		.clips
		.iter()
		.map(|clip| (clip.name.as_str(), clip.duration))
		.collect();
	assert_eq!(clips, [("Bend", 2.0), ("Walk", 1.0), ("Grow", 1.0), ("Jump", 1.0)]);
	assert_eq!(rig.clips[1].tracks[0].translation[0].0, 0.0);
	assert_eq!(rig.clips[2].morphs[0].weights, [(0.0, 0.0), (1.0, 1.0)]);
	Ok(())
}

#[test]
fn a_morph_target_is_in_the_space_of_the_vertices() -> ZResult<()> {
	let (data, _) = arm(1.0)?;
	let arm = &data.submeshes[0];
	let morph = &arm.morphs[0];
	assert_eq!((morph.target, morph.deltas.len()), (0, arm.vertices.len()));
	for (vertex, delta) in arm.vertices.iter().zip(&morph.deltas) {
		let expected = Vec3::new(vertex.position[0], 0.0, vertex.position[2]);
		assert!((delta.position - expected).length() < 1e-5, "{delta:?}");
	}
	Ok(())
}

#[test]
fn a_mesh_named_as_a_level_of_detail_is_one() -> ZResult<()> {
	let data = parse(&rigged::arm_with(true), &ModelImport::for_format("glb"))?;
	let mut levels: Vec<(&str, std::ops::Range<u8>)> = data
		.submeshes
		.iter()
		.map(|mesh| mesh.name.as_str())
		.zip(levels(&data.submeshes))
		.collect();
	levels.sort_unstable_by_key(|(name, _)| *name);
	assert_eq!(
		levels,
		[("Arm_LOD0", 0..1), ("Arm_LOD1", 1..u8::MAX), ("Hat", 0..u8::MAX)]
	);
	assert_eq!(data.morphs, 1, "the levels share their targets");
	let moved = data.submeshes.iter().flat_map(|mesh| &mesh.morphs);
	assert_eq!(moved.map(|morph| morph.target).collect::<Vec<_>>(), [0, 0]);
	Ok(())
}

#[test]
fn a_model_that_cannot_move_has_no_rig() -> ZResult<()> {
	let (_, _, cube) = crate::assets::builtin::MESHES[0];
	let settings = ModelImport::for_format("glb");
	assert_eq!(rig(cube, &settings)?, None);
	let data = parse(cube, &settings)?;
	assert_eq!((data.bones, data.morphs), (0, 0));
	assert!(data.submeshes.iter().all(|mesh| mesh.skin.is_empty()));
	Ok(())
}
