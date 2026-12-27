//! The legs do one thing and the rest of the body another.

use super::*;

/// Walks, with `clip` on the upper body.
fn walking(clip: &str, mask: MaskJoint) -> Animator {
	let mut animator = Animator::new("Walk");
	animator.root_motion = true;
	animator.layers.push(Layer {
		mask: vec![mask],
		..Layer::new(clip)
	});
	animator
}

/// How far `joint` is turned from how it is at rest, in the space of the model.
fn turned(stage: &Stage, joint: &str) -> ZResult<Quat> {
	Ok(crate::ik::turn_of(&stage.joint(joint)?))
}

/// The turn about the vertical, in degrees.
fn yaw(turn: Quat) -> f32 {
	let forward = turn * Vec3::Z;
	forward.x.atan2(forward.z).to_degrees()
}

#[test]
fn the_legs_walk_while_an_arm_waves() -> ZResult<()> {
	let mut walk = Animator::new("Walk");
	walk.root_motion = true;
	let mut alone = Stage::person(walk)?;
	let mut both = Stage::person(walking("Wave", MaskJoint::soft("Spine", 4)))?;
	for _ in 0..70 {
		alone.frame(0.02);
		both.frame(0.02);
		for joint in ["Hips", "LeftFoot", "RightFoot", "RightToeBase"] {
			near(both.place(joint)?, alone.place(joint)?);
		}
		assert!(both.place("RightHand")?.y > 1.5, "{}", both.place("RightHand")?);
		assert!(alone.place("RightHand")?.y < 1.1);
	}
	// Both have gone the same way: the arm does not hold the body back.
	let (a, b) = (alone.position()?, both.position()?);
	assert!((a - b).length() < 1e-4 && a.z > 2.0, "{a} {b}");
	Ok(())
}

/// The turn of each joint of the spine against the one under it, in degrees,
/// while the hips turn under a chest that stands.
fn twist(over: u8) -> ZResult<Vec<f32>> {
	let mut animator = Animator::new("TurnLeft");
	animator.layers[0].looping = false;
	animator.layers.push(Layer {
		mask: vec![MaskJoint::soft("Spine", over)],
		model_space: true,
		..Layer::new("Idle")
	});
	let mut stage = Stage::person(animator)?;
	stage.frame(2.0);
	assert!((yaw(turned(&stage, "Hips")?) - 90.0).abs() < 1.0);
	assert!(yaw(turned(&stage, "Head")?).abs() < 1.0, "the head stays");
	["Hips", "Spine", "Spine1", "Spine2", "Neck"]
		.windows(2)
		.map(|pair| Ok(yaw(turned(&stage, pair[0])?.inverse() * turned(&stage, pair[1])?).abs()))
		.collect()
}

#[test]
fn a_soft_border_shares_the_twist_among_the_joints() -> ZResult<()> {
	let hard = twist(1)?;
	assert!(hard[0] > 85.0, "all of it in one joint: {hard:?}");
	let soft = twist(4)?;
	assert!(soft.iter().all(|turn| (15.0..32.0).contains(turn)), "{soft:?}");
	Ok(())
}

#[test]
fn the_upper_layer_comes_and_goes_without_a_jump() -> ZResult<()> {
	let mut animator = walking("Wave", MaskJoint::soft("Spine", 4));
	animator.layers[1].weight = 0.0;
	animator.layers[1].weight_fade = 0.3;
	let mut stage = Stage::person(animator)?;
	let mut before = stage.place("RightHand")?;
	let mut fastest = 0.0_f32;
	for frame in 0..120 {
		if frame == 20 {
			assert!(before.y < 1.1);
			stage.animator(|animator| animator.layers[1].weight = 1.0);
		}
		if frame == 70 {
			assert!(before.y > 1.5, "{before}");
			// The other way to let go: nothing to play.
			stage.animator(|animator| {
				animator.layers[1].fade = 0.3;
				animator.layers[1].clip = String::new();
			});
		}
		stage.frame(0.01);
		let hand = stage.place("RightHand")?;
		fastest = fastest.max((hand - before).length());
		before = hand;
	}
	assert!(before.y < 1.1, "{before}");
	// From the hip over the head in 0.3 s: no frame does more than a tenth.
	assert!(fastest < 0.12, "{fastest} m in a frame");
	Ok(())
}

#[test]
fn a_chest_that_aims_does_not_swing_with_the_hips() -> ZResult<()> {
	let sway = |model_space: bool| {
		let mut animator = walking("Aim", MaskJoint::from("Spine"));
		animator.layers[1].model_space = model_space;
		let mut stage = Stage::person(animator)?;
		let mut most = 0.0_f32;
		for _ in 0..50 {
			stage.frame(0.02);
			most = most.max(yaw(turned(&stage, "Spine2")?).abs());
		}
		Ok::<f32, ZenithError>(most)
	};
	let (local, model) = (sway(false)?, sway(true)?);
	assert!(local > 5.0, "the hips swing: {local}");
	assert!(model < 0.2, "{model}");
	Ok(())
}

/// Where `joint` faces, as a turn to the left and one up, in degrees.
fn faces(stage: &Stage, joint: &str) -> ZResult<(f32, f32)> {
	let forward = turned(stage, joint)? * Vec3::Z;
	Ok((
		forward.x.atan2(forward.z).to_degrees(),
		forward.y.clamp(-1.0, 1.0).asin().to_degrees(),
	))
}

fn aiming(target: Target) -> Ik {
	Ik {
		goals: vec![Goal::aim(
			"Head",
			[
				("Spine", 1.0),
				("Spine1", 1.0),
				("Spine2", 1.0),
				("Neck", 1.0),
				("Head", 2.0),
			],
			target,
		)],
	}
}

