//! A person of bones alone, and its clips, made by code: what the tests of the
//! animation move. It is no character: joints with the usual names, 1.78 m
//! high, facing +z with its arms out to the sides, its left on +x.
//!
//! The feet of the clips are put where they belong and the legs follow, so a
//! foot on the ground stands still while the hips go over it.

#![allow(
	dead_code,
	clippy::suboptimal_flops,
	clippy::cast_possible_truncation,
	clippy::cast_sign_loss
)]

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Mat4, Quat, Vec3};
use zenith_renderer::assets::import::rig::{Bone, Clip, Joint, Rig, Track, Trs};

pub const HIPS: f32 = 0.95;
const THIGH: f32 = 0.45;
const SHIN: f32 = 0.42;
/// How high the ankle is.
pub const ANKLE: f32 = 0.08;
const HIP_WIDTH: f32 = 0.1;
/// Keys a second.
const RATE: f32 = 30.0;

/// The joints: name, parent, place relative to it.
const JOINTS: [(&str, &str, [f32; 3]); 30] = [
	("Hips", "", [0.0, HIPS, 0.0]),
	("Spine", "Hips", [0.0, 0.1, 0.0]),
	("Spine1", "Spine", [0.0, 0.12, 0.0]),
	("Spine2", "Spine1", [0.0, 0.12, 0.0]),
	("Neck", "Spine2", [0.0, 0.2, 0.0]),
	("Head", "Neck", [0.0, 0.09, 0.0]),
	("LeftShoulder", "Spine2", [0.05, 0.14, 0.0]),
	("LeftArm", "LeftShoulder", [0.13, 0.0, 0.0]),
	("LeftForeArm", "LeftArm", [0.28, 0.0, 0.0]),
	("LeftHand", "LeftForeArm", [0.25, 0.0, 0.0]),
	("LeftHandIndex1", "LeftHand", [0.09, 0.0, 0.02]),
	("LeftHandIndex2", "LeftHandIndex1", [0.03, 0.0, 0.0]),
	("LeftHandThumb1", "LeftHand", [0.03, 0.0, 0.03]),
	("LeftHandThumb2", "LeftHandThumb1", [0.03, 0.0, 0.0]),
	("RightShoulder", "Spine2", [-0.05, 0.14, 0.0]),
	("RightArm", "RightShoulder", [-0.13, 0.0, 0.0]),
	("RightForeArm", "RightArm", [-0.28, 0.0, 0.0]),
	("RightHand", "RightForeArm", [-0.25, 0.0, 0.0]),
	("RightHandIndex1", "RightHand", [-0.09, 0.0, 0.02]),
	("RightHandIndex2", "RightHandIndex1", [-0.03, 0.0, 0.0]),
	("RightHandThumb1", "RightHand", [-0.03, 0.0, 0.03]),
	("RightHandThumb2", "RightHandThumb1", [-0.03, 0.0, 0.0]),
	("LeftUpLeg", "Hips", [HIP_WIDTH, 0.0, 0.0]),
	("LeftLeg", "LeftUpLeg", [0.0, -THIGH, 0.0]),
	("LeftFoot", "LeftLeg", [0.0, -SHIN, 0.0]),
	("LeftToeBase", "LeftFoot", [0.0, -0.05, 0.13]),
	("RightUpLeg", "Hips", [-HIP_WIDTH, 0.0, 0.0]),
	("RightLeg", "RightUpLeg", [0.0, -THIGH, 0.0]),
	("RightFoot", "RightLeg", [0.0, -SHIN, 0.0]),
	("RightToeBase", "RightFoot", [0.0, -0.05, 0.13]),
];

pub fn number(name: &str) -> usize {
	JOINTS.iter().position(|(joint, ..)| *joint == name).unwrap_or(0)
}

