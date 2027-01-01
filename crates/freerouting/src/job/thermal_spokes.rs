//! K13.12: how many of a pad's thermal spokes keep their room. Not Java.
//!
//! The KiCad plugin and the `.kicad_pcb` reader write one `thermal_spoke`
//! keepout per spoke KiCad builds, up to four per pad and layer (Q22.20,
//! `io::specctra::parser::thermal_keepouts`). KiCad's DRC
//! (`starved_thermal`) wants only Board Setup's `min_resolved_spokes`
//! (default 2) of them to reach the zone's fill, and the ways of all of them
//! are room the other nets lose.
//!
//! [`apply_thermal_spokes`] keeps `router.thermal_spokes_per_pad` of them per
//! pad and layer and removes the rest from the board: the ones kept cross the
//! fewest pins of other nets, the first inserted (the writer's order, spoke
//! by spoke) on a tie. Unset (the default, both profiles) keeps them all; a
//! value below 1 is a warning and keeps them all.
//!
//! - A keepout belongs to the pin of its net under the midpoint of one of its
//!   short sides, where the writers start it. With pins of that net at both
//!   (two pads of a header's ground row), it is the one whose shape is centred
//!   there; a keepout from one pad's centre exactly to the next one's belongs
//!   to both, and stays if either keeps it.
//! - The setting does not know Board Setup's minimum: a value below it can
//!   starve a pad. The plugin passes the board's own.
//! - A spoke that is kept can still end in fill that reaches only its pad,
//!   which KiCad does not count; keeping them all makes that rarer. K13.12's
//!   measurement: 13 starved thermals against 1 over 20 pairs of routes, all
//!   on KiCad's interf_u demo.
//! - The keepouts are removed for good: a board prepared once with the
//!   setting has to be read again to get them back.
//!
//! `docs/DIVERGENCES.md` lists it.

use std::collections::{BTreeMap, BTreeSet};

use freerouting_geometry::{FloatPoint, IntBox, TileShape};

use super::{LogLevel, LogLine};
use crate::board::RoutingBoard;
use crate::board::items::{Item, ItemId, THERMAL_SPOKE_KEEPOUT_NAME};
use crate::board::structure::FixedState;
use crate::io::specctra::parser::pad_keepouts::pins_in;
use crate::settings::RouterSettings;

/// The setting's name, for messages.
const SETTING: &str = "router.thermal_spokes_per_pad";

/// `router.thermal_spokes_per_pad` onto the board (module docs). Returns the
/// log lines: none with the setting unset or no such keepout on the board.
pub fn apply_thermal_spokes(board: &mut RoutingBoard, settings: &RouterSettings) -> Vec<LogLine> {
    let Some(wanted) = settings.thermal_spokes_per_pad else {
        return Vec::new();
    };
    let Some(wanted) = usize::try_from(wanted).ok().filter(|n| *n > 0) else {
        return vec![LogLine {
            level: LogLevel::Warn,
            text: format!("Ignoring {SETTING} because it is below 1: {wanted}"),
        }];
    };
    // Per pin and layer, its keepouts: the pins of other nets in the way, then
    // the id's number (`ItemId` itself orders the last inserted first).
    let mut pads: BTreeMap<(ItemId, i32), Vec<(usize, i32)>> = BTreeMap::new();
    let mut total = 0usize;
    for item in board.items() {
        let Some(layer) = spoke_layer(item) else {
            continue;
        };
        total += 1;
        let (pins, crossed) = pins_and_crossed(board, item, layer);
        for pin in pins {
            let spokes = pads.entry((pin, layer)).or_default();
            spokes.push((crossed, item.id().0));
        }
    }
    if total == 0 {
        return Vec::new();
    }
    let (mut kept, mut spare) = (BTreeSet::new(), BTreeSet::new());
    for spokes in pads.values_mut() {
        spokes.sort_unstable();
        let (first, rest) = spokes.split_at(wanted.min(spokes.len()));
        kept.extend(first.iter().map(|(_, id)| ItemId(*id)));
        spare.extend(rest.iter().map(|(_, id)| ItemId(*id)));
    }
    spare.retain(|id| !kept.contains(id));
    for id in &spare {
        // A DSN keepout is fixed by the system, which forbids removing it.
        board.set_fixed_state(*id, FixedState::Unfixed);
        board.remove_item(*id);
    }
    vec![LogLine {
        level: LogLevel::Info,
        text: format!(
            "{SETTING}={wanted}: {} of {total} thermal-spoke keepouts kept, for {} pad sides",
            total - spare.len(),
            pads.len()
        ),
    }]
}

/// The layer of a thermal-spoke keepout; `None` for any other item.
fn spoke_layer(item: &Item) -> Option<i32> {
    let area = item.as_area()?;
    (area.name.as_deref() == Some(THERMAL_SPOKE_KEEPOUT_NAME)).then(|| area.layer())
}

/// The pin a thermal-spoke keepout starts at, two for one that runs from
/// centre to centre (module docs), and how many pins of other nets lie in its
/// way on its layer.
fn pins_and_crossed(board: &RoutingBoard, item: &Item, layer: i32) -> (Vec<ItemId>, usize) {
    let own = |id: &ItemId| {
        board
            .item(*id)
            .is_some_and(|pin| pin.net_numbers().iter().any(|n| item.contains_net(*n)))
    };
    let corners = item
        .as_area()
        .map(|area| area.area().corner_approx_arr())
        .unwrap_or_default();
    let mut ends: Vec<(ItemId, f64)> = Vec::new();
    for at in short_side_midpoints(&corners).iter().flatten() {
        let point = at.round();
        let probe = TileShape::IntBox(IntBox::new(point.x, point.y, point.x, point.y));
        for id in pins_in(board, &[probe], layer).into_iter().filter(own) {
            let shape = board
                .item(id)
                .and_then(|pin| pin.drill()?.shape_on_layer(layer));
            if let Some(b) = shape.map(|s| s.bounding_box()) {
                let centre = FloatPoint {
                    x: (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0,
                    y: (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0,
                };
                ends.push((id, centre.distance(*at)));
            }
        }
    }
    // Board units: the corners are rounded to them.
    const ROUNDING: f64 = 2.0;
    let nearest = ends.iter().map(|e| e.1).fold(f64::INFINITY, f64::min);
    ends.retain(|e| e.1 <= nearest + ROUNDING);
    let pieces: Vec<TileShape> = (0..board.tile_shape_count(item))
        .filter_map(|i| board.tile_shape(item, i))
        .collect();
    let crossed = pins_in(board, &pieces, layer)
        .iter()
        .filter(|id| !own(id))
        .count();
    (ends.into_iter().map(|e| e.0).collect(), crossed)
}

/// The midpoints of a rectangle's two short sides; `None` for a shape that
/// does not have four corners.
fn short_side_midpoints(corners: &[FloatPoint]) -> Option<[FloatPoint; 2]> {
    let [a, b, c, d] = corners else {
        return None;
    };
    let middle = |p: &FloatPoint, q: &FloatPoint| FloatPoint {
        x: (p.x + q.x) / 2.0,
        y: (p.y + q.y) / 2.0,
    };
    Some(
        if a.distance(*b) + c.distance(*d) <= b.distance(*c) + d.distance(*a) {
            [middle(a, b), middle(c, d)]
        } else {
            [middle(b, c), middle(d, a)]
        },
    )
}
