# One card that says what to do

Approved by the owner on 24 December 2026, from a clickable mock-up.

## Why

The app spreads its messages over the banner, the Guide card, the Status card,
Events and the status bar. Errors appear as raw text ("ffprobe not found on
PATH"). After a calibration the banner starts again at "0 of 2 points placed".

## What

**One card**, always at the top of the right-hand panel, with one of five kinds:
Your turn, Working, Check this, Stopped, Done. It holds a title, one or two
sentences, optional numbered steps, buttons, and the raw error text folded away
under "Technical message".

**A step strip** of fixed height between toolbar and video: Bar, Scale, Track,
Results. A finished step has a check mark, the current one is highlighted in the
colour of the card's kind, a skipped scale says "Scale skipped".

**The timeline** marks where the bar was lost.

The card replaces the banner strip, the Guide card, the notes at the top of
Results and the red text in the status bar. Status and Events stay, folded,
under "Technical details". The picture never moves because of a message.

If several things need a look, the most important one is the card and the others
are listed under it as "Also check", each with its button. No problem is hidden.

## Messages

| When | Kind | Title | Text | Buttons |
|---|---|---|---|---|
| No video | Your turn | Open a video of your set | Film from the side, with the end of the bar in the picture. | Open video… |
| ffmpeg missing | Stopped | This video can't be opened yet | The app needs ffmpeg to read videos, and it can't find it on this computer. | Try again; Copy command (macOS `brew install ffmpeg`, Linux `sudo apt install ffmpeg`) |
| File has no video | Stopped | There is no video in this file | Choose an MP4, MOV, MKV, AVI or WebM file. | Open another video |
| Any other open failure | Stopped | This video can't be opened | The file may be damaged or still being copied. | Try again; Open another video |
| A picture can't be read | Check this | The picture at 0:02.0 can't be read | The rest of the video may be fine. | Go to the next picture |
| Clicked too early | Check this | This picture is still loading | Click again when it shows. | |
| Searching the bar | Working | Looking for your bar | You can also click the end of the bar yourself. | Cancel |
| Bar found | Your turn | Is this your bar? | Look at the marker in the video. | Yes, that's my bar; Not the bar |
| Bar found, not in view | Your turn | The app found a bar | Look at it before you confirm. | Show the bar; Not the bar |
| No bar found | Your turn | Click the end of your bar | The app looked for a moving plate and found none. | Search again |
| Lift not clear | Your turn | Which lift is this? | Squat and bench press go down first, a deadlift goes up first. | Squat; Bench press; Deadlift |
| Scale, first click | Your turn | Click the top edge of the plate | Two clicks on the plate turn pixels into metres. | Skip, use px/s |
| Scale, second click | Your turn | Now click the bottom edge | The top edge is set. Click straight below it. | Undo first click |
| Clicks too close | Check this | These two clicks are too close | Click two opposite edges of the plate. | |
| Scale set | Done | Scale set: 0.450 m is 134 px | The line should touch both edges of the plate. | Track the set; Measure again |
| Bar set, no scale | Your turn | Set the scale or start tracking | Without a scale, speeds are in pixels. | Set the scale; Track the set |
| Tracking | Working | 3 reps so far | The app follows the bar to the end of the video and saves the files by itself. | Pause; Finish here |
| Paused by the person | Your turn | Tracking is paused | Everything so far is kept. | Go on; Finish here |
| Bar lost | Check this | The bar is lost at 0:07 | The app can't see the plate any more. Everything before 0:07 is kept. Steps: click the end of the bar, tracking goes on from there; can't see the bar? let the app search on. | Search on; Finish here |
| Tracking failed | Stopped | Tracking stopped at 0:07 | The video could not be read any further. | Track again |
| Files being written | Working | Saving your files | Your results are ready below. | |
| Files can't be written | Stopped | The files were not saved | You don't have permission to write in this folder (or: The disk is full; or: Something went wrong while writing). Your results are still here. | Choose another folder…; Try again |
| No reps, other lift fits | Check this | No squats found | The bar went up first and then down. That looks like a deadlift. | Count as deadlift; Keep squat |
| No reps | Check this | No reps found | Look at the line. If it isn't on your bar, start again from there. | Start again |
| Lost and found again | Check this | Look at 3 moments | The bar was lost there and found again. Is the line still on your bar? | Go to the first one |
| Counting starts late | Check this | Reps before 0:07.6 are missing | The app first saw the bar there. | Start earlier |
| No scale | Check this | Speeds are in pixels | Set the scale to see metres per second. You don't have to track again. | Set the scale |
| Files out of date | Check this | Your saved files are out of date | You changed the lift (or: the scale) after they were saved. | Update the files |
| A rep doesn't play | Check this | This rep can't be played | Your results are not affected. | Try again |
| All fine | Done | 8 reps in 31.0 s | Rep 8 was 14.5% slower than rep 1. Your limit is 20%. The files are saved next to the video. | Show the files; Export rep clips |

Order of importance: open failure, picture failure, bar and scale steps, bar
lost, tracking, tracking failed, not saved, saving, then the checks in the order
of the table, then Done. A loss limit that was reached stays shown in Results.

## New behaviour

- After the second scale click the app leaves scale mode.
- A click on the bar while it is lost continues tracking at once.
- "Choose another folder…" writes this video's files there until another video is opened.
- "Try again" for opening repeats the last file; for saving it writes all files again.
- "Start earlier" goes to the first picture and asks for the bar.

## Not now

A hint that follows the pointer, a merged filmstrip and slider, the movement
insights. No change to tracking or counting.

## Approaches

1. **One pure function from state to card, drawn by one small module (chosen).**
   Texts and priorities can be tested without a window.
2. Rewording each message where it is raised: smaller, but keeps five places.
3. Pop-up messages: they cover the video and vanish.
