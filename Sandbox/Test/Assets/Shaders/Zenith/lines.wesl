// zenith-shader: Zenith/lines 4
// Lines with a color each (`DebugDraw`, and the grid, the gizmos and the outline
// of the editor). The positions are relative to the camera.
//
// A line is a strip a bit wider and longer than it is, and fades out over its
// last pixel: it is smooth without multisampling. Its ends are round, so the lines
// of a thick one that turns leave no gap at the corner. The jitter of temporal anti-aliasing is
// left out, as the lines are drawn after it.

import package::Zenith::common::Camera;

@group(0) @binding(0) var<uniform> camera: Camera;

struct Line {
	@location(0) start: vec3<f32>,
	@location(1) end: vec3<f32>,
	@location(2) color: vec4<f32>,
	// In pixels.
	@location(3) width: f32,
	// 1: the line lies in a level plane and is hidden by a surface in the same
	// plane, 0: it is not.
	@location(4) sunk: f32,
}

struct VertexOutput {
	@builtin(position) clip: vec4<f32>,
	@location(0) color: vec4<f32>,
	// Pixels from the start of the line: along it, and to its side.
	@location(1) @interpolate(linear) at: vec2<f32>,
	// Half its width, and its length.
	@location(2) @interpolate(flat) size: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, line: Line) -> VertexOutput {
	var out: VertexOutput;
	out.color = line.color;
	let half_width = line.width * 0.5;
	let start = camera.proj * camera.view * vec4<f32>(line.start, 1.0);
	let end = camera.proj * camera.view * vec4<f32>(line.end, 1.0);
	// How far the ends are in front of the near plane. What is behind it is cut
	// off, as it has no place on the screen.
	let before = start.w - start.z;
	let after = end.w - end.z;
	if (before <= 0.0 && after <= 0.0) {
		out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
		return out;
	}
	var a = start;
	var b = end;
	if (before < 0.0) {
		a = mix(start, end, before / (before - after) * 1.0001);
	}
	if (after < 0.0) {
		b = mix(end, start, after / (after - before) * 1.0001);
	}
	let half_size = camera.viewport.xy * 0.5;
	let way = (b.xy / b.w - a.xy / a.w) * half_size;
	let distance = length(way);
	let along = select(vec2<f32>(1.0, 0.0), way / max(distance, 1e-6), distance > 1e-4);
	let side = select(-1.0, 1.0, (index & 1u) == 1u);
	let reach = half_width + 1.0;
	let past = select(-reach, reach, index >= 2u);
	out.clip = select(a, b, index >= 2u);
	let away = (vec2<f32>(-along.y, along.x) * side * reach + along * past) / half_size;
	out.clip = vec4<f32>(out.clip.xy + away * out.clip.w, out.clip.zw);
	// The depth of a floor changes from a pixel to the next, the more the farther
	// it is and the lower the eye. The line goes under it by the pixels to its side
	// and the one of the jitter, or the two would fight for the pixels.
	let height = max(abs(line.start.y), 0.05);
	let step = select(out.clip.w / (camera.proj[1].y * half_size.y * height), 0.0, camera.proj[3].w == 1.0);
	out.clip.z *= 1.0 - line.sunk * min(0.0005 + step * (reach + 1.0), 0.5);
	out.at = vec2<f32>(select(0.0, distance, index >= 2u) + past, side * reach);
	out.size = vec2<f32>(half_width, distance);
	return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
	let from_line = length(vec2<f32>(in.at.x - clamp(in.at.x, 0.0, in.size.y), in.at.y));
	let there = clamp(in.size.x + 0.5 - from_line, 0.0, 1.0);
	return vec4<f32>(in.color.rgb, in.color.a * there);
}
