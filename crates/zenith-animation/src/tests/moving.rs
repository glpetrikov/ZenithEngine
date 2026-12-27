//! Walking, turning and standing on a ground that is not flat.

use std::f32::consts::FRAC_1_SQRT_2;

use super::*;
use crate::person::{ANKLE, HIPS};

fn line() -> Motion {
	let point = |at, clip: &str| LinePoint { at, clip: clip.into() };
	Motion::Line(Line {
		parameter: "Speed".into(),
		points: vec![point(0.0, "Idle"), point(1.5, "Walk"), point(4.0, "Run")],
		smooth: 0.0,
	})
}

fn plane() -> Motion {
	let point = |x, z, clip: &str| PlanePoint {
		at: [x, z],
		clip: clip.into(),
	};
	Motion::Plane(Plane {
		parameters: ["MoveX".into(), "MoveZ".into()],
		points: vec![
			point(0.0, 0.0, "Idle"),
			point(0.0, 1.5, "Walk"),
			point(0.0, 4.0, "Run"),
			point(0.0, -1.2, "WalkBack"),
			point(1.2, 0.0, "WalkLeft"),
			point(-1.2, 0.0, "WalkRight"),
		],
		smooth: 0.1,
		directional: true,
	})
}

fn mover(motion: Motion) -> Animator {
	Animator {
		root_motion: true,
		layers: vec![Layer {
			motion: Some(motion),
			match_speed: Some("Speed".into()),
			..Layer::default()
		}],
		..Animator::default()
	}
}

/// A joint in the world.
fn in_world(stage: &Stage, joint: &str) -> ZResult<DVec3> {
	let place = stage.get::<Transform>()?;
	Ok(place.position + (place.orientation * stage.place(joint)?).as_dvec3())
}

/// How fast the feet go over the ground while they are on it, in meters a
/// second. A foot that comes or leaves is low too: one in five of the times a
/// foot is near the ground may be faster.
fn slides(stage: &mut Stage, frames: usize) -> ZResult<f64> {
	let feet = ["LeftFoot", "RightFoot"];
	let mut before: Option<[DVec3; 2]> = None;
	let mut speeds = Vec::new();
	for _ in 0..frames {
		stage.frame(0.01);
		let now = [in_world(stage, feet[0])?, in_world(stage, feet[1])?];
		if let Some(before) = before {
			for (now, before) in now.iter().zip(before) {
				if now.y.max(before.y) < f64::from(ANKLE) + 0.015 {
					let way = *now - before;
					speeds.push(way.x.hypot(way.z) * 100.0);
				}
			}
		}
		before = Some(now);
	}
	speeds.sort_by(f64::total_cmp);
	assert!(
		speeds.len() * 3 > frames,
		"the feet are on the ground: {}",
		speeds.len()
	);
	Ok(speeds[speeds.len() * 4 / 5])
}

#[test]
fn the_steps_of_the_clips_are_found() -> ZResult<()> {
	let rig = crate::person::rig();
	let skeleton = crate::ozz::Skeleton::new(&rig.joints)?;
	let feet = ["LeftFoot", "RightFoot"].map(crate::person::number);
	let steps = |name: &str, variant| {
		let clip = rig.clips.iter().find(|clip| clip.name == name);
		let clip = clip.ok_or_else(|| ZenithError::Other(name.into()))?;
		let baked = crate::clip::Baked::new(&rig, &rig, clip, variant, None, &Tolerance::default())?;
		Ok::<_, ZenithError>(baked.steps(&skeleton, &rig.root, feet))
	};
	for variant in [crate::clip::Variant::InPlace, crate::clip::Variant::Plain] {
		for (name, left, right) in [
			("Walk", 0.0, 0.5),
			("Run", 0.3, 0.0),
			("WalkBack", 0.275, 0.825),
			("WalkLeft", 0.0, 0.45),
		] {
			let found = steps(name, variant)?;
			let duration = if name == "Walk" { 1.0 } else { 0.9 };
			let near = |a: f32, b: f32| (a - b).abs() < 0.03 || (a - b).abs() > duration - 0.35 - 0.03;
			assert_eq!(found.len(), 2, "{name} {variant:?}");
			assert!(
				near(found[0], left) && near(found[1], right),
				"{name} {variant:?}: {found:?}"
			);
		}
		assert!(steps("Idle", variant)?.is_empty(), "it does not step");
	}
	Ok(())
}

