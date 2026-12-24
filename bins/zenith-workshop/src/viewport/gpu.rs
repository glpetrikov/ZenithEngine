//! The GPU the viewport draws with. It is the engine's own device, apart
//! from the one GPUI draws the UI with: GPUI 0.3 cannot share its device.

use zenith_renderer::{RenderSettings, wgpu};

/// The format the viewport draws in. GPUI takes images as BGRA bytes, so
/// the pixels are handed over without swapping channels.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// Opens a device without a window. `None` if there is no GPU to draw with.
pub fn open() -> Option<(wgpu::Device, wgpu::Queue)> {
	let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
	let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
		power_preference: wgpu::PowerPreference::HighPerformance,
		..Default::default()
	}))
	.ok()?;
	let info = adapter.get_info();
	eprintln!("viewport GPU: {} ({:?})", info.name, info.backend);
	let wanted = wgpu::Features::all_webgpu_mask();
	pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
		label: Some("Zenith Viewport Device"),
		required_features: wanted & adapter.features(),
		required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
		memory_hints: RenderSettings::default().memory_hints(),
		..Default::default()
	}))
	.ok()
}
