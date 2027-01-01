//! Q22.20: routed copper of another net leaves a zone's thermal spokes room,
//! and the pad stays reachable by its own net.
//!
//! Fixtures in `tests/data/quality/` (mm, KiCad's frame; the DSN negates Y):
//! `q22-thermal.kicad_pcb` has a GND zone on F.Cu and B.Cu over (10..30,
//! 5..25) with thermal relief (gap 0.5, spoke 0.5, clearance 0.3); J1 at
//! (20, 15), a 1.7 mm through-hole GND pad; U2 (14, 9), a turned 2 x 1 mm
//! F.Cu GND pad; U3 (26, 21), a through-hole GND pad; U4 (14, 21), a solid
//! GND pad (no spokes); U5 (24, 9), a 1 mm through-hole GND pad 1.27 mm from
//! U5-2 of net A, which its diagonal spoke ways overlap; P2 (35, 15), a GND
//! pad outside the zone; net A from PA1 (16.5, 15) to PA2 (23.5, 15), whose
//! straight way runs through J1, and U5-2.
//! `q22-thermal-base.dsn` is KiCad 10.0.7's export; `q22-thermal.dsn` is what
//! the KiCad plugin makes of it (`kicad-plugin/tests/test_thermal_spokes.py`):
//! 28 `thermal_spoke` keepouts, 4 per pad and layer, 1.1 mm wide and 2.25 mm
//! long for J1 and U3 (`io::specctra::parser::thermal_keepouts`).

mod autoroute_common;

use std::sync::Arc;

use autoroute_common::repo_root;
use freerouting::autoroute::events::{CancelToken, NullEvents};
use freerouting::autoroute::pipeline::{PipelineJob, run_pipeline};
use freerouting::board::RoutingBoard;
use freerouting::board::items::{ItemId, THERMAL_SPOKE_KEEPOUT_NAME};
use freerouting::drc::{BoardRule, BoardRuleLimits, InputCopper, check_board_rules};
use freerouting::job::prepare::{JobInput, PreparedJob, prepare_job};
use freerouting::settings::fields::SettingsPatch;
use freerouting::settings::{ResolveContext, Source};
use freerouting_geometry::{IntBox, Shape, TileShape};

const DIR: &str = "crates/freerouting/tests/data/quality";

fn text(name: &str) -> String {
    std::fs::read_to_string(repo_root().join(DIR).join(name)).unwrap()
}

fn patch(profile: &str) -> SettingsPatch {
    let mut patch = SettingsPatch {
        profile: Some(profile.to_string()),
        ..SettingsPatch::default()
    };
    patch.optimizer.enabled = Some(false);
    patch.autorouter.max_passes = Some(5);
    patch
}

fn prepare_dsn(dsn: &str, profile: &str) -> PreparedJob {
    let mut input = JobInput::new(dsn.as_bytes().to_vec(), "q22-thermal");
    input.extra_sources = vec![(Source::Testing, patch(profile))];
    prepare_job(&input, &ResolveContext { cores: 1 }).unwrap()
}

fn prepare_pcb(profile: &str) -> PreparedJob {
    use freerouting::io::kicad::{ReadOptions, read_kicad_input};
    let read = read_kicad_input(
        &repo_root().join(DIR).join("q22-thermal.kicad_pcb"),
        ReadOptions::default(),
    )
    .unwrap();
    let mut input = JobInput::new(Vec::new(), "q22-thermal");
    input.set_kicad(read);
    input.extra_sources.push((Source::Testing, patch(profile)));
    prepare_job(&input, &ResolveContext { cores: 1 }).unwrap()
}

fn route(prepared: PreparedJob) -> RoutingBoard {
    let job = PipelineJob {
        settings: &prepared.settings,
        board_settings: &prepared.board_settings,
        cancel: Arc::new(CancelToken::new()),
        events: &NullEvents,
        deadline: None,
        registry: None,
    };
    let mut outcome = run_pipeline(prepared.board, &job).unwrap_or_else(|f| panic!("{}", f.error));
    outcome.board.take().expect("no listener took the board")
}

