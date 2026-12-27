//! Values along a clip, things on joints, and many bodies at once.

use bevy_ecs::hierarchy::ChildOf;
use glam::Vec4;

use super::*;

fn track(text: &str) -> ZResult<UserTrack> {
	serde_json::from_str(text).map_err(|error| ZenithError::Json(error.to_string()))
}

fn with_tracks(clip: &str, tracks: &[&str]) -> ZResult<Animator> {
	Ok(Animator {
		tracks: tracks.iter().map(|text| track(text)).collect::<ZResult<_>>()?,
		..Animator::new(clip)
	})
}

fn heard(stage: &Stage) -> Vec<(String, bool)> {
	let events = stage.world.resource::<AnimationEvents>();
	events.0.iter().map(|event| (event.name.clone(), event.on)).collect()
}

#[test]
fn a_clip_has_values_of_its_own() -> ZResult<()> {
	let mut stage = Stage::person(with_tracks(
		"Walk",
		&[
			r#"{ "clip": "Walk", "name": "Dust", "keys": [[0, 0], [0.5, 1], [1, 0]] }"#,
			r#"{ "clip": "Walk", "name": "Wind", "keys": [[0, [1, 2, 3]], [0.5, [3, 2, 1]]] }"#,
			r#"{ "clip": "Walk", "name": "Trail", "keys": [[0, 0], [0.3, 1], [0.6, 0]], "step": true, "above": 0.5 }"#,
			r#"{ "clip": "Walk", "name": "Head", "rotation": true, "keys": [[0, [0, 0, 0, 1]], [1, [0, -1, 0, 0]]] }"#,
		],
	)?)?;
	let value = |stage: &Stage, name: &str| {
		let value = stage.get::<AnimatorState>()?.track(name);
		Ok::<_, ZenithError>(value.unwrap_or(Vec4::NAN))
	};
	stage.frame(0.25);
	assert!((value(&stage, "Dust")?.x - 0.5).abs() < 1e-4);
	assert!((value(&stage, "Wind")? - Vec4::new(2.0, 2.0, 2.0, 0.0)).length() < 1e-4);
	assert!(value(&stage, "Trail")?.x.abs() < 1e-6);
	let turned = Quat::from_vec4(value(&stage, "Head")?);
	assert!(
		(turned.length() - 1.0).abs() < 1e-5 && turned.to_axis_angle().1 > 0.6,
		"{turned}"
	);
	assert!(stage.get::<AnimatorState>()?.track("Nothing").is_none());

	// What it goes over is told, and what it gets back under.
	assert_eq!(heard(&stage).len(), 0);
	stage.frame(0.1);
	assert_eq!(heard(&stage), [("Trail".to_string(), true)]);
	assert!((value(&stage, "Trail")?.x - 1.0).abs() < 1e-6);
	stage.frame(0.1);
	assert_eq!(heard(&stage).len(), 0);
	stage.frame(0.2);
	assert_eq!(heard(&stage), [("Trail".to_string(), false)]);
	// Over the end, once around.
	stage.frame(1.0);
	assert_eq!(
		heard(&stage),
		[("Trail".to_string(), true), ("Trail".to_string(), false)]
	);
	Ok(())
}

#[test]
fn values_are_mixed_as_the_poses_are() -> ZResult<()> {
	let mut animator = with_tracks(
		"Walk",
		&[
			r#"{ "clip": "Walk", "name": "Dust", "keys": [[0, 1]] }"#,
			r#"{ "clip": "Wave", "name": "Hold", "keys": [[0, 1]] }"#,
		],
	)?;
	animator.layers[0].fade = 0.4;
	animator.layers.push(Layer {
		mask: vec!["RightArm".into()],
		weight: 0.5,
		..Layer::new("Wave")
	});
	let mut stage = Stage::person(animator)?;
	stage.frame(0.1);
	let value = |stage: &Stage, name: &str| {
		let value = stage.get::<AnimatorState>()?.track(name);
		Ok::<_, ZenithError>(value.map_or(f32::NAN, |value| value.x))
	};
	assert!(
		(value(&stage, "Dust")? - 1.0).abs() < 1e-5,
		"the arm says nothing of the feet"
	);
	assert!((value(&stage, "Hold")? - 0.5).abs() < 1e-5);
	stage.animator(|animator| animator.play("Idle"));
	stage.frame(0.2);
	assert!(
		(value(&stage, "Dust")? - 0.5).abs() < 1e-3,
		"{}",
		value(&stage, "Dust")?
	);
	stage.frame(0.3);
	assert!(value(&stage, "Dust")?.abs() < 1e-5);
	Ok(())
}

