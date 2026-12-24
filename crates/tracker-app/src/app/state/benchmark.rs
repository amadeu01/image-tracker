//! What the finished strategy test recommends: one rule for the side panel,
//! the event log and "Apply winner", and the same rule the `compare`
//! subcommand uses (`compare::recommend_viable`).

use super::{AppState, EventLevel};
use crate::compare::{recommend_viable, BenchmarkRow, FilterKind};

impl AppState {
    /// Index into `benchmark_rows` of the strategy to recommend, `None` when
    /// no test has finished or no strategy is viable.
    pub fn benchmark_winner(&self) -> Option<usize> {
        recommend_viable(self.benchmark_rows.as_deref()?)
    }

    /// Applies the benchmarked winner's filter chain + tracker kind to
    /// `self.settings` ("Apply winner" button, task 11.4). No-op without a
    /// winner, or while a job is running. A strategy is always exactly one filter (or none), so at most
    /// one of `gaussian_enabled`/`median_enabled` is ever set true here.
    pub fn apply_benchmark_winner(&mut self) {
        if !self.is_idle() {
            return;
        }
        let Some(winner) = self.benchmark_winner() else {
            return;
        };
        let Some(winner) = self.benchmark_row(winner).map(|row| row.strategy) else {
            return;
        };
        self.settings.tracker_selection = winner.tracker;
        self.settings.gaussian_enabled = false;
        self.settings.median_enabled = false;
        match winner.filter {
            FilterKind::None => {}
            FilterKind::Gaussian1_5 => {
                self.settings.gaussian_enabled = true;
                self.settings.gaussian_sigma = 1.5;
            }
            FilterKind::Median3 => {
                self.settings.median_enabled = true;
                self.settings.median_k = 3;
            }
        }
        self.push_event(
            EventLevel::Info,
            format!("applied benchmark winner: {}", winner.label()),
        );
    }

    fn benchmark_row(&self, index: usize) -> Option<&BenchmarkRow> {
        self.benchmark_rows.as_ref()?.get(index)
    }
}

/// Why `rows` have no winner.
pub fn no_winner_reason(rows: &[BenchmarkRow]) -> &'static str {
    if rows.iter().any(BenchmarkRow::ran) {
        "every strategy that ran is ruled out"
    } else {
        "no strategy ran"
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::super::test_support::{paint, state_in_review, state_with_active_run};
    use super::super::{AppState, Job};
    use crate::compare::{
        BenchmarkHandle, BenchmarkMessage, BenchmarkRow, FilterKind, Strategy, StrategyMetrics,
    };
    use crate::tracking::TrackerSelection;

    const REASON: &str = "seed color is not distinct from the background";

    fn row(tracker: TrackerSelection, tracked_pct: f64, gated: bool) -> BenchmarkRow {
        BenchmarkRow {
            strategy: Strategy {
                filter: FilterKind::None,
                tracker,
            },
            metrics: StrategyMetrics {
                frames_total: 100,
                tracked_pct,
                misses: 0,
                gaps: 0,
                reseeds: 0,
                mean_score: None,
                mean_jitter: Some(1.0),
            },
            note: None,
            gated_reason: gated.then(|| REASON.to_string()),
        }
    }

    /// Color has the best numbers but is ruled out.
    fn ruled_out_color_ahead() -> Vec<BenchmarkRow> {
        vec![
            row(TrackerSelection::Template, 80.0, false),
            row(TrackerSelection::Color, 99.0, true),
        ]
    }

    fn section(state: &mut AppState) -> impl FnMut(&egui::Context) + '_ {
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::app::settings_section::strategy_benchmark_section(ui, state);
            });
        }
    }

    fn painted(state: &mut AppState) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut draw = section(state);
        paint(&ctx, &mut draw, vec![]);
        paint(&ctx, &mut draw, vec![])
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    /// Every string shown with the pointer resting on `button`.
    fn hovering(state: &mut AppState, button: &str) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.style_mut(|s| {
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
        });
        let mut draw = section(state);
        paint(&ctx, &mut draw, vec![]);
        let before = paint(&ctx, &mut draw, vec![]);
        let (_, at) = before
            .iter()
            .find(|(text, _)| text == button)
            .unwrap_or_else(|| panic!("no {button:?} in {before:?}"));
        paint(&ctx, &mut draw, vec![egui::Event::PointerMoved(*at)]);
        paint(&ctx, &mut draw, vec![]);
        paint(&ctx, &mut draw, vec![])
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    #[test]
    fn apply_winner_skips_a_ruled_out_strategy() {
        let mut state = state_in_review();
        state.benchmark_rows = Some(ruled_out_color_ahead());

        state.apply_benchmark_winner();

        assert_eq!(
            state.settings().tracker_selection,
            TrackerSelection::Template
        );
    }

    #[test]
    fn the_event_log_names_the_same_winner() {
        let mut state = state_in_review();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(BenchmarkMessage::Done(ruled_out_color_ahead()))
            .expect("send");
        state.job = Job::Benchmarking {
            handle: BenchmarkHandle::from_receiver(rx),
            progress: None,
        };

        state.poll_benchmark();

        let log: Vec<&str> = state.events.iter().map(|e| e.message.as_str()).collect();
        assert!(
            log.iter().any(|m| m.ends_with("winner: none/template)")),
            "{log:?}"
        );
    }

    #[test]
    fn a_ruled_out_row_says_why() {
        let mut state = state_in_review();
        state.benchmark_rows = Some(ruled_out_color_ahead());

        let texts = painted(&mut state);

        assert!(texts.iter().any(|t| t.contains("ruled out")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains(REASON)), "{texts:?}");
    }

    #[test]
    fn with_no_viable_strategy_the_panel_says_so_and_offers_no_apply() {
        let mut state = state_in_review();
        state.benchmark_rows = Some(vec![row(TrackerSelection::Color, 99.0, true)]);
        let before = state.settings().clone();

        let texts = painted(&mut state);
        state.apply_benchmark_winner();

        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("No strategy to recommend")),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Apply winner"), "{texts:?}");
        assert_eq!(state.settings(), &before);
    }

    #[test]
    fn a_failed_strategy_shows_its_failure_and_is_not_offered() {
        let mut state = state_in_review();
        let mut failed = row(TrackerSelection::Template, 0.0, false);
        failed.metrics.frames_total = 0;
        failed.note = Some("strategy failed: no such seed".to_string());
        state.benchmark_rows = Some(vec![failed]);

        let texts = painted(&mut state);

        assert!(
            texts.iter().any(|t| t.contains("no such seed")),
            "{texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Apply winner"), "{texts:?}");
    }

    #[test]
    fn apply_winner_waits_for_a_running_job() {
        let mut state = state_with_active_run();
        state.benchmark_rows = Some(vec![row(TrackerSelection::Template, 80.0, false)]);
        let before = state.settings().clone();

        state.apply_benchmark_winner();
        assert_eq!(state.settings(), &before);

        let texts = hovering(&mut state, "Apply winner");
        assert!(
            texts
                .iter()
                .any(|t| t == "available when the tracking run finishes"),
            "{texts:?}"
        );
    }

    #[test]
    fn the_strategy_count_shown_is_the_matrix_size() {
        let count = crate::compare::strategy_matrix().len();
        let mut state = state_in_review();

        let tip = hovering(&mut state, "Test strategies");
        assert!(
            tip.iter().any(|t| t.contains(&format!("all {count} "))),
            "{tip:?}"
        );

        state.start_strategy_benchmark();
        assert_eq!(state.benchmark_progress(), Some((0, count)));
    }
}
