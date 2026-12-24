//! The armed rep's clip on screen: the playhead and the picture follow
//! `clip_playback::Player`.

use std::time::Instant;

use eframe::egui;

use super::TrackerApp;
use crate::clip_playback::{ClipVideo, FfmpegClip, Player};

pub(super) struct Playback {
    /// The rep's frames as asked for: a change means another clip.
    bounds: (u64, u64),
    player: Player<FfmpegClip>,
}

impl TrackerApp {
    /// Starts, moves on or stops the clip to match the armed rep. Call once
    /// per UI frame, before anything that draws the playhead.
    pub(super) fn drive_rep_clip(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.state else {
            self.playback = None;
            return;
        };
        let Some(bounds) = state
            .rep_clip()
            .and_then(|i| state.results.as_ref()?.rep_frame_bounds(i))
        else {
            // Dropping the player kills its ffmpegs.
            self.playback = None;
            return;
        };
        if self.playback.as_ref().is_none_or(|p| p.bounds != bounds) {
            let video = ClipVideo {
                path: state.video_path.clone(),
                width: state.metadata.display_width(),
                height: state.metadata.display_height(),
                fps_num: state.metadata.fps_num,
                fps_den: state.metadata.fps_den,
            };
            let frame_seconds = video.fps_den.max(1) as f64 / video.fps_num.max(1) as f64;
            let player = Player::new(bounds.0, bounds.1, frame_seconds, move |from, to| {
                FfmpegClip::open(&video, from, to)
            });
            self.playback = Some(Playback { bounds, player });
        }
        let Some(playback) = &mut self.playback else {
            return;
        };
        let tick = playback.player.poll(Instant::now());
        if let Some(why) = tick.error {
            tracing::error!(error = %why, "failed to play rep clip");
            state.set_status(format!("failed to play the rep clip: {why}"));
            state.scrub_frame(state.current_frame as i64);
            self.playback = None;
            return;
        }
        if let Some((index, frame)) = tick.frame {
            let size = [frame.width() as usize, frame.height() as usize];
            let image = egui::ColorImage::from_rgb(size, frame.rgb());
            self.texture =
                Some(ctx.load_texture("current-frame", image, egui::TextureOptions::LINEAR));
            self.texture_frame = Some(index);
            self.failed_decode_frame = None;
            // The probe's frame count is an estimate: a frame past it exists.
            if state.metadata.frame_count.is_some_and(|n| n <= index) {
                state.metadata.frame_count = Some(index + 1);
            }
            state.set_frame(index as i64);
            state.clear_status();
        }
        ctx.request_repaint_after(tick.wait);
    }
}
