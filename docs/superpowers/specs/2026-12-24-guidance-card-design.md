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
| The bar is to be moved | Your turn | Click the end of your bar | Go to a picture that shows it. The app follows it from there. | Keep the bar; Search again |
| Lift not clear | Your turn | Which lift is this? | Squat and bench press go down first, a deadlift goes up first. | Squat; Bench press; Deadlift |
| Scale, first click | Your turn | Click the top edge of the plate | Two clicks on the plate turn pixels into metres. | Skip, use px/s; Move the bar |
| Scale, second click | Your turn | Now click the bottom edge | The top edge is set. Click straight below it. | Undo first click; Move the bar |
| Clicks too close | Check this | These two clicks are too close | Click two opposite edges of the plate. | |
| Scale set | Done | Scale set: 0.450 m is 134 px | The line should touch both edges of the plate. | Track the set; Measure again |
| Bar set, no scale | Your turn | Set the scale or start tracking | Without a scale, speeds are in pixels. | Set the scale; Track the set |
| Tracking | Working | 3 reps so far | The app follows the bar to the end of the video and saves the files by itself. | Pause; Finish here |
| Paused by the person | Your turn | Tracking is paused | Everything so far is kept. | Go on; Finish here |
| Bar lost | Check this | The bar is lost at 0:07.6 | The app can't see the plate any more. Everything before 0:07.6 is kept. Steps: click the end of the bar, tracking goes on from there; can't see the bar? let the app search on, it asks again only after it has found it. | Search on; Finish here |
| Bar lost, clicked too close to the edge | Check this | The bar is lost at 0:07.6 | That was too close to the edge of the picture. The app can't follow the bar from there. The same steps. | Search on; Finish here |
| Tracking failed | Stopped | Tracking stopped at 0:07.6 | The video could not be read any further. | Track again |
| Files being written | Working | Saving your files | Your results are ready below. | |
| Chosen folder has files of the same names | Check this | This folder already has files with these names | The names, one on each line; after six "and 3 more" | Keep them; Replace them |
| Folder chosen while a job ran | Check this | Your folder was not used | The app was still busy when you chose it. | Choose another folder…; Leave it |
| Data files or overlay can't be written | Stopped | The files were not saved | You don't have permission to write in this folder (or: The disk is full; or: Something went wrong while writing). Your results are still here. | Choose another folder…; Try again |
| Rep clips can't be written | Stopped | The rep clips were not saved | The same reasons. | Choose another folder…; Try again |
| No reps, other lift fits | Check this | No squats found | The bar went up first and then down. That looks like a deadlift. | Count as deadlift; Keep squat |
| No reps | Check this | No reps found | Look at the line. If it isn't on your bar, start again. | Start again |
| Lost and found again | Check this | Look at 3 moments | The bar was lost there and found again. Is the line still on your bar? | Go to the first one |
| Lost and not found again | Check this | Look at 3 moments | The bar was lost there, and not found again after the last one. Reps after that are not counted. Steps: turn off "Auto-resume on brief loss" in the tracking settings; track again, and when the app loses the bar, click on it. | Go to the first one; Track again |
| Counting starts late | Check this | Reps before 0:07.6 are missing | The app first saw the bar there. | Start earlier |
| No scale | Check this | Speeds are in pixels | Set the scale to see metres per second. You don't have to track again. | Set the scale |
| Files out of date | Check this | Your saved files are out of date | You changed the lift (or: the scale) after they were saved. | Update the files |
| Overlay out of date | Check this | The overlay video is out of date | You changed the lift (or: the scale) after it was made, so its rep marks can differ. | Make it again |
| Rep clips out of date | Check this | The rep clips are out of date | You changed the lift (or: the scale) after they were made. Or: They are from the earlier run. | Export rep clips |
| A rep doesn't play | Check this | This rep can't be played | Your results are not affected. | Try again |
| All fine | Done | 8 reps in 31.0 s | Rep 8 was 14.5% slower than rep 1. Your limit is 20%. The files are saved next to the video. | Show the files; Export rep clips |

Order of importance: open failure, picture failure, bar and scale steps, bar
lost, tracking, tracking failed, the chosen folder, files not saved, rep clips
not saved, saving, then the checks in the order of the table, then Done. A loss
limit that was reached stays shown in Results.

What is listed under a card stays listed when another card comes first.

## New behaviour

- After the second scale click the app leaves scale mode.
- One click sets the bar and ends the placing mode. Further clicks do nothing
  until the bar is asked for again.
- "Move the bar" asks for it again, as Place Seed in the toolbar does. The two
  cards for the clicks on the plate offer it, before a run. Cards that have two
  buttons already leave it to the toolbar. The bar stays until the click. A
  click within a plate of where the bar was found or is now, on the same picture,
  keeps the lift and the plate's size.
- "Keep the bar" ends the placing mode and changes nothing. "Search again"
  removes the bar and searches for one. The scale stays.
- A click on the bar while it is lost continues tracking at once.
- The card and the timeline name the same moment of a loss, the first picture
  without the bar, and in the same way. Losses are said for every run, also
  from a bar placed by hand.
- "Choose another folder…" writes this video's files there until another video
  is opened: at once all files of the run, and the rep clips after them if they
  could not be saved.
- Before that the app looks for files with those names in the folder. It asks
  before it replaces any that it did not write for this video since the video
  was opened. "Keep them" does not use the folder. The question ends too when
  files are saved, with a new run and with another video. Files next to the
  video are written without asking.
- A folder that is chosen while a job runs is not used.
- The data files with the overlay, and the rep clips, fail apart from each
  other. A failure is said until those files are written, one of the rep clips
  only while there are reps to cut.
- "Try again" for opening repeats the last file; for files it writes all files
  of the run again, for rep clips it cuts them again. "Make it again" writes all
  files of the run too.
- "Start again" goes to the picture where the run started and asks for the bar.
- "Start earlier" goes to the first picture and asks for the bar.

## Not now

A hint that follows the pointer, a merged filmstrip and slider, the movement
insights. No change to tracking or counting.

## Approaches

1. **One pure function from state to card, drawn by one small module (chosen).**
   Texts and priorities can be tested without a window.
2. Rewording each message where it is raised: smaller, but keeps five places.
3. Pop-up messages: they cover the video and vanish.
