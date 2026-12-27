//! Clips of one skeleton for another one: other names, other proportions,
//! another pose at rest, but the same kind of body.
//!
//! What is carried over is how the joints turn in the space of the model, not
//! relative to their parents: the axes of the two skeletons and the joints one
//! has and the other does not have then do not matter. The way of the hips is
//! made as much longer or shorter as the legs are, and the legs are bent so
//! that the feet are where they belong. Both models face +z.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zenith_error::{ZResult, ZenithError};
use zenith_renderer::assets::{
	AssetId, AssetKind,
	import::rig::{Clip, MorphTrack, Track, Trs, sample},
	json,
};

use crate::{
	ik::{self, Bent, turn_of},
	rigs::LoadedRig,
};

/// How often a clip is read, in seconds, besides at its own keys.
const STEP: f32 = 1.0 / 30.0;

/// Which joint of one skeleton is which of another: a `.zenithretarget` file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retarget {
	pub uuid: AssetId,
	#[serde(rename = "type")]
	pub kind: String,
	pub version: u32,
	#[serde(default)]
	pub name: String,
	/// Joints that are not here are matched if they have the same name.
	#[serde(default)]
	pub joints: Vec<Pair>,
	/// What the names of the joints of the clips begin with and those of the
	/// model do not: `mixamorig:`.
	#[serde(default, skip_serializing_if = "String::is_empty")]
	pub strip: String,
	/// The legs are bent so that the feet are on the ground as in the clip.
	#[serde(default = "yes")]
	pub plant_feet: bool,
	#[serde(flatten)]
	pub extra: Map<String, Value>,
}

const fn yes() -> bool {
	true
}

/// A joint of the model with the clips, and the one of the model that moves.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
	pub from: String,
	pub to: String,
	/// It also goes where the other one goes, not only turns: a jaw, a thing
	/// that slides. The hips always do.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub moves: Option<bool>,
	/// What the editor keeps.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub editor: Option<Value>,
}

impl Retarget {
	pub const VERSION: u32 = 1;

	/// A table for joints of the same names.
	pub fn new(uuid: AssetId, name: impl Into<String>) -> Self {
		Self {
			uuid,
			kind: AssetKind::Retarget.type_name().into(),
			version: Self::VERSION,
			name: name.into(),
			joints: Vec::new(),
			strip: String::new(),
			plant_feet: true,
			extra: Map::new(),
		}
	}

	/// # Errors
	/// `Json` for text that is not a table, `InvalidAsset` for one of another
	/// type or a newer version, or one that names a joint twice.
	pub fn parse(text: &str) -> ZResult<Self> {
		json::read_id(text, AssetKind::Retarget)?;
		let table: Self = serde_json::from_str(text).map_err(|e| ZenithError::Json(e.to_string()))?;
		if table.version > Self::VERSION {
			return Err(ZenithError::InvalidAsset(format!(
				"the table is of version {}, this engine reads up to {}",
				table.version,
				Self::VERSION
			)));
		}
		let problems = table.problems();
		if problems.is_empty() {
			Ok(table)
		} else {
			Err(ZenithError::InvalidAsset(problems.join("; ")))
		}
	}

	/// # Errors
	/// `Json` if it cannot be written (it always can).
	pub fn to_text(&self) -> ZResult<String> {
		json::to_text(self)
	}

	/// What in it cannot be.
	pub fn problems(&self) -> Vec<String> {
		let mut names = HashSet::new();
		self.joints
			.iter()
			.filter(|pair| !names.insert(&pair.to))
			.map(|pair| format!("the joint {:?} is moved by two others", pair.to))
			.collect()
	}
}

/// How a joint of the model gets its pose.
#[derive(Clone, Copy, Debug)]
struct Link {
	/// The number of the joint of the clip.
	from: usize,
	/// From how the joint stands at rest to how it stands when the body of the
	/// clips is at rest.
	turn: Quat,
	moves: bool,
}

