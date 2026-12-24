# Naming the lift, deadlift and bench press, and a guide with videos

Date: 2026-12-24. Continues `2026-10-28-auto-lift-detection-design.md`, which the
owner approved. The owner asked for this work and is asleep: "use other agents to
judge your calls". Every decision below is the agent's call unless it says owner.

## Intent

The owner films squats, bench press and deadlifts. The app should know which lift
it is looking at, count its reps correctly, and explain itself: a clear guide for
the app and the command line, with videos on the website.

## Evidence (new clips, 24 December 2026, kept out of the repository)

| Clip | Really | Branch today |
|---|---|---|
| n1 | squat, 2 reps | 2 reps, lift unknown |
| n3 | squat, 2 reps | 2 reps, lift unknown |
| n4 | deadlift, 1 rep | deadlift, 1 rep, ends 4 s late |
| n6 | deadlift, 1 rep | deadlift, 2 reps |

Both deadlift errors come from the end of the clip, when the lifter picks up the
phone and the whole picture moves. In both squats the plate is cut off by the top
edge while the lifter stands.

## Goals

1. The lift can always be chosen by hand: Squat, Bench press or Deadlift, in the
   app and with `--lift` on the command line. It wins over the automatic answer and
   can be changed after tracking; reps are then counted again without tracking.
2. Squat and deadlift are named automatically. When unsure the app says so and asks.
3. Bench press is never named automatically. Its bar path looks like a shallow
   squat and there is no bench clip to test with. Chosen by hand it counts reps as
   a squat does (down, then up). The guide says that this is untested on real video.
4. A deadlift rep ends when the bar is back on the floor. Moving the phone
   afterwards adds no rep and does not make the last one longer.
5. All results without a chosen or detected lift stay as they are on `main`.
6. The guide teaches: what each lift needs when filming, how to choose or correct
   the lift, how reps are counted for each, app and command line.

## Non-goals

- No pose detection, no trained model, no camera-motion compensation.
- Failed reps and points of attention: separate design, waiting for the owner.

## Rules

- **End of a deadlift rep**: the floor height is where the pull started. The rep
  ends when the bar first comes back to within 10% of the pull's height above it.
  Going below the floor is never part of a rep.
- **False pull**: a pull shorter than half of the median pull is not a rep. With a
  single pull there is nothing to compare, so it counts.
- **Plate cut off by the edge**: a track that goes down at least 0.75 plate and
  comes back, but starts or ends with the plate partly outside the picture, is a
  squat; the distance is measured on frames where the whole plate is visible.

## Approaches

- A. Finish the approved branch and add the choice by hand. **Picked**: the plate
  finder, the proposal and the deadlift rules exist and have tests.
- B. Only the choice by hand, on `main`, without automatic naming. Smaller, but
  throws away the approved work, and the owner asked for the app to identify lifts.
- C. A small trained model that looks at the picture. Would handle bench press, but
  needs many labelled clips and breaks the rule that the core has no dependencies.

## How we know it works

- n1, n3, n4 and n6 give the lift and the number of reps in the table above, and
  v1 to v4 give the same tracking as before.
- A made-up bench path chosen as Bench counts its reps; left on automatic it stays
  "unknown".
- Tests from recorded paths, not videos: the clips show a face and stay private.
- `groundtruth` acceptance on v5 to v8 stays open. The owner has to label them.

## What the owner decides

- Merging. The October design makes the owner's labels the acceptance test, so the
  pull request is left open.
- Putting any deadlift video on the website. It would be new footage of the owner.
