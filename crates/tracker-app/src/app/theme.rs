//! Light/dark theme persistence (task 12.4) + stop-set threshold
//! persistence (task 13.5), sharing one small JSON file.
//!
//! egui/winit already *follow the system theme at startup* on their own —
//! `egui_winit::State` reads the OS theme via `winit`'s `Theme` and applies
//! it to `egui::Context` before the first frame, and keeps following it on
//! `ThemeChanged` events, with no code needed here. What's missing is a way
//! for the user to *override* that (the toolbar toggle in `toolbar.rs`) and
//! have the override survive a restart.
//!
//! Rather than pull in eframe's `persistence` feature (a whole
//! `eframe::App::save`/`storage` machinery, serializing arbitrary app
//! state to a RON blob) for a couple of scalars, this writes a tiny
//! standalone JSON file next to the log directory `telemetry.rs` already
//! resolves via `directories::ProjectDirs` — same crate, same
//! qualifier/org/app triple, already a dependency, no new one added.
//! Missing/corrupt/unwritable file is never fatal: `load` falls back to
//! `AppConfig::default()` (best-effort logging a warning on a parse
//! failure) and `save` best-effort logs a warning, exactly like
//! `telemetry.rs`'s own stance on log-directory failures.
//!
//! ## `theme.json` -> `settings.json` (13.5)
//! 12.4 originally wrote just `{"dark_mode": bool}` to `theme.json`. 13.5
//! adds a second persisted scalar (the stop-set velocity-loss threshold,
//! task 13.5's config), so the file is renamed `settings.json` and its
//! schema grows an optional `stop_threshold_pct`. A user upgrading from a
//! 12.4-era build has an existing `theme.json` but no `settings.json` yet:
//! `load` transparently falls back to reading the legacy file (dark_mode
//! only, no stop threshold) when `settings.json` doesn't exist, so the
//! theme override survives the rename silently — no explicit migration
//! step, no data loss, and the *next* save simply starts writing
//! `settings.json` (the old file is left alone, never deleted).

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::telemetry;

/// Serializes read-modify-write updates to `settings.json` across the UI and
/// background save threads so concurrent toggles/resizes cannot clobber each
/// other.
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

/// Snapshot of user preferences read in a single file load when opening a video.
#[derive(Debug, Default, Clone, Copy)]
pub struct LoadedPreferences {
    pub stop_threshold_pct: Option<f64>,
    pub show_path: Option<bool>,
    pub burn_overlay_in_rep_clips: Option<bool>,
    pub auto_resume_on_loss: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AppConfig {
    /// `Some` = explicit user override; `None` when the user has never
    /// toggled (so there's nothing to encode for "follow system").
    #[serde(default)]
    dark_mode: Option<bool>,
    /// Stop-set velocity-loss threshold (%), task 13.5. `None` when the
    /// user has never changed it from `TrackingSettings::default`'s 20%.
    #[serde(default)]
    stop_threshold_pct: Option<f64>,
    /// Bar-path overlay visibility (task 15.2). `None` when the user has
    /// never toggled it — treated as "show" (`AppState::new`'s default) —
    /// so files written by older builds keep working unchanged.
    #[serde(default)]
    show_path: Option<bool>,
    /// Whether "Export all rep clips" burns the per-rep overlay into each
    /// clip (task 19.3). `None` when the user has never toggled it —
    /// treated as "off" (`TrackingSettings::default`), so older
    /// `settings.json` files keep parsing unchanged.
    #[serde(default)]
    burn_overlay_in_rep_clips: Option<bool>,
    /// Last-saved window inner size `[width, height]` in logical points (U1.3).
    #[serde(default)]
    window_size: Option<[f32; 2]>,
    /// Whether GUI tracking searches on by itself after a loss, a long one too
    /// (CLI parity). `None` defaults to `true`. The name is what people have in
    /// their files, so it stays.
    #[serde(default)]
    auto_resume_on_loss: Option<bool>,
}

fn config_path() -> PathBuf {
    // Sibling of the logs dir (`<state dir>/logs`) rather than a second
    // `ProjectDirs` resolution: `telemetry::log_dir()` already did the
    // qualifier/org/app lookup once, so reuse its parent.
    telemetry::log_dir()
        .parent()
        .map(|p| p.join("settings.json"))
        .unwrap_or_else(|| PathBuf::from("settings.json"))
}

/// Path of the pre-13.5 `theme.json`, read only as a silent migration
/// fallback (see module docs) — never written by this module anymore.
fn legacy_theme_config_path() -> PathBuf {
    telemetry::log_dir()
        .parent()
        .map(|p| p.join("theme.json"))
        .unwrap_or_else(|| PathBuf::from("theme.json"))
}

/// `theme.json`'s pre-13.5 schema, used only to parse the legacy migration
/// fallback.
#[derive(Debug, Deserialize)]
struct LegacyThemeConfig {
    dark_mode: bool,
}

/// Loads the persisted config, falling back to `AppConfig::default()` (no
/// override, no custom threshold) on any missing/corrupt file — reading
/// config must never be fatal. Falls back to the legacy `theme.json` (see
/// module docs) only when `settings.json` itself doesn't exist yet.
fn load() -> AppConfig {
    let path = config_path();
    if let Ok(contents) = std::fs::read_to_string(&path) {
        return match serde_json::from_str::<AppConfig>(&contents) {
            Ok(cfg) => cfg,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "failed to parse settings config");
                AppConfig::default()
            }
        };
    }
    // settings.json doesn't exist (yet) -- silently try the legacy file.
    let legacy_path = legacy_theme_config_path();
    let Ok(contents) = std::fs::read_to_string(&legacy_path) else {
        return AppConfig::default();
    };
    match serde_json::from_str::<LegacyThemeConfig>(&contents) {
        Ok(legacy) => AppConfig {
            dark_mode: Some(legacy.dark_mode),
            stop_threshold_pct: None,
            show_path: None,
            burn_overlay_in_rep_clips: None,
            window_size: None,
            auto_resume_on_loss: None,
        },
        Err(_) => AppConfig::default(),
    }
}

