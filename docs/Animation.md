# Skeletal animation: how to use it

What `crates/zenith-animation` can do and how it is set from code and data files.
Why it is built this way is in the [renderer plan](renderer-plan.md), "Skeletal
animation". There is no editor for it yet.

**Directions.** A model faces +z, +y is up, +x is its left. A turn is positive to
the left. Lengths are meters, times seconds, angles degrees.

## What is played: `Animator`

An entity with a `Model` whose file has a skin gets an `Animator`. Its layers are
mixed from the first up; each covers what is under it.

```json
"zenith_engine.animator": {
  "RootMotion": true,
  "Layers": [
    { "Clip": "Walk" },
    { "Clip": "Wave", "Mask": [{ "joint": "Spine", "over": 4 }], "WeightFade": 0.3 }
  ]
}
```

| Field of a layer | What it does |
|---|---|
| `Clip`, `Source` | the clip, and the model it is in if that is another one |
| `Motion` | clips mixed by parameters, instead of `Clip` (see below) |
| `Weight`, `WeightFade` | how much it covers, and in how many seconds it gets to a new `Weight` |
| `Speed`, `Looping` | under 0 is backwards; without looping it stops at the last pose |
| `Fade` | seconds to go over to another clip; an empty `Clip` lets the layer go |
| `InStep` | another clip goes on with the foot that is down |
| `Mask` | the joints it moves, with all that hangs on them; empty is all |
| `ModelSpace` | the joints keep the turns they have in the clip, whatever the joints under them do |
| `Additive` | the difference from the first pose is added instead |

## The legs do one thing, the arms another

- **The border.** `"Mask": [{ "joint": "Spine", "over": 4 }]` takes the spine and all
  above it, and the weight grows over four joints: a quarter, a half, three
  quarters, all. The waist bends along the whole spine. `"weight": 0` takes a part
  out again (`["Spine", { "joint": "Neck", "weight": 0 }]`); a name alone is the
  whole joint at once.
- **On and off.** `Weight` goes to its value in `WeightFade` seconds, and clearing
  `Clip` fades out in `Fade` seconds. Both work in the middle of a step.
- **A chest that aims.** With `ModelSpace` the hips that swing under it do not turn
  it. Without it the arms go with the body, which is right for a wave.
- **The body turns to a target** with an `Aim` goal of the component `Ik`: `Chain` are
  the joints that turn, each with its share, `Yaw` and `Pitch` how far, `Time` how
  fast. The legs do not know about it. A target behind the back stays on the side
  it was on until it is clearly on the other one, and a target that is gone is let
  go in `Fade` seconds.

```rust
let look = Goal::aim("Head", [("Spine", 1.0), ("Spine1", 1.0), ("Neck", 1.0), ("Head", 2.0)],
    Target::Named("Player".into()));
```

Goals are met one after the other: put the aim before the hands that hold something.

## Going

**`Motion` mixes clips by parameters** (`Animator::set("Speed", 2.0)`):

```json
"Motion": { "line": { "parameter": "Speed", "points": [
  { "at": 0.0, "clip": "Idle" }, { "at": 1.5, "clip": "Walk" }, { "at": 4.0, "clip": "Run" } ] } }

"Motion": { "plane": { "parameters": ["MoveX", "MoveZ"], "directional": true, "smooth": 0.1, "points": [
  { "at": [0, 0], "clip": "Idle" }, { "at": [0, 1.5], "clip": "Walk" }, { "at": [1.2, 0], "clip": "WalkLeft" } ] } }
```

- **The steps fit.** Where each foot comes down is found in the clips themselves, and
  they are played so that it is at the same time in all of them. When the search is
  wrong for a clip, `"steps": [0.0, 0.5]` says it: seconds at which the left and the
  right foot come down. The feet are found by their names; `Animator.Feet` names them.
- `MatchSpeed` of a layer is the parameter with the speed in meters a second: the
  clip is played as fast as its steps need to be, 0.4 to 2.5 times its own speed.
- `MatchTurn` is the parameter with the angle that is left to turn on the spot:
  90 degrees in the clip become 70 or 120, and it ends where it should.
