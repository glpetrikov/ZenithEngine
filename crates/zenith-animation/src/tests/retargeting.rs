//! Clips of another skeleton, played by the systems.

use std::sync::Arc;

use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{ProjectRes, assets::AssetRegistry};

use super::*;
use crate::retarget::tests::{other, renamed, table};

/// So many frames are between two looks at the files, and one more.
const LOOK: usize = 31;
const OTHER: AssetId = AssetId::from_bytes([3; 16]);

/// The other body plays `animator`; the clips are in the model of the person.
fn stage(animator: Animator) -> ZResult<Stage> {
	let mut stage = Stage::with(OTHER, other(), animator)?;
	let mut cache = stage.world.resource_mut::<RigCache>();
	cache.insert(PERSON, crate::person::rig())?;
	cache.insert_retarget(table())?;
	Ok(stage)
}

fn borrowed(clip: &str) -> Animator {
	let mut animator = Animator::new(clip);
	animator.layers[0].source = Some(PERSON);
	animator.layers[0].retarget = Some(table().uuid);
	animator
}

/// How far the arm points from where that of the person does, in degrees.
fn off(stage: &Stage, person: &Stage) -> ZResult<f32> {
	let own = stage.place(&renamed("LeftHand"))? - stage.place(&renamed("LeftForeArm"))?;
	let there = person.place("LeftHand")? - person.place("LeftForeArm")?;
	Ok(own.angle_between(there).to_degrees())
}

#[test]
fn a_body_plays_the_clips_of_another_one() -> ZResult<()> {
	let mut animator = borrowed("Walk");
	animator.root_motion = true;
	let mut stage = stage(animator.clone())?;
	animator.layers[0].source = None;
	animator.layers[0].retarget = None;
	let mut person = Stage::person(animator)?;
	for _ in 0..10 {
		stage.frame(0.1);
		person.frame(0.1);
		let off = off(&stage, &person)?;
		assert!(off < 1.5, "{off} degrees");
	}
	// Its legs are shorter, and so is its way.
	let size = stage.position()?.z / person.position()?.z;
	assert!((size - 0.725).abs() < 0.01, "{size}");
	Ok(())
}

#[test]
fn a_graph_says_it_once_for_all_its_clips() -> ZResult<()> {
	let text = format!(
		r#"{{ "uuid": "0191d7a0-0000-7000-8000-000000000005", "type": "animator", "version": 1,
			"source": "{PERSON}", "retarget": "{}",
			"layers": [{{ "name": "Body", "start": "Aim", "states": [{{ "name": "Aim", "motion": "Aim" }}] }}] }}"#,
		table().uuid
	);
	let graph = AnimatorGraph::parse(&text)?;
	let id = graph.uuid;
	let mut stage = stage(Animator::default())?;
	stage.world.resource_mut::<RigCache>().insert_graph(graph)?;
	stage.animator(|animator| animator.graph = Some(id));
	let mut person = Stage::person(Animator::new("Aim"))?;
	stage.frame(0.1);
	person.frame(0.1);
	let off = off(&stage, &person)?;
	assert!(off < 1.0, "{off} degrees");
	Ok(())
}

#[test]
fn a_table_that_is_saved_is_used_at_once() -> ZResult<()> {
	let dir = tempfile::tempdir().map_err(|error| ZenithError::Other(error.to_string()))?;
	let project = Project::create(dir.path().join("Game"))?;
	let path = ZPath::new("Assets://Person.zenithretarget")?;
	let mut half = table();
	// The arms are not in it yet.
	half.joints.retain(|pair| !pair.from.contains("Arm"));
	project.write(&path, half.to_text()?.as_bytes())?;
	let registry = AssetRegistry::scan(&project)?;
	assert_eq!(registry.id_of(&path), Some(half.uuid));

	let mut stage = Stage::with(OTHER, other(), Animator::default())?;
	stage.world.insert_resource(ProjectRes(Arc::new(project)));
	stage.world.insert_resource(registry);
	stage
		.world
		.resource_mut::<RigCache>()
		.insert(PERSON, crate::person::rig())?;
	stage.animator(|animator| *animator = borrowed("Aim"));
	let mut person = Stage::person(Animator::new("Aim"))?;
	stage.frame(0.1);
	person.frame(0.1);
	assert!(off(&stage, &person)? > 10.0);

	let save = |stage: &Stage, text: &str| stage.world.resource::<ProjectRes>().0.write(&path, text.as_bytes());
	save(&stage, &table().to_text()?)?;
	(0..=LOOK).for_each(|_| stage.frame(0.001));
	stage.frame(0.5);
	person.frame(0.5);
	assert!(off(&stage, &person)? < 1.0);

	// One with an error changes nothing.
	save(&stage, "{ \"type\": \"retarget\"")?;
	(0..=LOOK).for_each(|_| stage.frame(0.001));
	assert!(off(&stage, &person)? < 1.0);
	Ok(())
}
