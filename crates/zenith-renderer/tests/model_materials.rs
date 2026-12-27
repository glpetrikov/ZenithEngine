//! A model whose parts have materials of their own: the ones of its file, one
//! for all of it, and one for a single part.

// A test fails by panicking.
#![allow(clippy::expect_used, clippy::panic, clippy::cast_possible_truncation)]

mod common;

use bevy_ecs::entity::Entity;
use common::{SIZE, Scene, id_of};
use zenith_components::Transform;
use zenith_filesystem::ZPath;
use zenith_renderer::{
	assets::{AssetId, builtin, ops},
	components::{Materials, Model},
	extract::ExtraViews,
	graph::GraphId,
	pick::Outlined,
	prepare::DrawLists,
};

/// Three squares of 1 m side by side: red, green, and a pane that blends. The
/// light is in the materials, so their colors are known. The text of a
/// `.gltf`, and its buffer.
fn three_parts() -> (String, Vec<u8>) {
	let mut bin: Vec<u8> = Vec::new();
	let (mut views, mut accessors, mut primitives) = (Vec::new(), Vec::new(), Vec::new());
	for part in 0_u8..3 {
		let x = f32::from(part) - 1.5;
		let corners = [[x, -0.5, 0.0], [x + 1.0, -0.5, 0.0], [x + 1.0, 0.5, 0.0], [x, 0.5, 0.0]];
		let places = bin.len();
		bin.extend(corners.iter().flatten().flat_map(|value: &f32| value.to_le_bytes()));
		let indices = bin.len();
		bin.extend([0_u16, 1, 2, 0, 2, 3].iter().flat_map(|index| index.to_le_bytes()));
		let first = views.len();
		views.push(format!(r#"{{"buffer":0,"byteOffset":{places},"byteLength":48}}"#));
		views.push(format!(r#"{{"buffer":0,"byteOffset":{indices},"byteLength":12}}"#));
		accessors.push(format!(
			r#"{{"bufferView":{first},"componentType":5126,"count":4,"type":"VEC3","min":{:?},"max":{:?}}}"#,
			corners[0], corners[2]
		));
		let second = first + 1;
		accessors.push(format!(
			r#"{{"bufferView":{second},"componentType":5123,"count":6,"type":"SCALAR"}}"#
		));
		primitives.push(format!(
			r#"{{"attributes":{{"POSITION":{first}}},"indices":{second},"material":{part}}}"#
		));
	}
	let glowing = |name: &str, color: &str| {
		format!(
			r#"{{"name":"{name}","emissiveFactor":{color},"extensions":{{"KHR_materials_emissive_strength":{{"emissiveStrength":40}}}},"pbrMetallicRoughness":{{"baseColorFactor":[0,0,0,1]}}}}"#
		)
	};
	let text = format!(
		r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"name":"Parts","primitives":[{}]}}],"materials":[{},{},{{"name":"Pane","alphaMode":"BLEND","pbrMetallicRoughness":{{"baseColorFactor":[1,1,1,0.2]}}}}],"buffers":[{{"uri":"Parts.bin","byteLength":{}}}],"bufferViews":[{}],"accessors":[{}]}}"#,
		primitives.join(","),
		glowing("Red", "[1,0,0]"),
		glowing("Green", "[0,1,0]"),
		bin.len(),
		views.join(","),
		accessors.join(",")
	);
	(text, bin)
}

struct Parts {
	scene: Scene,
	entity: Entity,
	red: AssetId,
	green: AssetId,
}

impl Parts {
	fn new() -> Option<Self> {
		let mut ids = None;
		let mut scene = Scene::with_own_assets(|project, registry, sources| {
			let (text, bin) = three_parts();
			let file = sources.join("Parts.gltf");
			std::fs::write(&file, text).expect("write the model");
			std::fs::write(sources.join("Parts.bin"), bin).expect("write its buffer");
			ops::import_model(project, registry, &file, &ZPath::new("Assets://").expect("a path")).expect("import it");
			ids = Some(
				["Parts.zenithmodel", "Red.zenithmaterial", "Green.zenithmaterial"]
					.map(|name| id_of(registry, &format!("Assets://{name}"))),
			);
		})?;
		let [mesh, red, green] = ids.expect("the assets");
		let entity = scene
			.world
			.world_mut()
			.spawn((Model::new(mesh), Transform::default()))
			.id();
		scene.render_frames(4);
		Some(Self {
			scene,
			entity,
			red,
			green,
		})
	}

	/// The colors of the left, the middle and the right square.
	fn colors(&mut self) -> [[u8; 4]; 3] {
		self.scene.render_frames(4);
		// 4 m away and 60 degrees high: a meter is about 14 pixels.
		[18, SIZE / 2, 46].map(|x| self.scene.pixel(x, SIZE / 2))
	}