/// Two skeletons, joint by joint.
struct Links {
	/// By the number of the joint of the model that moves.
	links: Vec<Option<Link>>,
	/// How much longer the legs are.
	size: f32,
}

/// Where the nearest joints under each one that have a partner are, as numbers.
fn linked_under(rig: &LoadedRig, of: &[Option<usize>]) -> Vec<Vec<usize>> {
	let mut under: Vec<Vec<usize>> = vec![Vec::new(); of.len()];
	for (at, _) in of.iter().enumerate().filter(|(_, from)| from.is_some()) {
		let mut above = rig.rig.joints[at].parent;
		while let Some(joint) = above {
			under[joint].push(at);
			if of[joint].is_some() {
				break;
			}
			above = rig.rig.joints[joint].parent;
		}
	}
	under
}

fn place(matrix: &Mat4) -> Vec3 {
	matrix.w_axis.truncate()
}

impl Links {
	fn new(from: &LoadedRig, to: &LoadedRig, table: &Retarget) -> ZResult<Self> {
		let named: HashMap<&str, &Pair> = table.joints.iter().map(|pair| (pair.to.as_str(), pair)).collect();
		let stripped: HashMap<&str, usize> = from
			.rig
			.joints
			.iter()
			.enumerate()
			.map(|(at, joint)| (joint.name.strip_prefix(&table.strip).unwrap_or(&joint.name), at))
			.collect();
		let find = |name: &str| from.joint(name).or_else(|| stripped.get(name).copied());
		let of: Vec<Option<usize>> = to
			.rig
			.joints
			.iter()
			.map(|joint| find(named.get(joint.name.as_str()).map_or(&joint.name, |pair| &pair.from)))
			.collect();
		let unknown: Vec<&str> = table
			.joints
			.iter()
			.flat_map(|pair| {
				let from = find(&pair.from).is_none().then_some(pair.from.as_str());
				let to = to.joint(&pair.to).is_none().then_some(pair.to.as_str());
				[from, to]
			})
			.flatten()
			.collect();
		if !unknown.is_empty() {
			zenith_log::warn!("The table {} names joints that are not there: {unknown:?}", table.uuid);
		}
		if of.iter().all(Option::is_none) {
			return Err(ZenithError::InvalidAsset(
				"the two skeletons have no joint in common: a table has to say which is which".into(),
			));
		}

		// The hips: what both legs hang on, or else the first joint.
		let hips = to
			.feet(None)
			.and_then(|[left, right]| {
				let hips = to.above(left, 3)?;
				(to.above(right, 3) == Some(hips) && of[hips].is_some()).then_some(hips)
			})
			.or_else(|| of.iter().position(Option::is_some))
			.unwrap_or(0);
		let height = |rig: &LoadedRig, joint: usize| place(&rig.rest[joint]).y;
		let size = of[hips].map_or(1.0, |partner| {
			let (own, other) = (height(to, hips), height(from, partner));
			if own > 0.05 && other > 0.05 { own / other } else { 1.0 }
		});

		let feet = to.feet(None).unwrap_or([usize::MAX; 2]);
		let under = linked_under(to, &of);
		let mut links: Vec<Option<Link>> = Vec::with_capacity(of.len());
		// The turn of what is above, for joints that say nothing themselves.
		let mut turns: Vec<Quat> = Vec::with_capacity(of.len());
		for (at, joint) in to.rig.joints.iter().enumerate() {
			let above = joint.parent.map_or(Quat::IDENTITY, |parent| turns[parent]);
			let Some(partner) = of[at] else {
				turns.push(above);
				links.push(None);
				continue;
			};
			// On the way from the hips to what is above the hips nothing turns.
			let on_a_foot = feet.contains(&at) || joint.parent.is_some_and(|parent| feet.contains(&parent));
			let mean = |rig: &LoadedRig, joint: usize, ends: &mut dyn Iterator<Item = usize>| {
				let start = place(&rig.rest[joint]);
				let (mut sum, mut count) = (Vec3::ZERO, 0.0);
				for end in ends {
					let mut way = place(&rig.rest[end]) - start;
					if on_a_foot {
						// A higher ankle does not lift the toes.
						way.y = 0.0;
					}
					sum += way.normalize_or_zero();
					count += 1.0;
				}
				// Ways to all sides say nothing.
				(sum.length() > count * 0.5).then(|| sum.normalize_or_zero())
			};
			let own = mean(to, at, &mut under[at].iter().copied());
			let other = mean(from, partner, &mut under[at].iter().filter_map(|end| of[*end]));
			let turn = match (own, other) {
				(Some(own), Some(other)) => Quat::from_rotation_arc(own, other),
				_ if on_a_foot => Quat::IDENTITY,
				_ => above,
			};
			turns.push(turn);
			let first = !(0..at).any(|above| links[above].is_some());
			let moves = named.get(joint.name.as_str()).and_then(|pair| pair.moves);
			links.push(Some(Link {
				from: partner,
				turn,
				moves: moves.unwrap_or(at == hips || first),
			}));
		}
		Ok(Self { links, size })
	}
}

