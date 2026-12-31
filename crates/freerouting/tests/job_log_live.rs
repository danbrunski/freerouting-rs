//! The job log while a job runs: `RouterEvents::log` and `JobEvent::Log` hand
//! out every line when it is logged, once and in the order of the returned
//! log, so an hour's run can be followed.

mod autoroute_common;

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, Mutex};

use autoroute_common::repo_root;
use freerouting::autoroute::events::{
    CancelToken, ItemGeometry, Phase, Progress, RouterEvents, RunSummary,
};
use freerouting::autoroute::pipeline::{PipelineJob, run_pipeline};
use freerouting::board::items::ItemId;
use freerouting::board::{BoardSnapshot, RoutingBoard};
use freerouting::job::LogLine;
use freerouting::job::outputs::classify;
use freerouting::job::prepare::{JobInput, PreparedJob, RulesChoice, prepare_job};
use freerouting::job::run::{JobContext, JobEvent, run_job};
use freerouting::settings::profiles::TestingProfile;
use freerouting::settings::{ResolveContext, Source};

const SOLE_WALL: &str = "crates/freerouting/tests/data/quality/q06-sole-wall.dsn";

fn input(dsn: &str, max_passes: i32, set: impl FnOnce(&mut TestingProfile)) -> JobInput {
    let path = repo_root().join(dsn);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{dsn}: {e}"));
    let mut profile = TestingProfile::default();
    profile.set_max_passes(max_passes);
    set(&mut profile);
    let mut input = JobInput::new(bytes, JobInput::design_name_of(dsn));
    input.rules = RulesChoice::Adjacent;
    input.dsn_dir = path.parent().map(Path::to_path_buf);
    input.extra_sources = vec![(Source::Testing, profile.patch)];
    input
}

fn prepare(input: &JobInput) -> PreparedJob {
    prepare_job(input, &ResolveContext { cores: 1 }).expect("the board prepares")
}

/// Keeps the lines it is sent.
#[derive(Default)]
struct Recorder(RefCell<Vec<LogLine>>);

impl RouterEvents for Recorder {
    fn is_listening(&self) -> bool {
        true
    }
    fn progress(&self, _: Progress) -> bool {
        true
    }
    fn delta(&self, _: Vec<ItemId>, _: Vec<ItemGeometry>) {}
    fn replaced(&self, _: BoardSnapshot) {}
    fn finished(&self, board: RoutingBoard, _: RunSummary) -> Option<RoutingBoard> {
        Some(board)
    }
    fn log(&self, line: &LogLine) {
        self.0.borrow_mut().push(line.clone());
    }
}

/// The lines sent and the lines returned by a pipeline run.
fn sent_and_returned(input: &JobInput) -> (Vec<LogLine>, Vec<LogLine>) {
    let prepared = prepare(input);
    let recorder = Recorder::default();
    let job = PipelineJob {
        settings: &prepared.settings,
        board_settings: &prepared.board_settings,
        cancel: Arc::new(CancelToken::new()),
        events: &recorder,
        deadline: None,
        registry: None,
    };
    let outcome = run_pipeline(prepared.board, &job).expect("the job runs");
    (recorder.0.into_inner(), outcome.log)
}

/// Every stage that logs, each line once and in order: the loop, the sweep
/// after the loop and between two optimizer runs, and the optimizer.
#[test]
fn every_line_is_sent_once_and_in_the_order_of_the_log() {
    for after_optimizer in [false, true] {
        let input = input(SOLE_WALL, 1, |p| {
            p.set_optimizer_enabled(true);
            p.patch.autorouter.sweep = Some("free".to_string());
            p.patch.autorouter.sweep_after_optimizer = Some(after_optimizer);
        });
        let (sent, returned) = sent_and_returned(&input);
        assert_eq!(sent, returned, "sweep_after_optimizer {after_optimizer}");
        for part in [
            "Routing stages: ",
            "Auto-routing pass #1 ",
            "Add-only sweep pass #1 ",
            "ptimiz",
        ] {
            assert!(
                sent.iter().any(|l| l.text.contains(part)),
                "no {part:?} in {sent:#?}"
            );
        }
    }
}

/// `run_job` hands its observer the lines of the returned log, the pass line
/// (Java's, with the time) before the next pass begins.
#[test]
fn a_jobs_observer_sees_the_log_while_the_job_routes() {
    #[derive(Default)]
    struct Seen {
        lines: Vec<LogLine>,
        /// How many lines had come when each routing pass began.
        at_pass: Vec<(i32, usize)>,
    }
    let seen = Arc::new(Mutex::new(Seen::default()));
    let mut ctx = JobContext::new(ResolveContext { cores: 1 });
    let sink = Arc::clone(&seen);
    ctx.observer = Some(Arc::new(move |event| {
        let mut seen = sink.lock().unwrap();
        match event {
            JobEvent::Log(lines) => seen.lines.extend(lines.iter().cloned()),
            JobEvent::Progress(p) if p.phase == Phase::Autoroute => {
                if seen.at_pass.last().is_none_or(|(pass, _)| *pass != p.pass) {
                    let lines = seen.lines.len();
                    seen.at_pass.push((p.pass, lines));
                }
            }
            _ => {}
        }
    }));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("job-log-live");
    std::fs::create_dir_all(&dir).unwrap();
    let outputs = classify(&[dir.join("out.ses")]).expect("a session output");
    let input = input("fixtures/Issue026-J2_reference.dsn", 2, |p| {
        p.set_optimizer_enabled(false);
    });
    let outcome = run_job(input, &outputs, &ctx);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.lines, outcome.log);
    let texts: Vec<&str> = seen.lines.iter().map(|l| l.text.as_str()).collect();
    let at = |start: &str| {
        texts
            .iter()
            .position(|t| t.starts_with(start))
            .unwrap_or_else(|| panic!("no {start:?} in {texts:#?}"))
    };
    let passes: Vec<i32> = seen.at_pass.iter().map(|(pass, _)| *pass).collect();
    assert_eq!(passes, [1, 2]);
    assert!(at("Auto-routing stage started") < seen.at_pass[0].1);
    let first = at("Auto-routing pass #1 ");
    assert!(first < seen.at_pass[1].1, "{texts:#?}");
    assert!(
        texts[first].contains("' was completed in ")
            && texts[first].contains(" seconds with score "),
        "{}",
        texts[first]
    );
}
