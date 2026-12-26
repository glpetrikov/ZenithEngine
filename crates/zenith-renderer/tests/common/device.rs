//! The GPU the tests draw with.

use std::sync::OnceLock;

use zenith_renderer::wgpu;

/// The device all the tests of a program share. `None`: there is no adapter,
/// and the tests are skipped.
///
/// The tests run side by side. When each of them opened and closed a device of
/// its own, the programs crashed now and then, never in code of the engine:
///
/// * In the driver of Intel (`igvk64.dll`, version 31.0.101.5333), in
///   `vkCreateDevice` while other threads closed their devices: it read memory
///   it had given back, or said yes and returned no device. The heap was left
///   broken, so a later crash could be anywhere.
/// * In the Vulkan loader: to give a name to an object it walks the list of all
///   devices without a lock.
/// * When many OpenGL contexts were closed at once.
///
/// One device that stays open until the program ends has none of that. The
/// names and OpenGL, which the engine does not use, stay off; `WGPU_DEBUG=1`
/// and `WGPU_BACKEND=gl` turn them on.
///
/// `WGPU_POWER_PREF=high` takes the fast GPU of a laptop, for a measurement.
pub fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
	static DEVICE: OnceLock<Option<(wgpu::Device, wgpu::Queue)>> = OnceLock::new();
	DEVICE.get_or_init(open).clone()
}

fn open() -> Option<(wgpu::Device, wgpu::Queue)> {
	let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
		backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
		flags: (wgpu::InstanceFlags::default() - wgpu::InstanceFlags::DEBUG).with_env(),
		..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
	});
	let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
		power_preference: wgpu::PowerPreference::from_env().unwrap_or_default(),
		..Default::default()
	}))
	.ok()?;
	pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
		label: Some("test device"),
		// For the measurements of the nodes, and for textures as a game has
		// them, where the adapter has it.
		required_features: adapter.features()
			& (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TEXTURE_COMPRESSION_BC),
		required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
		memory_hints: zenith_renderer::RenderSettings::default().memory_hints(),
		..Default::default()
	}))
	.ok()
}