/// How the joints of `clip` stand at `time`, in the space of the model.
fn stand(rig: &LoadedRig, tracks: &[Option<&Track>], time: f32) -> Vec<Mat4> {
	let mut joints: Vec<Mat4> = Vec::with_capacity(tracks.len());
	for (joint, track) in rig.rig.joints.iter().zip(tracks) {
		let local = track.map_or(joint.rest, |track| Trs {
			translation: sample(&track.translation, time, Vec3::lerp).unwrap_or(joint.rest.translation),
			rotation: sample(&track.rotation, time, |a, b, t| a.slerp(b, t)).unwrap_or(joint.rest.rotation),
			scale: sample(&track.scale, time, Vec3::lerp).unwrap_or(joint.rest.scale),
		});
		let above = joint.parent.map_or(rig.rig.root, |parent| joints[parent]);
		joints.push(above * local.matrix());
	}
	joints
}

/// `clip` of `from` for the joints of `to`.
pub(crate) fn retarget(from: &LoadedRig, to: &LoadedRig, clip: &Clip, table: &Retarget) -> ZResult<Clip> {
	let Links { links, size } = Links::new(from, to, table)?;
	let mut tracks: Vec<Option<&Track>> = vec![None; from.rig.joints.len()];
	for track in &clip.tracks {
		if let Some(slot) = tracks.get_mut(track.joint) {
			*slot = Some(track);
		}
	}
	#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a clip of half an hour at the most
	let steps = (clip.duration / STEP) as u16;
	let mut times: Vec<f32> = clip
		.tracks
		.iter()
		.flat_map(|track| {
			let places = track.translation.iter().map(|(time, _)| *time);
			places.chain(track.rotation.iter().map(|(time, _)| *time))
		})
		.chain((0..=steps).map(|step| f32::from(step) * STEP))
		.chain([0.0, clip.duration])
		.collect();
	times.sort_by(f32::total_cmp);
	times.dedup_by(|a, b| (*a - *b).abs() < 1e-3);

	let feet = table
		.plant_feet
		.then(|| to.feet(None))
		.flatten()
		.map(|feet| feet.map(|foot| Some((foot, links[foot]?.from))));
	let mut out: Vec<Track> = (0..to.rig.joints.len())
		.map(|joint| Track {
			joint,
			..Track::default()
		})
		.collect();
	for time in times {
		let there = stand(from, &tracks, time);
		let mut pose = to.skeleton.rest();
		let mut here: Vec<Mat4> = Vec::with_capacity(to.rig.joints.len());
		for (at, joint) in to.rig.joints.iter().enumerate() {
			let above = joint.parent.map_or(to.rig.root, |parent| here[parent]);
			let mut local = joint.rest;
			if let Some(link) = links[at] {
				let turned = turn_of(&there[link.from]) * turn_of(&from.rest[link.from]).inverse();
				let turn = turned * link.turn * turn_of(&to.rest[at]);
				local.rotation = (turn_of(&above).inverse() * turn).normalize();
				if link.moves {
					let way = (place(&there[link.from]) - place(&from.rest[link.from])) * size;
					let place = above.inverse().transform_point3(place(&to.rest[at]) + way);
					if place.is_finite() {
						local.translation = place;
					}
				}
				pose.set_local(at, &local);
			}
			here.push(above * local.matrix());
		}
		if let Some(feet) = feet {
			let mut bent = Bent::new(to, pose)?;
			for (foot, partner) in feet.into_iter().flatten() {
				let way = (place(&there[partner]) - place(&from.rest[partner])) * size;
				let turn = turn_of(&bent.joint(foot));
				let [hip, knee] =
					[2, 1].map(|count| to.above(foot, count).map_or(Vec3::ZERO, |joint| bent.place(joint)));
				let bend = knee - hip.midpoint(bent.place(foot));
				let bend = if bend.length() > 0.01 { bend } else { Vec3::Z };
				ik::reach(&mut bent, foot, place(&to.rest[foot]) + way, bend, 1.0, 1.0)?;
				let now = turn_of(&bent.joint(foot));
				bent.turn_in_model(foot, turn * now.inverse());
				bent.update(foot)?;
			}
			pose = bent.pose;
		}
		for (at, track) in out.iter_mut().enumerate() {
			if let Some(link) = links[at] {
				let local = pose.local(at);
				track.rotation.push((time, local.rotation));
				if link.moves {
					track.translation.push((time, local.translation));
				}
			}
		}
	}
	out.retain(|track| !track.rotation.is_empty());

	let targets: HashMap<&str, usize> = to
		.rig
		.morphs
		.iter()
		.enumerate()
		.map(|(at, morph)| (morph.name.as_str(), at))
		.collect();
	let morphs = clip
		.morphs
		.iter()
		.filter_map(|track| {
			let name = from.rig.morphs.get(track.target)?.name.as_str();
			Some(MorphTrack {
				target: *targets.get(name)?,
				weights: track.weights.clone(),
			})
		})
		.collect();
	Ok(Clip {
		name: clip.name.clone(),
		duration: clip.duration,
		tracks: out,
		morphs,
	})
}

