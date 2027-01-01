#!/usr/bin/env python3
"""K13.12 (docs/roadmap/prereg/K13.12.json): every thermal spoke of a pad kept clear of other nets
against only the ones Board Setup asks for (the KiCad plugin's `needed_spokes_only`).

    python3 -I tools/bench/k13_thermal_spokes.py prepare OUT
    FREEROUTING_BIN=... python3 -I tools/bench/k13_thermal_spokes.py run OUT [JOBS]
    python3 -I tools/bench/k13_thermal_spokes.py table OUT

`prepare` copies each registered board without its tracks and vias (`kicad_steps.py strip`) and
checks the source's sha256. `run` routes every row with both arms through
`tools/kicad-reader/plugin-input-ab.sh kicad_pcb` (the plugin's own snapshot, options and import,
then KiCad's DRC with refilled zones), JOBS calls at a time; a finished call is not repeated.
`table` prints the rows and the registered verdict.
"""

import concurrent.futures
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
REG = REPO / "docs" / "roadmap" / "prereg" / "K13.12.json"


def source(row, out):
    """The row's board file: a path, or `git:<repository>:<commit>:<path>`, copied into
    OUT/src from the repository beside the main checkout."""
    spec = row["source"]
    if not spec.startswith("git:"):
        return Path(spec) if spec.startswith("/") else REPO / spec
    _, repo, commit, path = spec.split(":", 3)
    common = subprocess.run(
        ["git", "-C", str(REPO), "rev-parse", "--path-format=absolute", "--git-common-dir"],
        capture_output=True, text=True, check=True,
    ).stdout.strip()  # fmt: skip
    repo = Path(common).parent.parent / repo  # beside the main checkout, from a worktree too
    folder = out / "src" / row["name"]
    folder.mkdir(parents=True, exist_ok=True)
    for suffix in (".kicad_pcb", ".kicad_pro", ".kicad_dru"):
        name = Path(path).with_suffix(suffix)
        got = subprocess.run(["git", "-C", str(repo), "show", f"{commit}:{name}"], capture_output=True)
        if got.returncode == 0:
            (folder / name.name).write_bytes(got.stdout)
    return folder / Path(path).name


def prepare(reg, out):
    for row in reg["boards"]["rows"]:
        src = source(row, out)
        digest = hashlib.sha256(src.read_bytes()).hexdigest()
        if digest != row["sha256"]:
            sys.exit(f"{row['name']}: {src} is not the registered board ({digest})")
        folder = out / "boards" / row["name"]
        if (folder / src.name).exists():
            continue
        folder.mkdir(parents=True, exist_ok=True)
        for suffix in (".kicad_pro", ".kicad_dru"):
            if src.with_suffix(suffix).exists():
                shutil.copy(src.with_suffix(suffix), folder)
        steps = REPO / "tools" / "kicad-oracle" / "kicad_steps.py"
        subprocess.run(["python3", str(steps), "strip", str(src), str(folder / src.name)], check=True, capture_output=True)
        (folder / (src.name + ".strip.json")).unlink(missing_ok=True)
        print(row["name"], "ready")


def calls(reg, out):
    for row in reg["boards"]["rows"]:
        board = out / "boards" / row["name"] / Path(row["source"].rsplit(":", 1)[-1]).name
        for cost in reg["ripup_costs"]:
            for arm, options in reg["arms"].items():
                yield row["name"], cost, arm, options, board


def run(reg, out, jobs):
    def one(call):
        name, cost, arm, options, board = call
        folder = out / "runs" / f"{name}-{cost}-{arm}"
        if (folder / "summary.json").exists():
            return f"{folder.name}: kept"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        opts = folder.with_suffix(".options.json")
        opts.write_text(json.dumps(options))
        command = [
            str(REPO / "tools" / "kicad-reader" / "plugin-input-ab.sh"), "kicad_pcb", str(board), str(opts), str(folder),
            "--", *reg["router_args"], f"--router.scoring.start_ripup_costs={cost}",
        ]  # fmt: skip
        env = dict(os.environ, ROUTE_TIMEOUT_S=str(reg["call_timeout_s"]), PYTHONDONTWRITEBYTECODE="1")
        with open(folder.with_suffix(".log"), "w", encoding="utf-8") as log:
            rc = subprocess.run(command, env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL).returncode
        return f"{folder.name}: exit {rc}"

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        for line in pool.map(one, list(calls(reg, out))):
            print(line, flush=True)


def table(reg, out):
    got = {}
    for name, cost, arm, _, _ in calls(reg, out):
        path = out / "runs" / f"{name}-{cost}-{arm}" / "summary.json"
        s = json.loads(path.read_text()) if path.exists() else {}
        graded = bool(s.get("graded")) and not s.get("aborted")
        got[name, cost, arm] = (
            (s["unconnected"], s["manufacturing_breaches"], s["violations"].get("starved_thermal", 0), s.get("route_s"))
            if graded
            else None
        )
    base, new = reg["baseline_arm"], reg["candidate_arm"]
    print("| board | cost | unconnected | breaches | starved_thermal | route s |")
    print("|---|---|---|---|---|---|")
    totals, bands, breaches, starved, judged = [0, 0], 0.0, [0, 0], [0, 0], set()
    worse = []
    for row in reg["boards"]["rows"]:
        change, rows = 0, 0
        spread = [v[0] for v in (got[row["name"], cost, base] for cost in reg["ripup_costs"]) if v]
        band = max(2, max(spread) - min(spread)) if spread else 2
        for cost in reg["ripup_costs"]:
            a, b = got[row["name"], cost, base], got[row["name"], cost, new]
            if a is None or b is None:
                print(f"| {row['name']} | {cost} | not graded | | | |")
                continue
            print(f"| {row['name']} | {cost} | {a[0]} -> {b[0]} | {a[1]} -> {b[1]} | {a[2]} -> {b[2]} | {a[3]} -> {b[3]} |")
            rows += 1
            change += b[0] - a[0]
            bands += band**2
            for i, v in enumerate((a, b)):
                totals[i] += v[0]
                breaches[i] += v[1]
                starved[i] += v[2]
        if rows:
            judged.add(row["name"])
            if change > rows * band:
                worse.append(row["name"])
    noise = math.sqrt(bands)
    print(f"\nunconnected {totals[0]} -> {totals[1]}, set noise {noise:.2f}; breaches {breaches[0]} -> {breaches[1]}; "
          f"starved_thermal {starved[0]} -> {starved[1]}; {len(judged)} boards; worse than their band: {worse or 'none'}")  # fmt: skip
    ok = (
        len(judged) >= reg["min_boards"]
        and totals[0] - totals[1] > noise
        and breaches[1] <= breaches[0]
        and starved[1] <= starved[0]
        and not worse
    )
    print("verdict:", "ACCEPT" if ok else "KEEP OFF")


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in ("prepare", "run", "table"):
        sys.exit(__doc__)
    reg, out = json.loads(REG.read_text(encoding="utf-8")), Path(sys.argv[2]).resolve()
    if sys.argv[1] == "prepare":
        prepare(reg, out)
    elif sys.argv[1] == "run":
        run(reg, out, int(sys.argv[3]) if len(sys.argv) > 3 else 1)
    else:
        table(reg, out)


if __name__ == "__main__":
    main()
