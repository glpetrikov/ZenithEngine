use rapier3d_f64::prelude::*;

const FIXED_FPS: f64 = 70.0;
const FIXED_DT: f64 = 1.0 / FIXED_FPS;

pub fn its_physics_time() {
	let integration_parameters = IntegrationParameters {
		dt: FIXED_DT,
		..Default::default()
	};

	let mut world = PhysicsWorld::new();
	world.integration_parameters = integration_parameters;
	world.gravity = Vector::new(0.0, -9.81, 0.0);

	world.insert_collider(ColliderBuilder::cuboid(100.0, 0.1, 100.0), None);

	let (ball_body_handle, _) = world.insert(
		RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 10.0, 0.0)),
		ColliderBuilder::ball(0.5).restitution(0.7),
	);

	for _ in 0..200 {
		world.step();

		let ball_body = &world.bodies[ball_body_handle];
		println!("Ball altitude: {}", ball_body.translation().y);
	}
}
