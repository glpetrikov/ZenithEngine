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