#[test]
fn the_body_turns_to_a_target_while_the_legs_walk_on() -> ZResult<()> {
	let mut animator = Animator::new("Walk");
	animator.root_motion = true;
	let mut alone = Stage::person(animator.clone())?;
	let mut stage = Stage::person(animator)?;
	stage
		.world
		.entity_mut(stage.entity)
		.insert(aiming(Target::Place(DVec3::ZERO)));
	for frame in 0..100_u16 {
		// The target goes with it, from the front left to the right side.
		let angle = f32::from(frame).mul_add(-0.02, 0.9);
		let from = stage.position()? + DVec3::Y * 1.58;
		let target = from + (Quat::from_rotation_y(angle) * Vec3::Z * 6.0 + Vec3::Y * 2.0).as_dvec3();
		if let Some(mut ik) = stage.world.get_mut::<Ik>(stage.entity) {
			ik.goals[0].target = Target::Place(target);
		}
		stage.frame(0.02);
		alone.frame(0.02);
		for joint in ["Hips", "LeftFoot", "RightFoot"] {
			near(stage.place(joint)?, alone.place(joint)?);
		}
		if frame > 40 {
			let head = stage.position()? + stage.place("Head")?.as_dvec3();
			let sight = (target - head).as_vec3().normalize();
			let off = (turned(&stage, "Head")? * Vec3::Z).angle_between(sight).to_degrees();
			// It follows a target that goes 57 degrees a second.
			assert!(off < 12.0, "{off} degrees off in frame {frame}");
		}
	}
	// It stands still: now the head faces it.
	(0..50).try_for_each(|_| {
		let step = stage.position()?;
		stage.animator(|animator| animator.playing = false);
		stage.frame(0.02);
		assert!((stage.position()? - step).length() < 1e-9);
		Ok::<(), ZenithError>(())
	})?;
	let Some(Target::Place(target)) = stage.get::<Ik>().ok().map(|ik| ik.goals[0].target.clone()) else {
		return Err(ZenithError::Other("a place".into()));
	};
	let head = stage.position()? + stage.place("Head")?.as_dvec3();
	let off = (turned(&stage, "Head")? * Vec3::Z).angle_between((target - head).as_vec3());
	assert!(off.to_degrees() < 0.5, "{} degrees", off.to_degrees());
	// The whole spine does it, not the neck alone.
	let chest = faces(&stage, "Spine2")?.0;
	let head = faces(&stage, "Head")?.0;
	assert!(chest / head > 0.35 && chest / head < 0.65, "{chest} of {head}");
	Ok(())
}

#[test]
fn a_body_turns_only_as_far_as_it_can() -> ZResult<()> {
	let mut stage = Stage::person(Animator::new("Idle"))?;
	let mut ik = aiming(Target::Place(DVec3::new(-3.0, 1.6, -3.0)));
	if let GoalKind::Aim(aim) = &mut ik.goals[0].kind {
		aim.yaw = 70.0;
	}
	stage.world.entity_mut(stage.entity).insert(ik);
	(0..100).for_each(|_| stage.frame(0.02));
	let (to_the_right, _) = faces(&stage, "Head")?;
	assert!((to_the_right + 70.0).abs() < 1.0, "{to_the_right}");
	// The target goes behind to the other side: the head does not whip around.
	if let Some(mut ik) = stage.world.get_mut::<Ik>(stage.entity) {
		ik.goals[0].target = Target::Place(DVec3::new(0.5, 1.6, -3.0));
	}
	(0..100).for_each(|_| stage.frame(0.02));
	assert!((faces(&stage, "Head")?.0 + 70.0).abs() < 1.0);
	// Now it is clearly on the left.
	if let Some(mut ik) = stage.world.get_mut::<Ik>(stage.entity) {
		ik.goals[0].target = Target::Place(DVec3::new(3.0, 1.6, 0.0));
	}
	let mut before = faces(&stage, "Head")?.0;
	for _ in 0..100 {
		stage.frame(0.02);
		let now = faces(&stage, "Head")?.0;
		assert!((now - before).abs() < 25.0, "from {before} to {now} in a frame");
		before = now;
	}
	assert!((before - 70.0).abs() < 1.0, "{before}");
	Ok(())
}

#[test]
fn a_target_that_is_gone_is_let_go_slowly() -> ZResult<()> {
	let mut stage = Stage::person(Animator::new("Idle"))?;
	stage
		.world
		.entity_mut(stage.entity)
		.insert(aiming(Target::Named("Ball".into())));
	let place = Transform {
		position: DVec3::new(4.0, 1.6, 4.0),
		..Transform::default()
	};
	let ball = stage.world.spawn((Name { name: "Ball".into() }, place)).id();
	(0..60).for_each(|_| stage.frame(0.02));
	assert!((faces(&stage, "Head")?.0 - 45.0).abs() < 1.0);
	stage.world.despawn(ball);
	stage.frame(0.02);
	assert!(faces(&stage, "Head")?.0 > 35.0, "it does not snap back");
	(0..60).for_each(|_| stage.frame(0.02));
	assert!(faces(&stage, "Head")?.0.abs() < 1.0);
	Ok(())
}

#[test]
fn an_added_layer_is_covered_by_those_above_it() -> ZResult<()> {
	let mut animator = Animator::new("Idle");
	animator.layers.push(Layer {
		additive: true,
		..Layer::new("Lean")
	});
	let mut stage = Stage::person(animator.clone())?;
	stage.frame(0.5);
	assert!(faces(&stage, "Head")?.1 < -15.0, "it leans forward");
	animator.layers.push(Layer::new("Idle"));
	let mut stage = Stage::person(animator)?;
	stage.frame(0.5);
	assert!(faces(&stage, "Head")?.1.abs() < 2.0, "{:?}", faces(&stage, "Head")?);
	Ok(())
}
