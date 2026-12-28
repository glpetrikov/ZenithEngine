# Films: pictures out of a world

`crates/zenith-film` and the command `zenith-cli film` turn a world into numbered
pictures. The clock is their own, so the same film gives the same files however long a
frame takes to draw. Why it is built this way is in the [renderer plan](renderer-plan.md),
stage 36.

## From the command line

```sh
# one frame of a camera
zenith-cli -p Sandbox/House film --camera "Camera Room" --samples 64 --out Film

# the shots of a file, as pictures and as light for the grading
zenith-cli -p Sandbox/House film cut.zenithfilm --format both --out Film --name house
```

It needs no window. The files are `<name>.0000.png` and `.exr`. If something is missing (a
camera, the graph of a camera, a model or a texture) it says what and ends with the exit
code 1. `--first 48 --last 95` films a part, to go on with a film: the world runs through
what is before.

## The file of a film

```json
{
  "World": "Worlds://world.zenith",
  "Size": [1920, 1080],
  "Fps": 24,
  "Samples": 16,
  "Shots": [
    { "Camera": "Camera Room", "From": 0, "To": 2.5 },
    { "Camera": "Camera Yard", "From": 2.5, "To": 4 }
  ]
}
```

| Field | What it is |
|---|---|
| `World` | the world, `Worlds://world.zenith` if left out |
| `Size`, `Fps` | 1920 x 1080 and 24 if left out |
| `Samples` | out of how many pictures a frame is made. 1: what the view shows, with its TAA and motion blur. More: they are taken out, and the edges and the motion are smooth by themselves; 16 is a good preview, 64 a film |
| `Shutter` | for what part of a frame the shutter is open, 0 to 1; 0.5 if left out. Needs more than one sample |
| `Tiles` | how many smaller pictures a side the frame is drawn as; 0 (if left out): as many as the GPU needs. The size has to be divisible by it |
| `WarmUp` | how many pictures of a camera are drawn before it is seen, 480 if left out: the exposure and the bounced light need them. Less begins sooner, and the light still moves in the first second |
| `Shots` | the cameras by the name of their entity, from when to when in seconds of the world. `To` is not in the shot any more |

What the command line says (`--size`, `--fps`, ...) counts more than the file.

A shot may begin before the one in front of it has ended (the same moment from two
cameras): the world starts anew and runs up to there.

## The two formats

- **PNG**: what is seen, 8 bits.
- **EXR**: the light, half floats, linear, exposed but in front of the tone mapping. White
  is 1 and a lamp is brighter. What the graph does after the tone mapping is not in it.

## From code

A host with a world of its own (an editor, a game with its systems) gives it to
`Recorder::new` with the schedule that draws it, and gets the frames one by one:

```rust
let film = Film::parse(&text)?;
let mut recorder = Recorder::new(world, render, &film)?.with_light(true);
let files = Files::new(folder, "shot", Format::Both)?;
recorder.record(0..recorder.len(), |frame| files.write(&frame))?;
```

To start the world anew it is restored from what `World::snapshot_bytes` saves: what is in
no registered component is gone then.

## Limits

- The command line knows the components of the renderer and the animation, not the
  scripts of a game.
- The files are the same byte by byte on one machine. Another GPU or driver may differ in
  the last bits.
- A film that goes on from a frame differs a little from one in a single run (0.1 of 255 in
  the house), as the passes that remember began elsewhere.
- The bounced light of a still room is not quite still. The recorder gives the probes more
  rays and a longer memory (`probes_per_frame`, `memory` of `zenith.light_probes`, unless
  the graph sets them); in the house about 1 of 255 is left over a second. The memory
  makes the light follow a slow change later, by up to 32 frames with 16 samples: set
  `memory` in the graph if that shows.
- Small highlights (leather, bronze) flicker a little from frame to frame with 16 samples;
  more samples make it less.
- Tiles do not make a picture free: all of it is in the memory of the GPU, 16 bytes a pixel,
  and in that of the computer.
- The effects of the screen that count in pixels see the smaller picture of a tile, so tiles
  of a few dozen pixels look different.
