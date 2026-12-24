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
3. Bench press is never named automatically. Its bar path looks like a squat: a
   36 cm stroke with 45 cm plates already passes as one. So a down-and-up path under
   1 plate *(1.2 before the second review)* is reported as "Squat or bench press: please choose" and is counted
   down, then up, until the owner chooses. There is no bench clip to test with.
   Chosen by hand it counts reps as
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

- **Start of a pull**: the last rest on the floor before the bar leaves it. A small
  rise followed by a long rest (over 2 seconds) belongs to no pull. Small is 25% of
  the pull or less, so that a tilt of the phone counts as small *(changed after the
  second review; a hitch still needs 10%)*.
- **One pull, one rep**: a new pull can start only after the bar came down at least
  half of the way it went up. A hitch in the middle of a pull is still one rep.
- **End of a deadlift rep**: the bar first comes back to within 10% of the pull's
  height above where it started. If it never does (blocks, a tilted camera, a bar
  that settles elsewhere), the rep ends where 95% of the lowering is done, as the
  October rule says, counting only up to the first rest of 1 second. What comes
  after that rest is never part of the rep.
- **Pull still going up when the clip ends**: not a rep, the same rule as for an
  unfinished squat on `main`. A pull that has reached the top counts, even when the
  clip ends before the bar comes down.
- **False pull** *(changed after the second review)*: a small hop within 1 second
  of a rep is the bar bouncing. When the plate size is known, a pull under 0.8 or
  over 3 plates is not one, as long as another pull is within those limits, so that
  a set of only high block pulls still counts. Then a pull under half of the tallest one that came back
  to the floor is not a rep. The usual height is the median of what is left of the
  pulls that came back; a pull outside 0.5 to 1.5 times that height is not a rep.
  When no pull came back to the floor, only the plate size judges.
- **Plate cut off by the top edge**: judged on the tracked path, not on the plate
  finder, which reports no cut-off plates. When the plate would reach above the top
  edge at the highest points of the path, a path that goes down and comes back is a
  squat. This is checked before the deadlift rule, because a squat first seen at the
  bottom looks like a deadlift. *(Changed after the second review:)* down and up
  by 1 plate or more is a squat; from 0.75 to 1 plate the app asks. A bar that rests
  for the first second and then goes up is a deadlift, whatever reaches the top edge
  later.
- **Squat or bench press** *(changed after the second review)*: both limits are 1
  plate (was 1.2): a real squat measured 1.13 to 1.17.
- **A deadlift rests first** *(changed after the second review)*: only a path whose
  first second is still can be named a deadlift, so that a squat first seen at the
  bottom is not. All durations are in seconds, whatever the frame rate.
- **Finding the bar**: only movement that was seen on the way counts: straight up or
  down, no step more than half of it. The first such movement about as long as the
  longest one is the first rep, and the seed goes where the bar came to rest before it:
  on the floor, or after the walk out of the rack. If it was not seen resting, the seed
  goes where the plate is first seen. A start by the app at 2 s or later always says
  "Counting starts at 0:11.7. Earlier reps are not included."
- **After tracking, the reps name the lift**: the usual rep of the whole path decides, so
  that walking out, putting the bar back and picking up the phone do not. A path that
  first goes up without a second of rest may be a deadlift or a squat first seen at the
  bottom: the reps then name nothing, and only a plate cut off by the top edge does.
- **A slip of the tracked point** for a few frames does not end a rep when the lift is
  chosen or named. Without a lift it still does, as on `main` (goal 5).
- **Changing the lift after tracking** counts the reps again and marks the files and
  the overlay video as out of date, like a changed calibration. It is not possible
  while a job runs.
- **The lift and who chose it** (person or app) are always saved in `.run.json`,
  also for runs with a manual seed.

## Known limits

The person can always choose the lift by hand, in the app or with `--lift`.

- **A phone movement about as big as the pull** (445 px against 300) that never
  comes back is counted as a pull: it looks like a clip that ends at the lockout.
  Choosing the lift does not remove this rep.
- **A squat first seen paused at the bottom** (still for 1 second or more), with
  the plate inside the picture, reads as a deadlift. Choose Squat.
- **A deadlift set not first seen at rest on the floor** can read as a squat: when it
  is first seen at the lockout, or when its plate reaches the top edge. Choose Deadlift.
- **The plate leaves the picture at the top between reps**: the tracker then loses the
  bar, and nothing says that reps are missing. In automatic mode two older clips count
  0 of 5 and 1 of 5 reps for this reason. Film with the whole plate in the picture, or
  start by hand.
- **The result depends on where the sampling starts.** The finder looks at every 4th
  frame, from the first one. Started from the 2nd, 3rd or 4th frame instead, only two of
  the eight clips always give the same lift and number of reps. In the others the first
  rep of a squat can be missed (the app says from when it counts), a deadlift can get
  one false rep, and the two clips that lose the bar give other reps and can get
  another lift.
- **Picking up the phone can add a false rep** at the end of a clip: the picture moves,
  not the bar. This happens in two older clips.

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
- A made-up bench path chosen as Bench counts its reps; left on automatic the app
  asks to choose.
- Made-up deadlift paths: touch-and-go, a bouncing drop, a hitch, blocks, a deficit,
  a bar that settles 19% lower (n4), a slow camera drift, a small rise long before
  the pull, a phone movement larger than the pull.
- Tests from recorded paths, not videos: the clips show a face and stay private.
- `groundtruth` acceptance on v5 to v8 stays open. The owner has to label them.

## Decided by the owner (24 December 2026)

- Merge when n1, n3, n4 and n6 give the right lift and reps and tracking on v1 to v4
  is unchanged. The docs say that it is not checked against hand labels yet.
- Bench press by hand is fine, marked as not tested on real video.
- The December deadlift clips may be used in the guide, pixelated only. The
  originals never leave the owner's drive and never enter the repository.