- **Root motion** (`RootMotion`) takes the way of the hips over the ground out of the
  clip and gives it to the entity. Of a clip that is a cycle only the even way is
  taken: how the hips swing on it stays in the clip, and a camera on the entity does
  not swing along.

**`Locomotion`** turns what a game wants into those parameters. The game writes
`Velocity` (world, meters a second) and `Facing` (a direction, or nothing: where it
goes); these parameters of the `Animator` follow without jumps:

| Parameter | |
|---|---|
| `Speed`, `MoveX`, `MoveZ` | how fast it goes, and to its left and its front |
| `Moving` | 1 while it is wanted to go: start and stop clips are chosen by it |
| `Turn`, `Turning` | how far it has to turn, and 1 while that is to be done on the spot |

`Drive` says what moves the entity: `Clips` (root motion; no foot slides), `Velocity`
(exactly as wanted; the clips fit by `MatchSpeed`) or `Nothing` (physics does, and
reads `AnimatorState::root_motion`). `FollowGround` keeps it on the ground without
physics.

## Standing on the ground

`Footing` puts the feet on slopes and steps: a foot in the air is lifted before it gets
to a step, a foot on the ground stays where it came down, the hips go as low as the
lower foot needs them. It asks the resource `Ground`, which the game gives:

```rust
world.insert_resource(Ground::new(move |ray| {
    // straight down from `ray.from`, `ray.reach` meters: physics, or a height map
    heights.at(ray.from.x, ray.from.z).map(|(position, normal)| GroundHit { position, normal })
}));
```

There is no physics in the engine yet, so nothing does that by itself. Set
`Footing.Weight` to 0 while the body jumps.

## States

A `.zenithanimator` file says which states a body goes through and what leads from one
to another. It is JSON like the other assets (`uuid`, `type`, `version`), and
`Animator.Graph` is its id. A whole one, with walking, turning, aiming and waving, is
[person.zenithanimator](../crates/zenith-animation/tests/data/person.zenithanimator).

```json
{
  "uuid": "01985f3c-7a10-7c3e-9b52-3a61c0a7e001", "type": "animator", "version": 1,
  "parameters": [{ "name": "Speed" }, { "name": "Moving", "kind": "bool" }, { "name": "Wave", "kind": "trigger" }],
  "masks": { "upper body": [{ "joint": "Spine", "over": 4 }] },
  "events": [{ "clip": "Walk", "time": 0.5, "name": "right foot" }],
  "layers": [
    { "name": "Body",
      "states": [
        { "name": "Idle", "motion": "Idle" },
        { "name": "Go", "motion": { "line": { "parameter": "Speed", "points": [
            { "at": 1.5, "clip": "Walk" }, { "at": 4, "clip": "Run" }] } }, "match_speed": "Speed" }
      ],
      "transitions": [
        { "from": "Idle", "to": "Go", "when": [{ "parameter": "Moving" }], "fade": 0.25 },
        { "from": "Go", "to": "Idle", "when": [{ "parameter": "Speed", "less": 0.1 }] }
      ] },
    { "name": "Arms", "mask": "upper body",
      "states": [{ "name": "Free" }, { "name": "Wave", "motion": "Wave", "looping": false }],
      "transitions": [
        { "to": "Wave", "when": [{ "parameter": "Wave" }] },
        { "from": "Wave", "to": "Free", "when": [{ "parameter": "@left", "less": 0.2 }] }
      ] }
  ]
}
```

- **Layers** have the fields of those of the `Animator`, in small letters:
  `mask` (a name from `masks`, or joints), `weight`, `weight_fade`, `additive`,
  `model_space`; `weight_parameter` is multiplied with the weight.
- **A state** has a `motion` (a name, an object with a `clip` and what else is said of
  it, a `line` or a `plane`), `speed`, `speed_parameter`, `looping`, `match_speed`,
  `match_turn`. Without a motion the layers under it are seen.
- **A transition** is taken when all of `when` hold; the first in the list wins. Without
  `from` it leads from any state (`again`: also from its own). `fade` is in seconds,
  `in_step` goes on with the same foot, `"interrupt": false` lets nothing lead away
  while the new state fades in.
- **A condition** has `greater`, `less` (both: between) or `is`; alone it asks whether
  the parameter is on. `@time` is how long the state is there, `@phase` how far its
  clip is (0 to 1), `@left` how many seconds are left of it.