#[test]
fn between_a_walk_and_a_run_the_feet_do_not_slide() -> ZResult<()> {
	let mut animator = mover(line());
	animator.set("Speed", 2.75);
	let mut stage = Stage::person(animator)?;
	stage.frame(0.01);
	let start = stage.position()?;
	let slide = slides(&mut stage, 200)?;
	assert!(slide < 0.7, "{slide} m/s of 2.75");
	let speed = (stage.position()? - start).length() / 2.0;
	assert!((speed - 2.75).abs() < 0.03, "{speed}");

	// The same with steps that do not fit: this is what the search is for.
	let mut wrong = mover(line());
	if let Some(Motion::Line(line)) = &mut wrong.layers[0].motion {
		line.points[1].clip.steps = vec![0.0, 0.5];
		line.points[2].clip.steps = vec![0.0, 0.3];
	}
	wrong.set("Speed", 2.75);
	let slide = slides(&mut Stage::person(wrong)?, 200)?;
	assert!(slide > 1.5, "{slide}");
	Ok(())
}

#[test]
fn it_walks_between_two_directions_as_fast_as_it_should() -> ZResult<()> {
	let mut animator = mover(plane());
	for (name, value) in [
		("MoveX", 1.3 * FRAC_1_SQRT_2),
		("MoveZ", 1.3 * FRAC_1_SQRT_2),
		("Speed", 1.3),
	] {
		animator.set(name, value);
	}
	let mut stage = Stage::person(animator)?;
	stage.frame(0.01);
	let start = stage.position()?;
	let slide = slides(&mut stage, 200)?;
	let way = (stage.position()? - start) / 2.0;
	assert!((way.length() - 1.3).abs() < 0.05, "{way}");
	let side = way.x.atan2(way.z).to_degrees();
	assert!((side - 45.0).abs() < 8.0, "{side} degrees to the left");
	assert!(slide < 0.45, "{slide} m/s of 1.3");
	Ok(())
}

#[test]
fn a_body_goes_where_it_is_wanted() -> ZResult<()> {
	let mut stage = Stage::person(mover(plane()))?;
	stage.world.entity_mut(stage.entity).insert(Locomotion::default());
	let want = |stage: &mut Stage, velocity: Vec3, facing: Option<Vec3>| {
		if let Some(mut body) = stage.world.get_mut::<Locomotion>(stage.entity) {
			body.velocity = velocity;
			body.facing = facing;
		}
	};
	let mut fastest = 0.0_f64;
	let mut go = |stage: &mut Stage, frames: usize| -> ZResult<DVec3> {
		let start = stage.position()?;
		for _ in 0..frames {
			let before = in_world(stage, "Head")?;
			stage.frame(0.02);
			fastest = fastest.max((in_world(stage, "Head")? - before).length() / 0.02);
		}
		Ok((stage.position()? - start) / (frames as f64 * 0.02))
	};
	// Forward along +x: it turns there.
	want(&mut stage, Vec3::X * 1.5, None);
	go(&mut stage, 60)?;
	let way = go(&mut stage, 50)?;
	assert!((way - DVec3::X * 1.5).length() < 0.1, "{way}");
	// Now to -z with its face to +x: that is its right.
	want(&mut stage, Vec3::NEG_Z * -1.2, Some(Vec3::X));
	go(&mut stage, 60)?;
	assert!(stage.get::<Animator>()?.get(parameter::MOVE_X) < -1.0);
	let way = go(&mut stage, 90)?;
	assert!((way - DVec3::Z * 1.2).length() < 0.12, "{way}");
	// And it stops.
	want(&mut stage, Vec3::ZERO, None);
	go(&mut stage, 40)?;
	let way = go(&mut stage, 20)?;
	assert!(way.length() < 1e-3, "{way}");
	assert!(fastest < 2.6, "{fastest} m/s: something jumped");
	Ok(())
}

#[test]
fn a_velocity_can_move_the_body_too() -> ZResult<()> {
	let mut stage = Stage::person(mover(line()))?;
	stage.world.entity_mut(stage.entity).insert(Locomotion {
		velocity: Vec3::Z * 2.0,
		drive: Drive::Velocity,
		acceleration: 1000.0,
		..Locomotion::default()
	});
	stage.frame(0.01);
	let start = stage.position()?;
	let slide = slides(&mut stage, 200)?;
	let way = stage.position()? - start;
	assert!((way.z - 4.0).abs() < 1e-3, "exactly there: {way}");
	assert!(slide < 0.6, "and the clips fit: {slide}");
	Ok(())
}

