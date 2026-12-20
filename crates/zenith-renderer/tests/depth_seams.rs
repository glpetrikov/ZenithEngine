//! The depth pre-pass and the pass that shades after it must agree on the
//! depth to the last bit: a pixel the second one loses to the last digit shows
//! the background through the seam of two triangles. The picture with the
//! pre-pass is compared to the one without it, pose after pose.

// A test that cannot go on has to stop: panicking is how it fails.
#![allow(clippy::expect_used, clippy::panic)]

mod common;

use common::Scene;
use glam::{DVec3, Quat, Vec3};
use zenith_renderer::{Renderer, extract::ExtraViews, graph::GraphId};

/// The cube is turned a little, so its edges are not on the lines of the
/// pixels.
const PIVOT: DVec3 = DVec3::new(0.0, 0.5, 0.0);

/// Every pose of the grid: a turn every 15 degrees, a height from -30 to 60
/// degrees, and 6 distances from 0.6 to 5.
fn poses() -> Vec<(DVec3, Quat)> {
	let mut poses = Vec::new();
	for distance in [0.6_f64, 1.0, 1.5, 2.0, 3.0, 5.0] {
		for elevation in (-30..=60).step_by(15) {
			for turn in 0..24 {
				let yaw = (turn as f32 * 15.0).to_radians();
				let rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-(elevation as f32).to_radians());
				poses.push((PIVOT + (rotation * Vec3::Z).as_dvec3() * distance, rotation));
			}
		}
	}
	poses
}

/// The picture of every pose, drawn with or without the pre-pass.
fn pictures(with_prepass: bool) -> Option<Vec<Vec<[u8; 4]>>> {
	let mut scene = Scene::new()?;
	scene.spawn_box(PIVOT, DVec3::ONE);
	scene.look_from_above(None);
	if !with_prepass {
		let mut renderer = scene.world.world_mut().resource_mut::<Renderer>();
		let mut desc = renderer
			.graphs()
			.get(GraphId::BUILTIN)
			.expect("the built-in graph")
			.desc
			.clone();
		let prepass = desc
			.nodes
			.iter()
			.find(|node| node.pass == "zenith.depth_prepass")
			.map(|node| node.id)
			.expect("the pre-pass");
		desc.remove_node(prepass);
		renderer.set_graph(desc);
	}
	scene.render_frames(30);
	let mut pictures = Vec::new();
	for (position, rotation) in poses() {
		{
			let mut views = scene.world.world_mut().resource_mut::<ExtraViews>();
			views.0[0].position = position;
			views.0[0].rotation = rotation;
		}
		scene.render_frames(3);
		pictures.push(scene.image());
	}
	Some(pictures)
}

#[test]
fn the_picture_is_the_same_with_and_without_the_pre_pass_from_every_pose() {
	let (Some(with), Some(without)) = (pictures(true), pictures(false)) else {
		return;
	};
	let poses = poses();
	let bad: Vec<String> = with
		.iter()
		.zip(&without)
		.zip(&poses)
		.filter(|((a, b), _)| a != b)
		.map(|((a, b), (position, _))| {
			let pixels = a.iter().zip(b).filter(|(a, b)| a != b).count();
			format!("{pixels} pixels at {position:.2}")
		})
		.collect();
	assert!(
		bad.is_empty(),
		"{} poses differ: {:?}",
		bad.len(),
		&bad[..bad.len().min(8)]
	);
}
