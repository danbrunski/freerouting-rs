//! K13.10: `router.java_quirks.place_keepout_blocks_vias`.
//!
//! An area that bans only components (a Specctra `place_keepout`, a KiCad rule
//! area with only footprints not allowed) blocks neither traces nor vias in
//! the insert and the clearance check. Java's search still tries no via there
//! (`Item.isDrillable`). `true` (unset, `legacy`) keeps that; `false`
//! (`enhanced`, decided 2026-12-31) lets vias through.
//!
//! `tests/data/quality/k13-place-keepout.dsn` is a synthetic three-layer board:
//! a `place_keepout` over all of In1.Cu, and net A from an F.Cu pad to a B.Cu
//! pad, so A needs a via through In1.Cu.

mod autoroute_common;

use std::sync::Arc;

use autoroute_common::repo_root;
use freerouting::autoroute::events::{CancelToken, NullEvents};
use freerouting::autoroute::pipeline::{PipelineJob, run_pipeline};
use freerouting::board::RoutingBoard;
use freerouting::board::items::AreaKind;
use freerouting::drc::DesignRulesChecker;
use freerouting::job::prepare::{JobInput, prepare_job};
use freerouting::scoring::BoardStatistics;
use freerouting::settings::profiles::TestingProfile;
use freerouting::settings::{ResolveContext, Source};

const BOARD: &str = "crates/freerouting/tests/data/quality/k13-place-keepout.dsn";
const SWITCH: &str = "java_quirks.place_keepout_blocks_vias";

/// The board routed with `extra` settings, from the DSN text changed by `edit`.
fn route(extra: &[(&str, &str)], edit: impl Fn(String) -> String) -> RoutingBoard {
    let text = std::fs::read_to_string(repo_root().join(BOARD)).expect("the fixture");
    let mut profile = TestingProfile::default();
    profile.set_optimizer_enabled(false);
    profile.set_max_passes(10);
    for (key, value) in extra {
        profile.patch.set_path(key, value).expect("a known setting");
    }
    let mut input = JobInput::new(edit(text).into_bytes(), JobInput::design_name_of(BOARD));
    input.extra_sources = vec![(Source::Testing, profile.patch)];
    let prepared = prepare_job(&input, &ResolveContext { cores: 1 }).expect("the board loads");
    let job = PipelineJob {
        settings: &prepared.settings,
        board_settings: &prepared.board_settings,
        cancel: Arc::new(CancelToken::new()),
        events: &NullEvents,
        deadline: None,
        registry: None,
    };
    let mut outcome = run_pipeline(prepared.board, &job).unwrap_or_else(|f| panic!("{}", f.error));
    outcome.board.take().expect("the routed board")
}

/// Open connections, vias and clearance violations of net A's board.
fn result(board: &RoutingBoard) -> (usize, usize, usize) {
    let net = board.rules.nets.get_by_name("A", 1).expect("net A");
    let open = DesignRulesChecker::new(board)
        .net_incompletes_of(net.net_number)
        .map_or(0, |n| n.count());
    let vias = board.items().filter(|i| i.is_via()).count();
    let violations = BoardStatistics::new(board).clearance_violations.total_count;
    (open, vias, violations)
}

fn has_component_keepout(board: &RoutingBoard) -> bool {
    board.items().any(|i| {
        i.as_area()
            .is_some_and(|a| a.kind == AreaKind::ComponentObstacle)
    })
}

#[test]
fn java_puts_no_via_through_an_area_that_bans_only_components() {
    // `legacy` as it is, and `enhanced` with the switch set back.
    for extra in [
        &[("profile", "legacy")][..],
        &[("profile", "enhanced"), (SWITCH, "true")][..],
    ] {
        let board = route(extra, |t| t);
        assert!(has_component_keepout(&board));
        assert_eq!(result(&board), (1, 0, 0), "{extra:?}");
    }
}

#[test]
fn with_the_switch_off_the_via_goes_through_without_a_violation() {
    // `enhanced` as it is, and `legacy` with the switch off.
    for extra in [
        &[("profile", "enhanced")][..],
        &[("profile", "legacy"), (SWITCH, "false")][..],
    ] {
        let board = route(extra, |t| t);
        assert!(has_component_keepout(&board));
        assert_eq!(result(&board), (0, 1, 0), "{extra:?}");
    }
}

/// The switch is about `place_keepout` only: a plain keepout still blocks.
#[test]
fn a_plain_keepout_blocks_vias_either_way() {
    let plain = |t: String| t.replace("(place_keepout ", "(keepout ");
    for value in ["true", "false"] {
        let board = route(&[(SWITCH, value)], plain);
        assert!(!has_component_keepout(&board));
        assert_eq!(result(&board), (1, 0, 0), "{value}");
    }
}