#[test]
fn a_turn_on_the_spot_goes_as_far_as_it_has_to() -> ZResult<()> {
	for angle in [70.0, 90.0, 120.0] {
		let mut animator = mover("Idle".into());
		animator.layers[0] = Layer {
			looping: false,
			match_turn: Some("Turn".into()),
			..Layer::new("TurnLeft")
		};
		let mut stage = Stage::person(animator)?;
		stage.world.entity_mut(stage.entity).insert(Locomotion {
			facing: Some(Quat::from_rotation_y(f32::to_radians(angle)) * Vec3::Z),
			..Locomotion::default()
		});
		(0..100).for_each(|_| stage.frame(0.01));
		assert!(stage.get::<AnimatorState>()?.is_finished(0));
		let forward = stage.get::<Transform>()?.orientation * Vec3::Z;
		let turned = forward.x.atan2(forward.z).to_degrees();
		assert!((turned - angle).abs() < 0.5, "{turned}, not {angle}");
		assert!(stage.position()?.length() < 1e-3, "on the spot");
	}
	Ok(())
}

#[test]
fn a_walk_goes_over_into_a_run_with_the_same_foot() -> ZResult<()> {
	let mut animator = mover("Walk".into());
	animator.layers[0] = Layer {
		in_step: true,
		fade: 0.3,
		..Layer::new("Walk")
	};
	let mut stage = Stage::person(animator)?;
	// The left foot has just come down.
	stage.frame(1.05);
	stage.animator(|animator| animator.play("Run"));
	stage.frame(0.0);
	let time = stage.get::<AnimatorState>()?.time(0).unwrap_or(f32::NAN);
	// It does at 0.3 s of the run.
	assert!((time - 0.33).abs() < 0.02, "{time}");
	let slide = slides(&mut stage, 30)?;
	assert!(slide < 1.0, "{slide}");
	Ok(())
}

// The ground.

fn on(ground: impl Fn(f64, f64) -> (f64, Vec3) + Send + Sync + 'static) -> Ground {
	Ground::new(move |ray| {
		let (height, normal) = ground(ray.from.x, ray.from.z);
		(height <= ray.from.y && height >= ray.from.y - ray.reach).then(|| GroundHit {
			position: DVec3::new(ray.from.x, height, ray.from.z),
			normal,
		})
	})
}

#[test]
fn a_foot_on_a_stone_bends_the_knee() -> ZResult<()> {
	for (left, hips) in [(0.2, 0.0), (-0.2, -0.2)] {
		let mut stage = Stage::person(Animator::new("Idle"))?;
		stage
			.world
			.insert_resource(on(move |x, _| (if x > 0.0 { left } else { 0.0 }, Vec3::Y)));
		stage.world.entity_mut(stage.entity).insert(Footing::default());
		stage.frame(0.01);
		let height = |joint: &str| Ok::<_, ZenithError>(f64::from(stage.place(joint)?.y));
		assert!(
			(height("LeftFoot")? - left - f64::from(ANKLE)).abs() < 0.01,
			"{}",
			height("LeftFoot")?
		);
		assert!(
			(height("RightFoot")? - f64::from(ANKLE)).abs() < 0.01,
			"{}",
			height("RightFoot")?
		);
		assert!(
			(height("Hips")? - hips - f64::from(HIPS)).abs() < 0.01,
			"{}",
			height("Hips")?
		);
		// Both feet lie flat.
		for foot in ["LeftFoot", "RightFoot"] {
			let up = crate::ik::turn_of(&stage.joint(foot)?) * Vec3::Y;
			assert!(up.y > 0.9999, "{foot}: {up}");
		}
		// The knee of the leg that is bent points forward.
		let bent = if left > 0.0 { "Left" } else { "Right" };
		let knee = stage.place(&format!("{bent}Leg"))?.z;
		assert!(knee > 0.15, "{knee}");
	}
	Ok(())
}

#[test]
fn a_foot_lies_on_a_slope() -> ZResult<()> {
	let slope = 0.3_f32;
	let mut stage = Stage::person(Animator::new("Idle"))?;
	let normal = Vec3::new(0.0, 1.0, -slope).normalize();
	stage
		.world
		.insert_resource(on(move |_, z| (z * f64::from(slope), normal)));
	stage.world.entity_mut(stage.entity).insert(Footing::default());
	stage.frame(0.01);
	for foot in ["LeftFoot", "RightFoot"] {
		let joint = stage.joint(foot)?;
		let up = crate::ik::turn_of(&joint) * Vec3::Y;
		assert!(up.angle_between(normal).to_degrees() < 0.5, "{foot}: {up}");
		// The sole is on the slope: its plane goes under the ankle as far as
		// under a foot on a floor.
		let off = normal.dot(joint.w_axis.truncate()) - ANKLE;
		assert!(off.abs() < 0.01, "{foot}: {off}");
	}
	Ok(())
}