fn incomplete(board: &RoutingBoard) -> usize {
    board.routing_ledger().incomplete_count(board)
}

fn net(board: &RoutingBoard, name: &str) -> i32 {
    board.rules.nets.get_by_name(name, 1).unwrap().net_number
}

fn everything(board: &RoutingBoard, layer: i32) -> Vec<ItemId> {
    let all = TileShape::IntBox(IntBox::new(0, -300_000, 400_000, 0));
    board.overlapping_objects(&all, layer).into_iter().collect()
}

/// The thermal-spoke keepouts: each one's layer and convex pieces.
fn corridors(board: &RoutingBoard) -> Vec<(ItemId, i32, Vec<Shape>)> {
    let mut ids: Vec<ItemId> = (0..2).flat_map(|l| everything(board, l)).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| {
            let item = board.item(id)?;
            let area = item.as_area()?;
            (area.name.as_deref() == Some(THERMAL_SPOKE_KEEPOUT_NAME)).then(|| {
                let shapes = (0..board.tile_shape_count(item))
                    .filter_map(|i| board.tile_shape(item, i))
                    .map(Shape::from)
                    .collect();
                (id, area.layer(), shapes)
            })
        })
        .collect()
}

/// The corridors (of `keepouts`, any board's) that a trace or via of
/// `net` meets on `board`.
fn crossed(board: &RoutingBoard, keepouts: &[(ItemId, i32, Vec<Shape>)], net: i32) -> usize {
    keepouts
        .iter()
        .filter(|(_, layer, shapes)| {
            everything(board, *layer)
                .iter()
                .filter_map(|id| board.item(*id))
                .filter(|i| (i.is_trace() || i.is_via()) && i.net_numbers() == [net])
                .any(|i| {
                    freerouting::quality::stub_contacts::pieces(board, i)
                        .iter()
                        .any(|(l, s)| l == layer && shapes.iter().any(|c| c.intersects(s)))
                })
        })
        .count()
}

/// Each keepout carries GND, the net of the pad at its start, U5-1's too,
/// though they also overlap U5-2 of net A; and they are no obstacle for that
/// pin.
#[test]
fn the_keepouts_carry_the_pads_net() {
    for prepared in [
        prepare_dsn(&text("q22-thermal.dsn"), "legacy"),
        prepare_pcb("legacy"),
    ] {
        let board = &prepared.board;
        let found = corridors(board);
        assert_eq!(found.len(), 28);
        let gnd = net(board, "GND");
        let a = net(board, "A");
        let pins: Vec<_> = everything(board, 0)
            .iter()
            .filter_map(|id| board.item(*id))
            .filter(|i| i.is_pin() && i.net_numbers() == [a])
            .collect();
        assert_eq!(pins.len(), 3);
        for (id, ..) in &found {
            let item = board.item(*id).unwrap();
            assert!(item.as_area().unwrap().is_pad_keepout());
            assert_eq!(item.net_numbers(), [gnd]);
            for pin in &pins {
                assert!(!board.is_obstacle(item, pin) && !board.is_obstacle(pin, item));
            }
        }
    }
}

/// Without the keepouts (KiCad's export) A's route crosses J1's spoke ways;
/// with them, on both inputs and both profiles, it leaves every corridor free
/// (at least `min_resolved_spokes` = 2 per pad and layer) and everything
/// connects.
#[test]
fn another_nets_trace_leaves_the_spokes_free() {
    let reference = prepare_dsn(&text("q22-thermal.dsn"), "legacy").board;
    let keepouts = corridors(&reference);
    let a = net(&reference, "A");
    let base = route(prepare_dsn(&text("q22-thermal-base.dsn"), "legacy"));
    assert_eq!(incomplete(&base), 0);
    assert!(
        crossed(&base, &keepouts, a) >= 1,
        "the control crosses a spoke way"
    );
    for board in [
        route(prepare_dsn(&text("q22-thermal.dsn"), "legacy")),
        route(prepare_dsn(&text("q22-thermal.dsn"), "enhanced")),
        route(prepare_pcb("legacy")),
        route(prepare_pcb("enhanced")),
    ] {
        assert_eq!(incomplete(&board), 0, "A and GND connect");
        assert_eq!(crossed(&board, &keepouts, a), 0);
    }
}