	/// The materials of the opaque and of the blended batches.
	fn batches(&self) -> (Vec<AssetId>, Vec<AssetId>) {
		let world = self.scene.world.world();
		let key = world.resource::<ExtraViews>().0[0].key();
		let lists = world.resource::<DrawLists>().get(key).expect("the lists");
		let of = |list: &zenith_renderer::prepare::MeshList| list.batches.iter().map(|batch| batch.material).collect();
		(of(&lists.opaque), of(&lists.transparent))
	}
}

const fn is_red([r, g, ..]: [u8; 4]) -> bool {
	r > 150 && r > g.saturating_add(60)
}

const fn is_green([r, g, ..]: [u8; 4]) -> bool {
	g > 150 && g > r.saturating_add(60)
}

#[test]
fn each_part_is_drawn_with_the_material_of_its_file() {
	let Some(mut parts) = Parts::new() else { return };
	let colors = parts.colors();
	assert!(is_red(colors[0]) && is_green(colors[1]), "{colors:?}");
	assert!(!is_red(colors[2]) && !is_green(colors[2]), "{colors:?}");
	let (opaque, blended) = parts.batches();
	assert_eq!(opaque.len(), 2, "one batch for each solid part");
	assert!(opaque.contains(&parts.red) && opaque.contains(&parts.green));
	assert_eq!(blended.len(), 1, "the pane blends, the rest of the model does not");
}

#[test]
fn one_material_covers_all_of_the_model_as_before() {
	let Some(mut parts) = Parts::new() else { return };
	let red = parts.red;
	let entity = parts.entity;
	parts
		.scene
		.world
		.world_mut()
		.get_mut::<Model>(entity)
		.expect("the model")
		.material = red;
	let colors = parts.colors();
	assert!(colors.into_iter().all(is_red), "{colors:?}");
	assert_eq!(
		parts.batches(),
		(vec![red], Vec::new()),
		"one batch, as with one material"
	);
}

#[test]
fn a_single_part_can_get_another_material() {
	let Some(mut parts) = Parts::new() else { return };
	let (red, green, entity) = (parts.red, parts.green, parts.entity);
	let mut put = |list: Vec<Option<AssetId>>| {
		let world = parts.scene.world.world_mut();
		world.entity_mut(entity).insert(Materials { parts: list });
		parts.colors()
	};
	let colors = put(vec![Some(green)]);
	assert!(
		is_green(colors[0]) && is_green(colors[1]) && !is_green(colors[2]),
		"{colors:?}"
	);
	let colors = put(vec![None, None, Some(red)]);
	assert!(
		is_red(colors[0]) && is_green(colors[1]) && is_red(colors[2]),
		"{colors:?}"
	);
	// More of them than the model has parts.
	let colors = put(vec![None; 9]);
	assert!(is_red(colors[0]) && is_green(colors[1]), "{colors:?}");
}

#[test]
fn the_outline_is_around_all_parts() {
	let Some(mut parts) = Parts::new() else { return };
	let entity = parts.entity;
	// Only the graph of the editor has the outline. Without the shake of the
	// temporal anti-aliasing two pictures are the same.
	common::edit_graph_of(&mut parts.scene, GraphId::EDITOR, |desc| {
		for node in desc.nodes.iter_mut().filter(|node| node.pass == "zenith.taa") {
			node.params.insert("jitter_scale".into(), 0.0.into());
		}
	});
	parts.scene.world.world_mut().resource_mut::<ExtraViews>().0[0].graph = Some(GraphId::EDITOR);
	parts.scene.render_frames(40);
	let before = parts.scene.image();
	parts.scene.world.world_mut().insert_resource(Outlined([entity].into()));
	parts.scene.render_frames(3);
	let after = parts.scene.image();
	let row = (SIZE / 2 * SIZE) as usize;
	let changed: Vec<usize> = (0..SIZE as usize)
		.filter(|x| (0..3).any(|channel| before[row + x][channel].abs_diff(after[row + x][channel]) > 4))
		.collect();
	let (first, last) = (changed.first().copied(), changed.last().copied());
	assert!(
		first.is_some_and(|x| x < 14) && last.is_some_and(|x| x > 49),
		"the frame is at {changed:?}"
	);
	assert!(
		!changed.iter().any(|x| (16..48).contains(x)),
		"there is a frame between the parts: {changed:?}"
	);
}

#[test]
fn an_old_scene_says_one_material_and_a_new_one_none() -> Result<(), serde_json::Error> {
	let old = Model {
		mesh: AssetId::from_bytes([1; 16]),
		material: AssetId::from_bytes([2; 16]),
	};
	let text = serde_json::to_string(&old)?;
	assert_eq!(serde_json::from_str::<Model>(&text)?, old);
	assert_eq!(Model::new(old.mesh).material, builtin::OWN_MATERIALS);
	let materials = Materials {
		parts: vec![None, Some(old.material)],
	};
	let text = serde_json::to_string(&materials)?;
	assert_eq!(serde_json::from_str::<Materials>(&text)?, materials);
	Ok(())
}