#[cfg(test)]
pub(crate) mod tests {
	use zenith_renderer::assets::import::rig::Rig;

	use super::*;
	use crate::person;

	/// The name of a joint of the person in the other skeleton.
	pub fn renamed(name: &str) -> String {
		let (side, rest) = match (name.strip_prefix("Left"), name.strip_prefix("Right")) {
			(Some(rest), _) => ("_l", rest),
			(_, Some(rest)) => ("_r", rest),
			_ => ("", name),
		};
		let name = match rest {
			"Hips" => "pelvis",
			"Spine" => "spine_01",
			"Spine1" => "spine_02",
			"Spine2" => "spine_03",
			"Shoulder" => "clavicle",
			"Arm" => "upperarm",
			"ForeArm" => "lowerarm",
			"UpLeg" => "thigh",
			"Leg" => "calf",
			"ToeBase" => "ball",
			other => other,
		};
		format!("{}{side}", name.to_lowercase())
	}

	/// A body with other names, short legs and long arms that hang half down at
	/// rest, whose joints have axes of their own, with a joint more over its
	/// hips and one more in its neck.
	pub fn other() -> Rig {
		let person = person::rig();
		let mut places: Vec<Vec3> = Vec::new();
		let mut rig = Rig {
			clips: Vec::new(),
			bones: Vec::new(),
			joints: Vec::new(),
			..person.clone()
		};
		let mut turns: Vec<Quat> = vec![Quat::IDENTITY];
		let joint = |name: String, parent: Option<usize>, rest: Trs| zenith_renderer::assets::import::rig::Joint {
			name,
			parent,
			rest,
		};
		rig.joints.push(joint("root".into(), None, Trs::IDENTITY));
		let mut numbers: Vec<usize> = Vec::new();
		places.push(Vec3::ZERO);
		for (at, of) in person.joints.iter().enumerate() {
			let name = of.name.as_str();
			let mut parent = of.parent.map_or(0, |parent| numbers[parent]);
			let mut way = of.rest.translation;
			if name == "Hips" {
				// The ankles are as high as they are over the floor.
				way.y = (person::HIPS - person::ANKLE).mul_add(0.7, person::ANKLE);
			} else if name.ends_with("Leg") || name.ends_with("Foot") {
				way.y *= 0.7;
			} else if name.contains("ForeArm") || name.ends_with("Hand") {
				let side = way.x.signum();
				way = Quat::from_rotation_z(-side * 0.8) * way * 1.2;
			}
			if name == "Head" {
				let place = places[parent] + way * 0.5;
				let turn = Quat::from_rotation_x(0.3);
				rig.joints.push(joint(
					"neck_02".into(),
					Some(parent),
					Trs {
						translation: turns[parent].inverse() * (way * 0.5),
						rotation: turns[parent].inverse() * turn,
						..Trs::IDENTITY
					},
				));
				places.push(place);
				turns.push(turn);
				parent = places.len() - 1;
				way *= 0.5;
			}
			#[allow(clippy::cast_precision_loss)] // thirty joints
			let turn = Quat::from_euler(glam::EulerRot::YXZ, at as f32 * 0.7, at as f32 * 0.3, 1.1);
			rig.joints.push(joint(
				renamed(name),
				Some(parent),
				Trs {
					translation: turns[parent].inverse() * way,
					rotation: turns[parent].inverse() * turn,
					..Trs::IDENTITY
				},
			));
			numbers.push(places.len());
			places.push(places[parent] + way);
			turns.push(turn);
		}
		rig
	}

