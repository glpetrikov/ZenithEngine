//! The GPU the tests draw with.

use zenith_renderer::wgpu;

/// A device of its own for every test. `None`: there is no adapter, and the
/// test is skipped.
///
/// The tests of a program run side by side, so devices are opened and closed
/// while others are in use. Two things of the default instance do not stand
/// that:
///
/// * The names of objects. To give one to the driver, the Vulkan loader walks
///   the list of all devices, those of other threads too, without a lock. It
///   crashes in `vulkan-1.dll` when one of them is just being made or closed.
///   The tests need no names there; `WGPU_DEBUG=1` turns them on again, for a
///   test that runs alone under a debugger of the GPU.
/// * OpenGL. The engine does not use it unless it is told to, and closing many
///   contexts at once has corrupted the heap in the driver of Intel.
///   `WGPU_BACKEND=gl` turns it on.
pub fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
	let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
		backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
		flags: (wgpu::InstanceFlags::default() - wgpu::InstanceFlags::DEBUG).with_env(),
		..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
	});
	let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
	pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
		label: Some("test device"),
		// For the measurements of the nodes, where the adapter has it.
		required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
		required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
		..Default::default()
	}))
	.ok()
}