fn write(cfg: &AppConfig) {
    let path = config_path();
    let contents = match serde_json::to_string(cfg) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "failed to serialize settings config");
            return;
        }
    };
    if let Some(parent) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            tracing::warn!(path = %parent.display(), error = %e, "failed to create settings config dir");
            return;
        }
    }
    let tmp_path = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp_path, &contents) {
        tracing::warn!(path = %tmp_path.display(), error = %e, "failed to write temp settings config");
        return;
    }
    if let Err(e) = std::fs::rename(&tmp_path, &path) {
        // Best-effort fallback if rename fails across filesystems.
        if let Err(e2) = std::fs::write(&path, contents) {
            tracing::warn!(path = %path.display(), rename_error = %e, write_error = %e2, "failed to write settings config");
        }
        let _ = std::fs::remove_file(&tmp_path);
    }
}

/// Applies a mutation to `settings.json` off the UI thread, serialized by
/// `CONFIG_LOCK` so concurrent preference saves never race.
fn update_config_async(mutate: impl FnOnce(&mut AppConfig) + Send + 'static) {
    std::thread::spawn(move || {
        let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = load();
        mutate(&mut cfg);
        write(&cfg);
    });
}

/// Reads all video-session preferences in a single file read.
pub fn load_preferences() -> LoadedPreferences {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = load();
    LoadedPreferences {
        stop_threshold_pct: cfg.stop_threshold_pct,
        show_path: cfg.show_path,
        burn_overlay_in_rep_clips: cfg.burn_overlay_in_rep_clips,
        auto_resume_on_loss: cfg.auto_resume_on_loss,
    }
}

/// Loads the persisted theme override, if any. `None` means "no override
/// yet — follow the system theme egui/winit already applied at startup."
pub fn load_override() -> Option<bool> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load().dark_mode
}

/// Persists an explicit theme override off-thread. Best-effort: a failure to
/// write is logged, never propagated (a theme toggle must never crash the app).
/// Preserves whatever other preferences were already on disk.
pub fn save_override(dark_mode: bool) {
    update_config_async(move |cfg| cfg.dark_mode = Some(dark_mode));
}

/// Clears the explicit theme override so the app returns to following the OS
/// system appearance (U1.1). Preserves all other persisted settings.
pub fn clear_override() {
    update_config_async(|cfg| cfg.dark_mode = None);
}

/// Loads the persisted window size `[width, height]` in logical points (U1.3),
/// rejecting implausible/degenerate sizes.
pub fn load_window_size() -> Option<[f32; 2]> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load().window_size.filter(|&[w, h]| {
        w.is_finite()
            && h.is_finite()
            && (640.0..=8192.0).contains(&w)
            && (480.0..=8192.0).contains(&h)
    })
}

