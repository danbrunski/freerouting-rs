//! Pins K13.12's registration (`docs/roadmap/prereg/K13.12.json`): every thermal spoke of a pad kept
//! clear of other nets against only those Board Setup asks for, on 11 boards at three start rip-up
//! costs. Registered 2027-01-01 before any of its boards was routed. A change goes in the
//! registration's `amendments` with its date and reason, and updates the hash here.

use std::path::PathBuf;

use freerouting::quality::feasibility::report::sha256_hex;
use freerouting_dev::json_read::Json;

fn read(path: &str) -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

#[test]
fn the_registration_hashes_as_pinned_and_its_set_lists_its_boards() {
    let bytes = read("docs/roadmap/prereg/K13.12.json");
    assert_eq!(
        sha256_hex(&bytes),
        "186a1b49f3dc4046da02647f2e6f7ae2aa09f020a4700443f3f71a1b86073e35"
    );
    let json = Json::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let boards = json.get("boards").unwrap();
    let set = String::from_utf8(read(boards.get("set").unwrap().as_str().unwrap())).unwrap();
    let listed: Vec<&str> = set
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split("  #").next().unwrap())
        .collect();
    let Some(Json::Array(rows)) = boards.get("rows") else {
        panic!("no rows");
    };
    let rows: Vec<&str> = rows
        .iter()
        .map(|r| r.get("source").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(listed, rows);
    assert_eq!(rows.len(), 11);
}