- **A trigger** (`Animator::trigger`) stays on until a transition uses it up.
- `AnimatorState::state("Body")` tells where it is.

**A file that is saved is played at once**, about half a second later: a state that is
still there goes on where it was. A file with an error changes nothing, and the log
says all that is wrong in it: a state that is not there, a parameter that is not
declared, a field with a wrong name.

An editor will change this same file. States and transitions keep what it puts into
`editor` (the place of a box), and what the engine does not know is written back.

## Values and moments of a clip

`Tracks` of the `Animator`, or `tracks` of a `.zenithanimator` file:

```json
"tracks": [
  { "clip": "Walk", "name": "Dust", "keys": [[0.0, 0], [0.5, 1], [1.0, 0]], "above": 0.5 },
  { "clip": "Reload", "name": "Grip", "keys": [[0.0, 1], [0.4, 0], [1.1, 0], [1.3, 1]] },
  { "clip": "Cast", "name": "Glow", "keys": [[0.0, [1, 0.5, 0.2]], [0.8, [4, 2, 1]]], "step": true }
]
```

A value is a number or up to four, a `rotation` is a quaternion, with `step` it stays
until the next key. `AnimatorState::track("Dust")` gives it, mixed as the poses are. With
`above` the moment it gets over the number is an event, and the moment it gets back is
one with `on: false`. `WeightTrack` of a goal and of `Footing` takes the weight from a
track: the clip says when the hand holds on.

A moment alone is an event: `events` of the file (`clip`, `time`, `name`). The systems of
the game read both from the resource `AnimationEvents`.

## Things in the hands

- `AttachTo` on a child of the animated entity holds it at a `Joint`, `Position` and
  `Rotation` away from it along the axes of the joint. Its scale stays its own.
- The other hand holds it too with a goal whose target is
  `Target::Joint { joint, offset }`: a place at a joint of the same body.

## Clips of another skeleton

A model can play the clips of another one: `Source` of a layer or a clip names the model
they are in. Joints of the same name move alike. For other names and proportions a
`.zenithretarget` file says which joint is which:

```json
{
  "uuid": "0191d7a0-0000-7000-8000-000000000002",
  "type": "retarget",
  "version": 1,
  "name": "Mixamo to ours",
  "strip": "mixamorig:",
  "joints": [
    { "from": "Hips", "to": "pelvis" },
    { "from": "LeftUpLeg", "to": "thigh_l" },
    { "from": "Jaw", "to": "jaw", "moves": true }
  ]
}
```

`from` is a joint of the model with the clips, `to` one of the model that moves. What is
not in the table is matched by its name, without what `strip` says. `Retarget` next to
`Source` names the file; a `.zenithanimator` has `source` and `retarget` once for all its
clips. The clips are made when they are first played, and again when the table is saved.

- The turns are carried over in the space of the model. The axes of the joints, the pose
  at rest (arms out or half down) and joints that only one of the two has do not matter.
- The hips go as much further as the legs are longer, and so does the root motion. The
  feet are where they belong: they stand as still as in the clip. `plant_feet: false`
  turns that off.
- The other joints keep the lengths of the model that moves; `moves` lets one slide.
- Both models have to face +z, and both have to be one kind of body: a dog does not walk
  as a person. Hands that touch each other or a thing in the clip may miss by what the
  arms differ; a goal (`Ik`) puts them back.

## Smaller clips

The clips lose the keys that are not missed when they are loaded. What counts is how far
the skin is from where it was, in the space of the model: 1 mm, 10 cm from a joint. The
hips have less room than a finger, because the feet hang on them. Two thirds of the keys
of the clips of the tests go. `RigCache::set_tolerance` changes it, also for single
joints (`Tolerance::joints`): a hand that holds something needs more, and with it all
that is above it. `RigCache::keys` tells how many were there and are left.

## Far away

Two things get cheaper with the distance, each on its own.

- The mesh: the levels of a model (`Name_LOD0`, `Name_LOD1`) turn into each other pixel
  by pixel in `RenderSettings::lod_fade` seconds (0.3). Only then are both drawn. After a
  cut of the camera, and while the time stands still, the change is made at once.
