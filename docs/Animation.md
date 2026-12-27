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
- `MatchTurn` is the parameter with the angle a clip that turns on the spot has to
  turn by: 90 degrees in the clip become 70 or 120.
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