/// The pad stays reachable: without the zones' planes GND must reach J1, U2,
/// U3 and U4 by traces, through or between the spoke ways, and does.
#[test]
fn the_pad_is_still_reachable_by_its_own_net() {
    let dsn: String = text("q22-thermal.dsn")
        .lines()
        .filter(|l| !l.trim_start().starts_with("(plane GND"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(!dsn.contains("(plane"));
    let board = route(prepare_dsn(&dsn, "legacy"));
    assert_eq!(incomplete(&board), 0);
    assert_eq!(corridors(&board).len(), 28);
}

/// The output check: a GND trace through J1's spoke way is fine, an A trace
/// through it is a keepout breach.
#[test]
fn the_output_check_reports_only_another_nets_trace_in_a_spoke_way() {
    let wiring = "(wiring\n    (wire (path F.Cu 200  20000 -15000  21500 -13500) (net GND))\n    \
                  (wire (path F.Cu 200  18000 -12000  18000 -18000) (net A))\n  )";
    let base = text("q22-thermal.dsn");
    let dsn = base
        .replace("(wiring\n  )", wiring)
        .replace("(wiring)", wiring);
    assert_ne!(dsn, base);
    let prepared = prepare_dsn(&dsn, "legacy");
    let limits = BoardRuleLimits::of(&prepared.board, &prepared.board_settings);
    let found = check_board_rules(&prepared.board, &limits, &InputCopper::none());
    let nets: std::collections::BTreeSet<String> = found
        .iter()
        .filter(|v| v.rule == BoardRule::Keepout)
        .flat_map(|v| v.items.iter())
        .filter_map(|id| prepared.board.item(*id))
        .filter(|item| item.is_trace())
        .flat_map(|item| item.net_numbers().to_vec())
        .filter_map(|n| prepared.board.rules.nets.get(n).map(|net| net.name.clone()))
        .collect();
    assert_eq!(
        nets.into_iter().collect::<Vec<_>>(),
        vec!["A".to_owned()],
        "{found:?}"
    );
}

/// The DSN writer keeps the name, so the keepouts read back the same.
#[test]
fn the_dsn_writer_keeps_the_keepouts() {
    let prepared = prepare_dsn(&text("q22-thermal.dsn"), "legacy");
    let written = freerouting::io::specctra::dsn_writer::write_dsn(&prepared.board, "q22");
    assert_eq!(
        written.matches(THERMAL_SPOKE_KEEPOUT_NAME).count(),
        28,
        "{written}"
    );
    let again = prepare_dsn(&written, "legacy");
    assert_eq!(corridors(&again.board).len(), 28);
}

// --- K13.12: `router.thermal_spokes_per_pad` ----------------------------------

fn with_spokes(mut patch: SettingsPatch, spokes: Option<i32>) -> SettingsPatch {
    patch.thermal_spokes_per_pad = spokes;
    patch
}

fn prepare_spokes(dsn: &str, spokes: Option<i32>) -> PreparedJob {
    let mut input = JobInput::new(dsn.as_bytes().to_vec(), "q22-thermal");
    input.extra_sources = vec![(Source::Testing, with_spokes(patch("enhanced"), spokes))];
    prepare_job(&input, &ResolveContext { cores: 1 }).unwrap()
}

/// Each keepout as its layer and the centre of its bounding box, sorted.
fn places(board: &RoutingBoard) -> Vec<(i32, i32, i32)> {
    let mut out: Vec<(i32, i32, i32)> = corridors(board)
        .iter()
        .map(|(id, layer, _)| {
            let b = board.item(*id).unwrap().as_area().unwrap().area();
            let b = b.bounding_box();
            (*layer, (b.ll.x + b.ur.x) / 2, (b.ll.y + b.ur.y) / 2)
        })
        .collect();
    out.sort_unstable();
    out
}

/// The keepouts around a pad at (x, y) mm, KiCad's frame, per layer: a
/// corridor's centre is within 2 mm of its own pad and of no other.
fn around(board: &RoutingBoard, x: f64, y: f64) -> [usize; 2] {
    let scale = f64::from(board.communication.resolution) * 1000.0;
    let mut out = [0, 0];
    for (layer, cx, cy) in places(board) {
        let d = (f64::from(cx) / scale - x).hypot(f64::from(cy) / scale + y);
        if d < 2.0 {
            out[layer as usize] += 1;
        }
    }
    out
}

/// Unset keeps the 28 keepouts; 2 keeps two per pad and layer, on both
/// inputs the same ones; 4 and more keep them all; a value below 1 keeps them
/// all with a warning.
#[test]
fn the_setting_keeps_that_many_spokes_per_pad_and_layer() {
    let dsn = text("q22-thermal.dsn");
    assert_eq!(corridors(&prepare_spokes(&dsn, None).board).len(), 28);
    assert_eq!(corridors(&prepare_spokes(&dsn, Some(4)).board).len(), 28);
    let two = prepare_spokes(&dsn, Some(2));
    assert_eq!(corridors(&two.board).len(), 14);
    assert!(
        two.log
            .iter()
            .any(|l| l.text.contains("router.thermal_spokes_per_pad=2: 14 of 28")),
        "{:?}",
        two.log
    );
    for (x, y, want) in [
        (20.0, 15.0, [2, 2]), // J1
        (14.0, 9.0, [2, 0]),  // U2, F.Cu only
        (26.0, 21.0, [2, 2]), // U3
        (24.0, 9.0, [2, 2]),  // U5-1
    ] {
        assert_eq!(around(&two.board, x, y), want, "the pad at ({x}, {y})");
    }
    for bad in [0, -1] {
        let prepared = prepare_spokes(&dsn, Some(bad));
        assert_eq!(corridors(&prepared.board).len(), 28);
        assert!(
            prepared
                .log
                .iter()
                .any(|l| l.text.contains("below 1") && l.text.ends_with(&bad.to_string()))
        );
    }

    use freerouting::io::kicad::{ReadOptions, read_kicad_input};
    let path = repo_root().join(DIR).join("q22-thermal.kicad_pcb");
    let mut input = JobInput::new(Vec::new(), "q22-thermal");
    input.set_kicad(read_kicad_input(&path, ReadOptions::default()).unwrap());
    input
        .extra_sources
        .push((Source::Testing, with_spokes(patch("enhanced"), Some(2))));
    let direct = prepare_job(&input, &ResolveContext { cores: 1 }).unwrap();
    // The DSN's coordinates are rounded to 0.5 um (5 board units).
    let (got, want) = (places(&direct.board), places(&two.board));
    assert_eq!(got.len(), want.len());
    for (a, b) in got.iter().zip(&want) {
        let near = a.0 == b.0 && (a.1 - b.1).abs() <= 5 && (a.2 - b.2).abs() <= 5;
        assert!(near, "{got:?}\n{want:?}");
    }
}

/// U5-2 of net A lies in two of U5-1's four spoke ways on each layer: the two
/// that are kept are the free ones.
#[test]
fn the_spokes_kept_are_those_with_the_fewest_foreign_pads_in_the_way() {
    let crossing = |board: &RoutingBoard| {
        let a = net(board, "A");
        corridors(board)
            .iter()
            .filter(|(_, layer, shapes)| {
                everything(board, *layer)
                    .iter()
                    .filter_map(|id| board.item(*id))
                    .filter(|i| i.is_pin() && i.net_numbers() == [a])
                    .filter_map(|i| i.drill()?.shape_on_layer(*layer))
                    .any(|s| shapes.iter().any(|c| c.intersects(s)))
            })
            .count()
    };
    let dsn = text("q22-thermal.dsn");
    assert_eq!(crossing(&prepare_spokes(&dsn, None).board), 4);
    assert_eq!(crossing(&prepare_spokes(&dsn, Some(2)).board), 0);
}

/// U1 at (15, -15) mm with its spoke ways right and left, and U2 1.9 mm to
/// the right with all four, `length` um long: two square GND pads in a row.
fn two_pads(length: i32) -> String {
    let keepout = |x: i32, y: i32, dx: i32, dy: i32| {
        // The writers' order: start left, end left, end right, start right.
        let (n, far) = ((-dy * 550, dx * 550), (x + dx * length, y + dy * length));
        format!(
            "    (keepout \"thermal_spoke\" (polygon F.Cu 0 {} {} {} {} {} {} {} {} {} {}) \
             (clearance_class null))\n",
            x + n.0,
            y + n.1,
            far.0 + n.0,
            far.1 + n.1,
            far.0 - n.0,
            far.1 - n.1,
            x - n.0,
            y - n.1,
            x + n.0,
            y + n.1,
        )
    };
    let mut keepouts = keepout(15_000, -15_000, 1, 0) + &keepout(15_000, -15_000, -1, 0);
    for (dx, dy) in [(1, 0), (0, 1), (-1, 0), (0, -1)] {
        keepouts += &keepout(16_900, -15_000, dx, dy);
    }
    format!(
        "(pcb two
  (parser (string_quote \") (space_in_quoted_tokens on))
  (resolution um 10)
  (unit um)
  (structure
    (layer F.Cu (type signal) (property (index 0)))
    (layer B.Cu (type signal) (property (index 1)))
    (boundary (path pcb 0  0 0  30000 0  30000 -30000  0 -30000  0 0))
{keepouts}    (via \"Via\")
    (rule (width 200) (clearance 200))
  )
  (placement (component SQ (place U1 15000 -15000 front 0) (place U2 16900 -15000 front 0)))
  (library
    (image SQ (pin Square 1 0 0))
    (padstack Square (shape (rect F.Cu -850 -850 850 850)) (attach off))
    (padstack \"Via\" (shape (circle F.Cu 600)) (shape (circle B.Cu 600)) (attach off))
  )
  (network (net GND (pins U1-1 U2-1))
    (class kicad_default GND (circuit (use_via \"Via\")) (rule (width 200) (clearance 200)))
  )
  (wiring)
)
"
    )
}

/// The keepouts' centres in um.
fn centres(dsn: &str, spokes: Option<i32>) -> Vec<(i32, i32)> {
    places(&prepare_spokes(dsn, spokes).board)
        .iter()
        .map(|(_, x, y)| (x / 10, y / 10))
        .collect()
}

/// The far end of a spoke that points at the next pad of its net lies in that
/// pad; the keepout still counts for the pad it starts at, and on a tie the
/// first written stay.
#[test]
fn a_spoke_that_ends_in_the_next_pad_of_its_net_counts_for_its_own_pad() {
    let dsn = two_pads(1800);
    assert_eq!(centres(&dsn, None).len(), 6);
    assert_eq!(
        centres(&dsn, Some(2)),
        [
            (14_100, -15_000), // U1, left
            (15_900, -15_000), // U1, right
            (16_900, -14_100), // U2, up
            (17_800, -15_000), // U2, right
        ]
    );
}

/// Ways of exactly the pads' distance run from centre to centre and belong to
/// both pads: neither is left with fewer than asked for.
#[test]
fn a_spoke_from_centre_to_centre_counts_for_both_pads() {
    let dsn = two_pads(1900);
    assert_eq!(centres(&dsn, None).len(), 6);
    assert_eq!(
        centres(&dsn, Some(2)),
        [
            (14_050, -15_000), // U1, left
            (15_950, -15_000), // both
            (17_850, -15_000), // U2, right
        ]
    );
}

/// With two spokes kept, another net still leaves both free, and everything
/// connects.
#[test]
fn another_net_leaves_the_kept_spokes_free() {
    let prepared = prepare_spokes(&text("q22-thermal.dsn"), Some(2));
    let keepouts = corridors(&prepared.board);
    let a = net(&prepared.board, "A");
    let board = route(prepared);
    assert_eq!(incomplete(&board), 0);
    assert_eq!(crossed(&board, &keepouts, a), 0);
    assert_eq!(corridors(&board).len(), 14);
}