/// The skeleton with all the clips.
pub fn rig() -> Rig {
	let joints: Vec<Joint> = JOINTS
		.iter()
		.map(|(name, parent, place)| Joint {
			name: (*name).to_string(),
			parent: (!parent.is_empty()).then(|| number(parent)),
			rest: Trs {
				translation: Vec3::from_array(*place),
				..Trs::IDENTITY
			},
		})
		.collect();
	let mut rig = Rig {
		joints,
		bones: Vec::new(),
		morphs: Vec::new(),
		clips: vec![
			idle(),
			gait("Walk", Vec3::Z * 1.5, 1.0, 0.0),
			// It starts with the other foot.
			gait("Run", Vec3::Z * 4.0, 0.6, 0.5),
			gait("WalkBack", Vec3::NEG_Z * 1.2, 1.1, 0.25),
			gait("WalkLeft", Vec3::X * 1.2, 0.9, 0.0),
			gait("WalkRight", Vec3::NEG_X * 1.2, 0.9, 0.5),
			turn("TurnLeft", FRAC_PI_2, 0.8),
			turn("TurnRight", -FRAC_PI_2, 0.8),
			change("Start", 0.0, 1.5, 0.5),
			change("Stop", 1.5, 0.0, 0.5),
			aim(),
			wave(),
			lean(),
		],
		root: Mat4::IDENTITY,
	};
	let rest = rig.rest();
	rig.bones = rest
		.iter()
		.enumerate()
		.map(|(joint, matrix)| Bone {
			joint: Some(joint),
			inverse_bind: matrix.inverse(),
		})
		.collect();
	rig
}

/// A pose while a clip is written.
struct Frame(Vec<Trs>);

impl Frame {
	fn rest() -> Self {
		let mut frame = Self(
			JOINTS
				.iter()
				.map(|(.., place)| Trs {
					translation: Vec3::from_array(*place),
					..Trs::IDENTITY
				})
				.collect(),
		);
		// The arms hang down.
		frame.turn("LeftArm", Quat::from_rotation_z(-1.3));
		frame.turn("RightArm", Quat::from_rotation_z(1.3));
		frame
	}

	fn turn(&mut self, joint: &str, turn: Quat) {
		self.0[number(joint)].rotation = turn;
	}

	/// Puts the ankle of the leg of `side` at `ankle`, relative to the hips,
	/// with the foot flat. The knee points forward.
	fn leg(&mut self, side: &str, ankle: Vec3) {
		let hip = Vec3::X * if side == "Left" { HIP_WIDTH } else { -HIP_WIDTH };
		let to = ankle - hip;
		let length = to.length().clamp(0.1, (THIGH + SHIN) * 0.9999);
		let along = to.normalize();
		let straight = Quat::from_rotation_arc(Vec3::NEG_Y, along);
		let hinge = (Vec3::X - along * along.x).normalize();
		let angle =
			|next: f32, across: f32| ((next * next + length * length - across * across) / (2.0 * next * length)).acos();
		let thigh = Quat::from_axis_angle(hinge, -angle(THIGH, SHIN)) * straight;
		let shin = Quat::from_axis_angle(hinge, angle(SHIN, THIGH)) * straight;
		self.turn(&format!("{side}UpLeg"), thigh);
		self.turn(&format!("{side}Leg"), thigh.inverse() * shin);
		self.turn(&format!("{side}Foot"), shin.inverse());
	}
}

/// A clip of the frames `make` makes, 30 a second.
fn clip(name: &str, duration: f32, make: impl Fn(f32) -> Frame) -> Clip {
	let steps = (duration * RATE).round() as u16;
	let mut tracks: Vec<Track> = (0..JOINTS.len())
		.map(|joint| Track {
			joint,
			..Track::default()
		})
		.collect();
	for step in 0..=steps {
		let time = duration * f32::from(step) / f32::from(steps);
		for (track, trs) in tracks.iter_mut().zip(make(time).0) {
			track.rotation.push((time, trs.rotation));
			if track.joint == 0 {
				track.translation.push((time, trs.translation));
			}
		}
	}
	Clip {
		name: name.to_string(),
		duration,
		tracks,
		morphs: Vec::new(),
	}
}

fn idle() -> Clip {
	clip("Idle", 3.0, |time| {
		let mut frame = Frame::rest();
		frame.turn("Spine1", Quat::from_rotation_x((time / 3.0 * TAU).sin() * 0.03));
		for (side, x) in [("Left", HIP_WIDTH), ("Right", -HIP_WIDTH)] {
			frame.leg(side, Vec3::new(x, ANKLE - HIPS, 0.0));
		}
		frame
	})
}

