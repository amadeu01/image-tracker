//! tracker-app: adapters (ffmpeg IO, egui UI, overlay render, CSV/JSON export).

pub mod app;
pub mod background;
pub mod bench;
pub mod cli;
pub mod clip_playback;
pub mod clip_time;
pub mod counting_start;
pub mod decode_worker;
pub mod export_job;
pub mod ffmpeg_sink;
pub mod ffmpeg_source;
pub mod ffprobe;
pub mod frame_cache;
pub mod grade;
pub mod lift_choice;
pub mod overlay_export;
mod partial_file;
pub mod prepass;
pub mod prepass_job;
pub mod probe_worker;
#[cfg(test)]
mod recorded_paths;
pub mod run_info;
pub mod run_notes;
pub mod save_error;
pub mod screen_map;
pub mod seek_source;
mod stderr_tail;
pub mod telemetry;
#[cfg(test)]
mod test_clips;
pub mod thumbnail_strip;
pub mod thumbnail_worker;
pub mod timeline;
pub mod tracking;