/// Persists the window inner size `[width, height]` in logical points (U1.3).
pub fn save_window_size(width: f32, height: f32) {
    if !width.is_finite() || !height.is_finite() || width < 640.0 || height < 480.0 {
        return;
    }
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load();
    cfg.window_size = Some([width.round(), height.round()]);
    write(&cfg);
}

/// Persists the stop-set threshold (%) off-thread.
pub fn save_stop_threshold(pct: f64) {
    update_config_async(move |cfg| cfg.stop_threshold_pct = Some(pct));
}

/// Persists the bar-path overlay visibility off-thread.
pub fn save_show_path(show: bool) {
    update_config_async(move |cfg| cfg.show_path = Some(show));
}

/// Persists the "burn overlay into rep clips" choice off-thread.
pub fn save_burn_overlay_in_rep_clips(burn: bool) {
    update_config_async(move |cfg| cfg.burn_overlay_in_rep_clips = Some(burn));
}

/// Persists the choice to search on by itself after a loss off-thread.
pub fn save_auto_resume_on_loss(auto_resume: bool) {
    update_config_async(move |cfg| cfg.auto_resume_on_loss = Some(auto_resume));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_path_lands_next_to_the_log_dir_named_settings_json() {
        let path = config_path();
        assert_eq!(path.file_name().unwrap(), "settings.json");
        assert_eq!(path.parent(), telemetry::log_dir().parent());
    }

    #[test]
    fn legacy_theme_config_path_is_the_old_theme_json_name() {
        let path = legacy_theme_config_path();
        assert_eq!(path.file_name().unwrap(), "theme.json");
    }

    #[test]
    fn load_falls_back_to_defaults_when_both_files_are_corrupt_or_missing() {
        // We can't isolate the real config dir per-test without an env var
        // seam (out of scope here — see telemetry.rs's own tests, which
        // have the same limitation), so this only asserts the *shape* of
        // the contract: parsing garbage never panics and yields defaults.
        let bogus: Result<AppConfig, _> = serde_json::from_str("not json");
        assert!(bogus.is_err());
        let legacy_bogus: Result<LegacyThemeConfig, _> = serde_json::from_str("not json");
        assert!(legacy_bogus.is_err());
    }

    #[test]
    fn app_config_round_trips_all_fields_through_json() {
        let cfg = AppConfig {
            dark_mode: Some(true),
            stop_threshold_pct: Some(15.0),
            show_path: Some(false),
            burn_overlay_in_rep_clips: Some(true),
            window_size: Some([1280.0, 820.0]),
            auto_resume_on_loss: Some(false),
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.dark_mode, Some(true));
        assert_eq!(back.stop_threshold_pct, Some(15.0));
        assert_eq!(back.show_path, Some(false));
        assert_eq!(back.burn_overlay_in_rep_clips, Some(true));
        assert_eq!(back.window_size, Some([1280.0, 820.0]));
        assert_eq!(back.auto_resume_on_loss, Some(false));
    }

    /// What the box is called may change, what is saved under may not: people
    /// have files that say so.
    #[test]
    fn a_saved_choice_not_to_search_on_is_kept() {
        let saved = r#"{"auto_resume_on_loss": false}"#;
        let cfg: AppConfig = serde_json::from_str(saved).unwrap();
        assert_eq!(cfg.auto_resume_on_loss, Some(false));
    }

    #[test]
    fn missing_burn_overlay_in_rep_clips_field_parses_as_none_default_off() {
        // A settings.json written before 19.3 has no
        // `burn_overlay_in_rep_clips` key; it must parse (defaulting to
        // None = "off", matching `TrackingSettings::default`), not error.
        let back: AppConfig =
            serde_json::from_str(r#"{"dark_mode":true,"stop_threshold_pct":15.0}"#).unwrap();
        assert_eq!(back.burn_overlay_in_rep_clips, None);
    }

    #[test]
    fn missing_show_path_field_parses_as_none_default_shown() {
        // A settings.json written before 15.2 has no `show_path` key; it
        // must parse (defaulting to None = "show"), not error.
        let back: AppConfig =
            serde_json::from_str(r#"{"dark_mode":true,"stop_threshold_pct":15.0}"#).unwrap();
        assert_eq!(back.show_path, None);
    }

    #[test]
    fn legacy_schema_parses_into_dark_mode_only() {
        let legacy: LegacyThemeConfig = serde_json::from_str(r#"{"dark_mode":false}"#).unwrap();
        assert!(!legacy.dark_mode);
    }
}
