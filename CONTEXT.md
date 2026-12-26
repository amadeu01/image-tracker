# Context: Image Tracker

Glossary of domain terms. No implementation details.

## Terms

### Bar Path
The trajectory of the barbell across a lift, as a sequence of positions over time. The primary output of the MVP.

### Seed
A user-placed point marking the object to track (e.g., the end of the barbell) on a chosen starting frame. A new Seed after a Gap is a new start: whatever was clicked is the object from then on, also if it looks different now.

### Seed Proposal
The software's own suggestion for where the bar is, shown on one frame for the user to confirm or correct. Once confirmed it becomes the Seed. A run that accepted a proposal without confirmation is marked unverified.

### Unverified Run
A tracking run whose Seed was proposed by the software and never confirmed by a person. Its results are real output, but nobody has checked that the tracked point is the bar.

### Lift Type
Which movement a video shows: squat, deadlift or bench press. Inferred from the footage. When the software cannot decide it says "unknown" and asks the person to choose. Bench press is never inferred. A lift chosen by the person wins over the inferred one.

### Bar Point
The one position that stands for "the bar" in every lift: where the sleeve exits the plate face as seen in profile, not the plate-disc centre. Ground-truth labels and tracking accuracy are measured against it.

### Marker
A physical colored dot/tape placed on the barbell before filming. Optional: when present, the Color Tracker follows it; when absent, the Template Tracker follows the bar's own appearance (e.g., the plate end-face).

### Color Model
The color signature learned by sampling pixels around the Seed click. No fixed color names — whatever the user marked, the model represents it.

### Marker Color Advisor
An analysis of a video's overall palette that recommends which physical marker colors would contrast best in that scene, to guide future filming.

### Calibration
The mapping from image pixels to real-world meters, derived from one user-marked segment of known length (e.g., a standard 450mm plate diameter). Required for any metric in meters or m/s.

### Gap
A run of frames where the Marker could not be detected (occlusion, blur, out of frame). Short gaps are coasted over and interpolated in the Bar Path but flagged; metrics exclude or flag interpolated samples. A gap longer than the coast limit is not filled in: its frames have no point in the Bar Path. A click on the bar ends a Gap at the frame before it; in the first missed frame it leaves none. By default the app searches on by itself around the last tracked position; with that turned off it pauses and asks the user to re-place the Seed or to let it search on. While it searches on it is still the same Gap, which ends when the bar is found, or with the clip.

### Lost
A terminal tracking state, distinct from a Gap's pause: the tracker keeps reporting a position (never misses) but its own identity confidence — the anchor score against the never-changing Seed patch — stays low for a sustained run of consecutive frames, meaning it has likely locked onto the wrong thing rather than merely losing sight of the object. Unlike a Gap's `NeedsReseed` pause, which recovers by re-placing the Seed at roughly the same spot, a headless run does not search on out of Lost — doing so would just look around the same untrustworthy position. The run ends there with the honest partial Bar Path collected so far; a human can still manually reseed and continue. Lost detection is off by default: on the project's footage a correct track and a false lock score too alike to tell apart, so a run that has locked onto the wrong thing is not stopped.

### Lost Moment
A point in the clip where the bar was lost during a run: the first frame of a Gap, also of the one that a run was finished in. The person is asked to look at these, since the Bar Path may continue on something else.

### Guidance Card
The one place in the window that tells the person what the app is doing or what to do next. It has a kind: Your turn, Working, Check this, Stopped or Done. Of several things to say it shows the most important; the other problems are listed on it under "Also check".

### Step
One of the four parts of the work: Bar (the Seed and the Lift Type), Scale (the Calibration, which may be skipped), Track and Results.

### Preprocessor
A noise-reduction filter (e.g. Gaussian blur, median) applied to image regions before matching. Must be applied identically to the Seed's reference patch and to every candidate region — reference and candidates must live in the same filtered space for scores to be comparable.

### Tracking Strategy
The full recipe used to process one video: which Tracker, which Preprocessor chain, and the tuning thresholds. Strategies are swappable per video, and can be compared on a short segment to pick what fits a particular clip.

### Rep
One cycle of the lift between rest positions, segmented from the Bar Path by vertical velocity sign. The order of phases depends on the Lift Type: squat and bench press go eccentric (descent) then concentric (ascent) between lockouts; deadlift goes concentric (pull from the floor) then eccentric (lowering back to the floor). A deadlift rep ends when the bar returns to the floor, whether or not it rests there: each pull counts as its own rep, so a touch-and-go set counts one rep per pull (owner ruling, 2026-10-28). Per-rep metrics include depth, peak concentric velocity, and mean concentric velocity.

### Overlay Video
The rendered output video: original frames plus the traced Bar Path, marker legend, and metrics.

### Tracker
Anything that, given a Seed and successive frames, produces the object's position in each frame. v1 ships two: the Color Tracker (follows a Marker via its Color Model) and the Template Tracker (follows appearance via correlation, for footage without a Marker). Joint (pose) tracking is a future Tracker, out of scope.