/// Steps of 0.15 m up, 0.35 m deep, along +z.
fn stairs(z: f64) -> f64 {
	((z / 0.35).floor() * 0.15).max(0.0)
}

/// Walks on the stairs for five seconds from `z`, facing `to`. Returns where it
/// is then.
fn on_stairs(z: f64, to: Vec3) -> ZResult<DVec3> {
	let mut stage = Stage::person(mover(line()))?;
	stage.world.insert_resource(on(|_, z| (stairs(z), Vec3::Y)));
	stage.world.entity_mut(stage.entity).insert((
		Footing::default(),
		Locomotion {
			velocity: to * 1.2,
			follow_ground: 0.5,
			..Locomotion::default()
		},
	));
	if let Some(mut place) = stage.world.get_mut::<Transform>(stage.entity) {
		place.position = DVec3::new(0.0, stairs(z), z);
		place.orientation = Quat::from_rotation_y(to.x.atan2(to.z));
	}
	stage.frame(0.02);
	let mut before: Option<[DVec3; 3]> = None;
	let mut stood = 0;
	for frame in 0..250 {
		stage.frame(0.02);
		let now = [
			in_world(&stage, "LeftFoot")?,
			in_world(&stage, "RightFoot")?,
			in_world(&stage, "Head")?,
		];
		if let Some(before) = before {
			// A foot swings three times as fast as the body goes, and up a
			// step.
			for ((now, before), most) in now.iter().zip(before).zip([6.0, 6.0, 2.5]) {
				let speed = (*now - before).length() / 0.02;
				assert!(speed < most, "{speed} m/s in frame {frame}: a jump");
			}
			for (foot, before) in now.iter().zip(before).take(2) {
				// The toes are 0.13 m in front of the ankle: with them on a
				// step the foot is on it.
				let ground = stairs(foot.z).max(stairs(0.13f64.mul_add(f64::from(to.z), foot.z)));
				let over = foot.y - ground - f64::from(ANKLE);
				assert!(over > -0.05, "a foot is {over} in the stairs in frame {frame}");
				// A foot that stands is on a step, not in the air.
				if (*foot - before).length() < 0.002 {
					stood += 1;
					assert!(over < 0.05, "a foot stands {over} in the air in frame {frame}");
				}
			}
		}
		before = Some(now);
	}
	assert!(stood > 60, "the feet stand still in {stood} frames");
	stage.position()
}

#[test]
fn a_body_climbs_stairs() -> ZResult<()> {
	let place = on_stairs(-1.0, Vec3::Z)?;
	assert!(place.y > 1.2, "it is up: {place}");
	Ok(())
}

#[test]
fn a_body_goes_down_stairs() -> ZResult<()> {
	let place = on_stairs(5.0, Vec3::NEG_Z)?;
	assert!(place.y < 0.2, "it is down: {place}");
	Ok(())
}

#[test]
fn a_foot_that_stands_is_held_when_the_clip_slides() -> ZResult<()> {
	// The entity is pushed aside while the clip stands.
	let pushed = |lock: f32| {
		let mut stage = Stage::person(Animator::new("Idle"))?;
		stage.world.insert_resource(on(|_, _| (0.0, Vec3::Y)));
		stage.world.entity_mut(stage.entity).insert(Footing {
			lock,
			..Footing::default()
		});
		(0..2).for_each(|_| stage.frame(0.02));
		let start = in_world(&stage, "LeftFoot")?;
		for _ in 0..8 {
			if let Some(mut place) = stage.world.get_mut::<Transform>(stage.entity) {
				place.position.x += 0.01;
			}
			stage.frame(0.02);
		}
		Ok::<_, ZenithError>((in_world(&stage, "LeftFoot")? - start).length())
	};
	assert!(pushed(0.12)? < 3e-3, "{}", pushed(0.12)?);
	assert!((pushed(0.0)? - 0.08).abs() < 1e-3);
	Ok(())
}

#[test]
fn without_a_ground_the_feet_are_as_in_the_clip() -> ZResult<()> {
	let mut stage = Stage::person(Animator::new("Walk"))?;
	let mut other = Stage::person(Animator::new("Walk"))?;
	stage.world.entity_mut(stage.entity).insert(Footing::default());
	for _ in 0..20 {
		stage.frame(0.03);
		other.frame(0.03);
		near(stage.place("LeftFoot")?, other.place("LeftFoot")?);
	}
	Ok(())
}
