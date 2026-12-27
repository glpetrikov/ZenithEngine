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