/// The place of an ankle over the ground, relative to the hips, `phase` of a
/// step cycle after it came down: half of the cycle it stands (the ground goes
/// under the hips), the other half it swings.
fn ankle(x: f32, stride: Vec3, phase: f32) -> Vec3 {
	let phase = phase.rem_euclid(1.0);
	let (along, up) = if phase < 0.5 {
		(0.25 - phase, 0.0)
	} else {
		let swing = (phase - 0.5) * 2.0;
		(swing.mul_add(0.5, -0.25), (swing * PI).sin() * 0.12)
	};
	Vec3::new(x, ANKLE - HIPS + up, 0.0) + stride * along
}

/// Steps at `velocity`, a cycle of both feet in `duration` seconds. The left
/// foot comes down at `first` of the clip.
fn gait(name: &str, velocity: Vec3, duration: f32, first: f32) -> Clip {
	let stride = velocity * duration;
	// The hips are low enough for the longest step.
	let low = (stride.length() * 0.08).min(0.2);
	clip(name, duration, |time| {
		let phase = time / duration - first;
		let mut frame = Frame::rest();
		frame.0[0].translation = Vec3::Y * (HIPS - low) + velocity * time;
		// The hips swing, and the spine swings back.
		let swing = (phase * TAU).cos() * 0.12;
		frame.turn("Hips", Quat::from_rotation_y(-swing));
		frame.turn("Spine", Quat::from_rotation_y(swing * 2.0));
		let back = Quat::from_rotation_y(swing);
		for (side, x, after) in [("Left", HIP_WIDTH, 0.0), ("Right", -HIP_WIDTH, 0.5)] {
			let foot = ankle(x, stride, phase - after) + Vec3::Y * low;
			frame.leg(side, back * foot);
			let foot = number(&format!("{side}Foot"));
			frame.0[foot].rotation *= back;
			let arm = if side == "Left" { -1.3 } else { 1.3 };
			let forward = ((phase - after) * TAU).cos() * 0.5;
			frame.turn(
				&format!("{side}Arm"),
				Quat::from_rotation_x(forward) * Quat::from_rotation_z(arm),
			);
		}
		frame
	})
}

/// Turns on the spot by `angle` about the vertical.
fn turn(name: &str, angle: f32, duration: f32) -> Clip {
	clip(name, duration, |time| {
		let mut frame = Frame::rest();
		let done = time / duration;
		frame.turn(
			"Hips",
			Quat::from_rotation_y(angle * done * done * 2.0f32.mul_add(-done, 3.0)),
		);
		for (side, x) in [("Left", HIP_WIDTH), ("Right", -HIP_WIDTH)] {
			let lift = (done * TAU).sin().max(0.0) * 0.05;
			frame.leg(side, Vec3::new(x, ANKLE - HIPS + lift, 0.0));
		}
		frame
	})
}

/// Goes from one speed along +z to another.
fn change(name: &str, from: f32, to: f32, duration: f32) -> Clip {
	clip(name, duration, |time| {
		let mut frame = Frame::rest();
		let way = ((to - from) * time / duration).mul_add(0.5 * time, from * time);
		frame.0[0].translation = Vec3::new(0.0, HIPS - 0.02, way);
		let lean = (time / duration * PI).sin() * 0.1 * (to - from).signum();
		frame.turn("Spine", Quat::from_rotation_x(lean));
		for (side, x) in [("Left", HIP_WIDTH), ("Right", -HIP_WIDTH)] {
			frame.leg(side, Vec3::new(x, ANKLE - HIPS + 0.02, 0.0));
		}
		frame
	})
}

/// Both arms point forward; the rest stands.
fn aim() -> Clip {
	clip("Aim", 1.0, |_| {
		let mut frame = Frame::rest();
		frame.turn("LeftArm", Quat::from_rotation_y(-FRAC_PI_2));
		frame.turn("RightArm", Quat::from_rotation_y(FRAC_PI_2));
		frame
	})
}

/// The right arm waves over the head.
fn wave() -> Clip {
	clip("Wave", 1.0, |time| {
		let mut frame = Frame::rest();
		frame.turn("RightArm", Quat::from_rotation_z(-1.2));
		frame.turn("RightForeArm", Quat::from_rotation_z((time * TAU).sin() * 0.5 - 0.3));
		frame
	})
}

/// Leans forward and back: for adding.
fn lean() -> Clip {
	clip("Lean", 1.0, |time| {
		let mut frame = Frame::rest();
		frame.turn("Spine1", Quat::from_rotation_x((time * PI).sin() * 0.4));
		frame
	})
}