- The pose: the resource `AnimationLod` says by the size on the screen how often the pose
  is made and whether the small joints (fingers, the jaw, helpers of the skin) and the goals
  are done. The time, the events and the root motion go on in every frame, so a game does
  not depend on the camera. Between two poses the GPU has nothing to do either.

| Share of the height | Pose | Small joints | Goals and feet |
|---|---|---|---|
| over 0.15 | each frame | yes | yes |
| under 0.15 | each frame | at rest | yes |
| under 0.08 | every 2nd | at rest | yes |
| under 0.04 | every 4th | at rest | yes |
| under 0.02 | every 8th | at rest | no |

All joints can still be asked for and held on to: those that are left out stand as they do
at rest. The camera that sees a body best counts. A body behind the camera is as large as
one in front of it: its shadow may be in sight. `AnimationLod::off()` does all the work for
each body, for a film.

## Seeing what it does

`AnimationDebug(Show { .. })` draws over all bodies, the component `ShowAnimation(Show { .. })`
over one: the bones, the axes of the joints (x red, y green, z blue), their names, the goals
(the greener, the more of it is met) with the feet (a red ring while a foot stands locked),
and as text the layers with their state and weight, their clips with time and share, and
what is saved because the body is far away. The lines go through `DebugDraw`, so the graph of
the view needs the node `zenith.lines`, as both built-in ones have it. The same text without a
picture is `AnimatorState::describe()`.

## What of ozz is there

| Of ozz-animation (C++) | Here | Test |
|---|---|---|
| sampling of clips | the library, `ozz.rs` | `a_clip_moves_the_bones_with_the_time` |
| blending | the library, by layer and motion | `a_new_clip_fades_in` |
| partial blending (weights of joints) | the library; the masks are ours | `a_layer_covers_only_its_mask`, `a_soft_border_grows_along_the_spine` |
| additive blending | the library | `an_additive_layer_goes_on_top` |
| additive clips from others (builder) | ours, `clip.rs` | `a_clip_can_be_added_to_another_pose` |
| local to model, from one joint on | the library | all that read a joint |
| two-bone IK | the library | `a_joint_reaches_for_an_entity_and_looks_at_it`, `a_foot_on_a_stone_bends_the_knee` |
| aim IK | the library for one joint; the chain with its limits is ours | `the_body_turns_to_a_target_while_the_legs_walk_on` |
| foot planting (a sample of ozz) | ours, `footing.rs` | `a_body_climbs_stairs`, `a_foot_lies_on_a_slope` |
| animation optimizer (tolerance by hierarchy) | ours, `thin.rs`: the result is measured | `a_clip_gets_smaller_and_stays_as_exact_as_asked` |
| motion extractor | ours, `clip.rs`: a cycle goes on evenly | `a_walk_goes_to_the_entity_and_the_rest_stays` |
| motion blending | ours: a plain mean. The job of ozz keeps the length of the way, and the feet slide between two directions | `between_a_walk_and_a_run_the_feet_do_not_slide` |
| user tracks: 1 to 4 numbers, quaternions, steps | the library; the builder is ours | `a_clip_has_values_of_its_own` |
| triggering on tracks | the library | the same |
| track optimizer | not needed: they are written by hand | |
| attaching to joints (a sample of ozz) | ours, `attach.rs` | `a_thing_hangs_on_a_joint` |
| skinning job | not used: the GPU does it, in the renderer | `skinning` of the renderer |
| many skeletons on many threads | ours, over the threads of `bevy_ecs` | `many_bodies_on_all_threads_are_as_one_alone` |
| builders of skeletons and clips | ours: the archive is written in memory | `ozz.rs` |
| `gltf2ozz`, `fbx2ozz` | not needed: glTF is imported by the renderer; FBX goes through Blender | |
| clips read in parts from a disk, 16-bit places | not there: a clip is whole in memory. The places of what carries the body stay exact | `a_long_walk_goes_in_small_steps` |

The Rust library (0.12) has what runs, and nothing of what prepares: no optimizer, no
builders, no motion extractor, no importers. What is needed of that is written here, as
the table says; nothing is left that a game would miss. Its frames for jumping in long
clips (`iframes`) are not written: a jump to the middle reads the keys before it.