	pub fn table() -> Retarget {
		let mut table = Retarget::new(AssetId::from_bytes([9; 16]), "Person");
		table.joints = person::rig()
			.joints
			.iter()
			.map(|joint| Pair {
				from: joint.name.clone(),
				to: renamed(&joint.name),
				..Pair::default()
			})
			.collect();
		table
	}

	struct Both {
		from: LoadedRig,
		to: LoadedRig,
		clip: Clip,
		made: Clip,
	}

	impl Both {
		fn new(clip: &str, table: &Retarget) -> ZResult<Self> {
			let from = LoadedRig::new(person::rig())?;
			let to = LoadedRig::new(other())?;
			let clip = from.rig.clips.iter().find(|of| of.name == clip).cloned();
			let clip = clip.ok_or_else(|| ZenithError::Other("a clip".into()))?;
			let made = retarget(&from, &to, &clip, table)?;
			Ok(Self { from, to, clip, made })
		}

		/// Where the joints of the two are at `time`.
		fn at(&self, time: f32) -> [Vec<Mat4>; 2] {
			let of = |rig: &LoadedRig, clip: &Clip| {
				let mut tracks: Vec<Option<&Track>> = vec![None; rig.rig.joints.len()];
				for track in &clip.tracks {
					tracks[track.joint] = Some(track);
				}
				stand(rig, &tracks, time)
			};
			[of(&self.from, &self.clip), of(&self.to, &self.made)]
		}

		/// From the joint `a` to the joint `b` of the person, in both.
		fn ways(&self, time: f32, a: &str, b: &str) -> [Vec3; 2] {
			let [from, to] = self.at(time);
			let way = |rig: &LoadedRig, joints: &[Mat4], a: &str, b: &str| {
				let joint = |name| rig.joint(name).map_or(Vec3::NAN, |at| place(&joints[at]));
				joint(b) - joint(a)
			};
			[
				way(&self.from, &from, a, b),
				way(&self.to, &to, &renamed(a), &renamed(b)),
			]
		}
	}