#[test]
fn a_track_that_makes_no_sense_is_named() -> ZResult<()> {
	for (text, expected) in [
		(r#""keys": []"#, "no keys"),
		(r#""keys": [[0, 1], [0, 2]]"#, "one after the other"),
		(r#""keys": [[0, 1], [1, [2, 3]]]"#, "as many in each key"),
		(r#""keys": [[0, [1, 2]]], "rotation": true"#, "has 4 numbers"),
		(r#""keys": [[0, [1, 2]]], "above": 1"#, "one number"),
	] {
		let track = track(&format!(r#"{{ "clip": "Walk", "name": "A", {text} }}"#))?;
		let problem = track.problem().unwrap_or_default();
		assert!(problem.contains(expected), "{text}: {problem}");
	}
	Ok(())
}

#[test]
fn the_clip_says_when_a_hand_holds_on() -> ZResult<()> {
	let place = Vec3::new(0.35, 1.1, 0.3);
	let mut animator = with_tracks(
		"Idle",
		&[r#"{ "clip": "Idle", "name": "Grip", "keys": [[0, 0], [0.5, 0], [0.6, 1]] }"#],
	)?;
	animator.layers[0].looping = false;
	let mut stage = Stage::person(animator)?;
	stage.world.entity_mut(stage.entity).insert(Ik {
		goals: vec![Goal {
			joint: "LeftHand".into(),
			kind: GoalKind::Reach {
				pole: [0.0, 0.0, -1.0],
				soften: 1.0,
			},
			target: Target::Place(place.as_dvec3()),
			weight: 1.0,
			weight_track: Some("Grip".into()),
			fade: 0.0,
		}],
	});
	stage.frame(0.4);
	assert!((stage.place("LeftHand")? - place).length() > 0.2);
	stage.frame(0.4);
	near(stage.place("LeftHand")?, place);
	Ok(())
}

#[test]
fn a_thing_hangs_on_a_joint() -> ZResult<()> {
	let mut stage = Stage::person(Animator::new("Wave"))?;
	let sword = AttachTo {
		position: Vec3::X * 0.1,
		rotation: Quat::from_rotation_z(0.5),
		..AttachTo::new("RightHand")
	};
	let scale = DVec3::splat(2.0);
	let sword = stage
		.world
		.spawn((
			sword,
			ChildOf(stage.entity),
			Transform {
				scale,
				..Transform::default()
			},
		))
		.id();
	for _ in 0..5 {
		stage.frame(0.13);
		let hand = stage.joint("RightHand")?;
		let at = stage.world.get::<Transform>(sword).cloned().unwrap_or_default();
		near(at.position.as_vec3(), hand.transform_point3(Vec3::X * 0.1));
		let turn = crate::ik::turn_of(&hand) * Quat::from_rotation_z(0.5);
		assert!(at.orientation.angle_between(turn) < 1e-3);
		assert_eq!(at.scale, scale);
	}
	Ok(())
}

#[test]
fn a_hand_holds_what_is_in_the_other() -> ZResult<()> {
	let mut stage = Stage::person(Animator::new("Aim"))?;
	// Behind the hand, where the other arm gets to.
	let offset = Vec3::new(0.2, 0.0, 0.1);
	stage.world.entity_mut(stage.entity).insert(Ik {
		goals: vec![Goal {
			joint: "LeftHand".into(),
			kind: GoalKind::Reach {
				pole: [0.0, -1.0, 0.0],
				soften: 1.0,
			},
			target: Target::Joint {
				joint: "RightHand".into(),
				offset,
			},
			weight: 1.0,
			weight_track: None,
			fade: 0.0,
		}],
	});
	for _ in 0..3 {
		stage.frame(0.1);
		let right = stage.joint("RightHand")?;
		near(stage.place("LeftHand")?, right.transform_point3(offset));
	}
	Ok(())
}

#[test]
fn many_bodies_on_all_threads_are_as_one_alone() -> ZResult<()> {
	const COUNT: usize = 200;
	let clips = ["Walk", "Run", "Wave", "WalkLeft"];
	let animator = |at: usize| Animator {
		speed: ((at % 7) as f32).mul_add(0.1, 1.0),
		root_motion: at.is_multiple_of(2),
		..Animator::new(clips[at % clips.len()])
	};
	let mut stage = Stage::person(animator(0))?;
	let model = Model {
		mesh: PERSON,
		material: PERSON,
	};
	let others: Vec<Entity> = (0..COUNT)
		.map(|at| {
			let body = (model.clone(), animator(at), Transform::default(), Footing::default());
			stage.world.spawn(body).id()
		})
		.collect();
	stage.world.insert_resource(Ground::new(|ray| {
		Some(GroundHit {
			position: DVec3::new(ray.from.x, 0.0, ray.from.z),
			normal: Vec3::Y,
		})
	}));
	(0..30).for_each(|_| stage.frame(0.033));
	for at in [0, 1, 6, 57, 199] {
		let mut alone = Stage::person(animator(at))?;
		alone.world.insert_resource(stage.world.resource::<Ground>().clone());
		alone.world.entity_mut(alone.entity).insert(Footing::default());
		(0..30).for_each(|_| alone.frame(0.033));
		let of = |world: &World, entity: Entity| world.get::<Skeleton>(entity).map(|of| of.joints().to_vec());
		let one = of(&alone.world, alone.entity);
		assert!(one.as_ref().is_some_and(|joints| !joints.is_empty()));
		assert_eq!(of(&stage.world, others[at]), one, "the body {at}");
	}
	Ok(())
}
