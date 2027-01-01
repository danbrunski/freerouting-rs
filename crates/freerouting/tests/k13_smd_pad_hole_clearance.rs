//! K13.11: `router.java_quirks.smd_pad_hole_clearance`.
//!
//! With a hole clearance set, Java grows every pad's obstacle shape so that
//! copper keeps that distance from the pad's hole. It estimates the hole of a
//! pad without one from the pad's copper, so narrow SMD pads grow too.
//! `true` (unset, `legacy`) keeps that; `false` (`enhanced`, decided
//! 2026-12-31) grows only pads on more than one layer.
//!
//! The board is written here: two 0.2 mm wide SMD pads 0.4 mm apart on F.Cu
//! (nets A and B) and one 0.5 mm through-hole pad (net C), all with 0.15 mm
//! clearance, routed with a 0.25 mm hole clearance.

use freerouting::board::RoutingBoard;
use freerouting::board::items::Item;
use freerouting::job::prepare::{JobInput, prepare_job};
use freerouting::scoring::BoardStatistics;
use freerouting::settings::profiles::TestingProfile;
use freerouting::settings::{ResolveContext, Source};
use freerouting_geometry::PolylineShapeOps;

const SWITCH: &str = "java_quirks.smd_pad_hole_clearance";

const BOARD: &str = r#"(pcb smd
  (parser (string_quote ") (space_in_quoted_tokens on))
  (resolution um 10)
  (unit um)
  (structure
    (layer F.Cu (type signal) (property (index 0)))
    (layer B.Cu (type signal) (property (index 1)))
    (boundary (path pcb 0 0 0 10000 0 10000 -10000 0 -10000 0 0))
    (via "Via[0-1]_450:200_um")
    (rule (width 150) (clearance 150))
  )
  (placement
    (component SMD (place U1 5000 -5000 front 0))
    (component THT (place J1 2000 -5000 front 0))
  )
  (library
    (image SMD
      (pin Narrow 1 -200 0)
      (pin Narrow 2 200 0)
    )
    (image THT (pin Round 1 0 0))
    (padstack Narrow (shape (rect F.Cu -100 -700 100 700)) (attach off))
    (padstack Round (shape (circle F.Cu 500)) (shape (circle B.Cu 500)) (attach off))
    (padstack "Via[0-1]_450:200_um"
      (shape (circle F.Cu 450)) (shape (circle B.Cu 450)) (attach off))
  )
  (network
    (net A (pins U1-1))
    (net B (pins U1-2))
    (net C (pins J1-1))
    (class kicad_default "" A B C
      (circuit (use_via "Via[0-1]_450:200_um"))
      (rule (width 150) (clearance 150)))
  )
  (wiring)
)
"#;

fn load(extra: &[(&str, &str)]) -> RoutingBoard {
    let mut profile = TestingProfile::default();
    for (key, value) in extra {
        profile.patch.set_path(key, value).expect("a known setting");
    }
    let mut input = JobInput::new(BOARD.as_bytes().to_vec(), "smd".to_owned());
    input.extra_sources = vec![(Source::Testing, profile.patch)];
    prepare_job(&input, &ResolveContext { cores: 1 })
        .expect("the board loads")
        .board
}

/// How far the obstacle shape of net `net`'s pad on the top layer reaches
/// beyond its centre in x, in board units (0.1 um).
fn half_width(board: &RoutingBoard, net: &str) -> i32 {
    let number = board
        .rules
        .nets
        .get_by_name(net, 1)
        .expect("the net")
        .net_number;
    let pin: &Item = board
        .items()
        .find(|i| i.is_pin() && i.net_numbers().contains(&number))
        .expect("its pad");
    let shape = board.tile_shape(pin, 0).expect("its shape");
    shape.bounding_box().ur.x - pin.drill().expect("a pin").center.x
}

fn violations(board: &RoutingBoard) -> usize {
    BoardStatistics::new(board).clearance_violations.total_count
}

const HOLES: (&str, &str) = ("hole_clearance_um", "250");

#[test]
fn without_a_hole_clearance_no_pad_grows() {
    for value in ["true", "false"] {
        let board = load(&[(SWITCH, value)]);
        assert_eq!(half_width(&board, "A"), 1000, "{value}");
        assert_eq!(half_width(&board, "C"), 2500, "{value}");
        assert_eq!(violations(&board), 0, "{value}");
    }
}

/// 0.45 x 1000 (the estimated hole) + 2500 + 10 - 1000 - 1500 = 460 units
/// per side, so the 200 um gap of A and B reads as 108 um.
#[test]
fn java_grows_a_narrow_smd_pad_as_if_it_had_a_hole() {
    for profile in ["legacy", "enhanced"] {
        let board = load(&[("profile", profile), HOLES, (SWITCH, "true")]);
        assert_eq!(half_width(&board, "A"), 1460, "{profile}");
        assert_eq!(violations(&board), 1, "{profile}");
    }
    let unset = load(&[("profile", "legacy"), HOLES]);
    assert_eq!(half_width(&unset, "A"), 1460, "legacy as it is");
}

#[test]
fn with_the_switch_off_only_pads_with_a_hole_grow() {
    for profile in ["legacy", "enhanced"] {
        let java = load(&[("profile", profile), HOLES, (SWITCH, "true")]);
        let board = load(&[("profile", profile), HOLES, (SWITCH, "false")]);
        assert_eq!(half_width(&board, "A"), 1000, "{profile}");
        assert_eq!(violations(&board), 0, "{profile}");
        // The through-hole pad keeps Java's growth.
        assert_eq!(half_width(&board, "C"), half_width(&java, "C"), "{profile}");
        assert!(half_width(&board, "C") > 2500 - 1, "{profile}");
    }
    let unset = load(&[("profile", "enhanced"), HOLES]);
    assert_eq!(half_width(&unset, "A"), 1000, "enhanced as it is");
}

/// Changing the switch on a loaded board gives the shapes of a board loaded
/// with it.
#[test]
fn the_switch_changes_the_shapes_of_a_loaded_board() {
    let mut board = load(&[HOLES, (SWITCH, "true")]);
    let mut quirks = board.java_quirks();
    quirks.smd_pad_hole_clearance = false;
    board.set_java_quirks(quirks);
    assert_eq!(half_width(&board, "A"), 1000);
    quirks.smd_pad_hole_clearance = true;
    board.set_java_quirks(quirks);
    assert_eq!(half_width(&board, "A"), 1460);
}
