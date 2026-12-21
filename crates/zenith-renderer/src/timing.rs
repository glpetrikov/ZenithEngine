//! How long the GPU spends in each node of the graphs.
//!
//! Off by default: a host that wants the numbers puts [`GpuTimings`] in the
//! world. The device needs `TIMESTAMP_QUERY` (the renderer asks for it when
//! the adapter has it); without it there are no numbers.
//!
//! A mark (an empty compute pass that writes a timestamp) is put before the
//! first node of a graph and after each node; the time of a node is the step
//! between two marks. The GPU may run neighboring passes at the same time, so
//! the share of each node is approximate. The marks are read back without
//! waiting for the GPU, so not every frame is measured.

use std::sync::{Arc, Mutex};

use bevy_ecs::resource::Resource;

/// The most marks of one frame.
const MARKS: u32 = 256;
const BYTES: u64 = MARKS as u64 * 8;

#[derive(Default)]
struct State {
	/// A buffer the queries are resolved into and one that is mapped.
	gpu: Option<(wgpu::QuerySet, wgpu::Buffer, wgpu::Buffer)>,
	/// The staging buffer is being mapped: this frame is not measured.
	busy: bool,
	/// The sum of the milliseconds of each node, in the order first seen.
	totals: Vec<(String, f64)>,
	/// The number of frames in the sums.
	frames: u32,
}

/// The times of the nodes, a resource of the world.
#[derive(Resource, Clone, Default)]
pub struct GpuTimings(Arc<Mutex<State>>);

impl GpuTimings {
	/// The mean milliseconds of each node over the frames measured since the
	/// last [`reset`](Self::reset), in the order the nodes run.
	pub fn averages(&self) -> Vec<(String, f64)> {
		self.0.lock().map_or_else(
			|_| Vec::new(),
			|state| {
				let frames = f64::from(state.frames.max(1));
				state
					.totals
					.iter()
					.map(|(label, total)| (label.clone(), total / frames))
					.collect()
			},
		)
	}

	/// The number of frames measured since the last reset.
	pub fn frames(&self) -> u32 {
		self.0.lock().map_or(0, |state| state.frames)
	}

	pub fn reset(&self) {
		if let Ok(mut state) = self.0.lock() {
			state.totals.clear();
			state.frames = 0;
		}
	}

	/// Starts the marks of a frame. `None`: the device cannot, or the frame
	/// before is still being read.
	pub(crate) fn recorder(&self, device: &wgpu::Device) -> Option<Recorder> {
		if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
			return None;
		}
		let mut state = self.0.lock().ok()?;
		if state.busy {
			return None;
		}
		let (queries, resolve, staging) = state.gpu.get_or_insert_with(|| {
			let buffer = |label, usage| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some(label),
					size: BYTES,
					usage,
					mapped_at_creation: false,
				})
			};
			(
				device.create_query_set(&wgpu::QuerySetDescriptor {
					label: Some("Zenith Timings"),
					ty: wgpu::QueryType::Timestamp,
					count: MARKS,
				}),
				buffer(
					"Zenith Timings Resolve",
					wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
				),
				buffer(
					"Zenith Timings Staging",
					wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
				),
			)
		});
		let (queries, resolve, staging) = (queries.clone(), resolve.clone(), staging.clone());
		drop(state);
		Some(Recorder {
			queries,
			resolve,
			staging,
			marks: 0,
			steps: Vec::new(),
		})
	}

	/// Reads the marks of a frame after its commands were submitted.
	pub(crate) fn read(&self, recorder: Recorder, period: f32) {
		if recorder.steps.is_empty() {
			return;
		}
		if let Ok(mut state) = self.0.lock() {
			state.busy = true;
		}
		let shared = Arc::clone(&self.0);
		let Recorder { staging, steps, .. } = recorder;
		let mapped = staging.clone();
		staging.map_async(wgpu::MapMode::Read, .., move |result| {
			let Ok(mut state) = shared.lock() else {
				return;
			};
			state.busy = false;
			if result.is_err() {
				return;
			}
			if let Ok(range) = mapped.slice(..).get_mapped_range() {
				let tick = |mark: u32| {
					let at = mark as usize * 8;
					range
						.get(at..at + 8)
						.and_then(|bytes| bytes.try_into().ok())
						.map_or(0, u64::from_le_bytes)
				};
				for (label, end) in &steps {
					let ticks = tick(*end).saturating_sub(tick(*end - 1));
					#[allow(clippy::cast_precision_loss)] // a frame is far below 2^52 ticks
					let millis = ticks as f64 * f64::from(period) / 1.0e6;
					match state.totals.iter_mut().find(|(name, _)| name == label) {
						Some((_, total)) => *total += millis,
						None => state.totals.push((label.clone(), millis)),
					}
				}
				state.frames += 1;
			}
			mapped.unmap();
		});
	}
}

/// The marks of the frame being recorded.
pub struct Recorder {
	queries: wgpu::QuerySet,
	resolve: wgpu::Buffer,
	staging: wgpu::Buffer,
	marks: u32,
	/// The label of each node timed and the mark that ends it.
	steps: Vec<(String, u32)>,
}

impl Recorder {
	fn write(&mut self, encoder: &mut wgpu::CommandEncoder) -> Option<u32> {
		let mark = self.marks;
		if mark >= MARKS {
			return None;
		}
		drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
			label: Some("Zenith Timing Mark"),
			timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
				query_set: &self.queries,
				beginning_of_pass_write_index: None,
				end_of_pass_write_index: Some(mark),
			}),
		}));
		self.marks += 1;
		Some(mark)
	}

	/// The mark before the first node of a graph.
	pub(crate) fn start(&mut self, encoder: &mut wgpu::CommandEncoder) {
		self.write(encoder);
	}

	/// The mark after the node `label`.
	pub(crate) fn end(&mut self, encoder: &mut wgpu::CommandEncoder, label: &str) {
		if let Some(mark) = self.write(encoder)
			&& mark > 0
		{
			self.steps.push((label.to_owned(), mark));
		}
	}

	/// Copies the marks into the buffer that is mapped, before the submit.
	pub(crate) fn resolve(&self, encoder: &mut wgpu::CommandEncoder) {
		if self.marks > 0 {
			encoder.resolve_query_set(&self.queries, 0..self.marks, &self.resolve, 0);
			encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.staging, 0, BYTES);
		}
	}
}