	#[test]
	fn the_limbs_point_where_they_do_in_the_clip() -> ZResult<()> {
		for clip in ["Walk", "Run", "Aim", "Wave", "TurnLeft"] {
			let both = Both::new(clip, &table())?;
			for time in [0.0, 0.21, 0.55, 0.6] {
				for (a, b, most) in [
					("LeftArm", "LeftForeArm", 0.5),
					("LeftForeArm", "LeftHand", 0.5),
					("RightArm", "RightForeArm", 0.5),
					("RightForeArm", "RightHand", 0.5),
					("RightHand", "RightHandIndex1", 0.5),
					("Hips", "Spine", 0.5),
					("Spine2", "Neck", 0.5),
					// The feet decide.
					("LeftUpLeg", "LeftLeg", 6.0),
					("RightLeg", "RightFoot", 6.0),
				] {
					let [there, here] = both.ways(time, a, b);
					let off = there.angle_between(here).to_degrees();
					assert!(off < most, "{clip} at {time}: {a} is {off} degrees off");
				}
			}
		}
		Ok(())
	}

	#[test]
	fn the_feet_stay_on_the_ground_and_do_not_slide() -> ZResult<()> {
		let both = Both::new("Walk", &table())?;
		let foot = both.to.joint("foot_l").unwrap_or(0);
		// It is on the ground in the first half of the clip.
		let start = place(&both.at(0.05)[1][foot]);
		for time in [0.1, 0.2, 0.3, 0.4] {
			let now = place(&both.at(time)[1][foot]);
			assert!((now - start).length() < 0.004, "{now} {start}");
			assert!((now.y - person::ANKLE).abs() < 0.004, "{now}");
			let toe = both.to.joint("ball_l").unwrap_or(0);
			let sole = place(&both.at(time)[1][toe]);
			assert!((sole.y - 0.03).abs() < 0.004, "the toes are at {sole}");
		}
		// Shorter legs go less far.
		let hips = both.to.joint("pelvis").unwrap_or(0);
		let way = place(&both.at(1.0)[1][hips]) - place(&both.at(0.0)[1][hips]);
		let size = (person::HIPS - person::ANKLE).mul_add(0.7, person::ANKLE) / person::HIPS;
		assert!((way - Vec3::Z * 1.5 * size).length() < 0.01, "{way}");
		Ok(())
	}

	#[test]
	fn a_table_can_be_short() -> ZResult<()> {
		// The same names but for what they begin with.
		let mut source = person::rig();
		for joint in &mut source.joints {
			joint.name.insert_str(0, "mixamorig:");
		}
		let from = LoadedRig::new(source)?;
		let to = LoadedRig::new(person::rig())?;
		let mut table = Retarget::new(AssetId::from_bytes([9; 16]), "Mixamo");
		assert!(retarget(&from, &to, &from.rig.clips[1], &table).is_err());
		table.strip = "mixamorig:".into();
		let made = retarget(&from, &to, &from.rig.clips[1], &table)?;
		assert_eq!(made.tracks.len(), to.rig.joints.len());
		for (track, of) in made.tracks.iter().zip(&from.rig.clips[1].tracks) {
			let at = |track: &Track| sample(&track.rotation, 0.4, |a, b, t| a.slerp(b, t)).unwrap_or_default();
			assert!(at(track).angle_between(at(of)) < 5e-3, "{}", track.joint);
		}
		Ok(())
	}

	#[test]
	fn a_file_is_read_and_written_as_it_was() -> ZResult<()> {
		let text = r#"{
			"uuid": "0191d7a0-0000-7000-8000-000000000002", "type": "retarget", "version": 1,
			"strip": "mixamorig:",
			"joints": [{ "from": "Hips", "to": "pelvis" }, { "from": "Jaw", "to": "jaw", "moves": true }],
			"color": 3
		}"#;
		let table = Retarget::parse(text)?;
		assert!(table.plant_feet && table.joints[1].moves == Some(true));
		assert_eq!(Retarget::parse(&table.to_text()?)?, table);
		let twice = text.replace("\"jaw\"", "\"pelvis\"");
		let error = Retarget::parse(&twice).err().map(|error| error.to_string());
		assert!(error.is_some_and(|error| error.contains("two others")));
		Ok(())
	}
}
