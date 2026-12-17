"""V1-5b.VS (SECVS-15): per-window meter fps of one Director run, from logs\\play.log.

Run with `python -I tools/vs-window-fps.py --director-log <lbench-director.log>
--vicehook-log <ViceHook.log> --play-log <play.log> --analysis <analysis.json>
[--tz-offset-minutes N]`, where analysis.json is the stdout of `mbench analyze-director
--dir <run dir> --json` for the same run (exit 0 or 3).
Standard library only; reads the four files, writes JSON to stdout, writes no file.

Alignment: Director time t (ms) is taken as the ViceHook thread-election wall time
(the one `plugin scripts run in game script thread` line) plus t, with a 1 s
tolerance on both window edges. ViceHook times are time-of-day only, in local time
(`--tz-offset-minutes` = local minus UTC, default 0); play.log meter lines are UTC.
A meter line covers the time since the previous meter line; it counts for a window
only if that whole interval lies inside [open + 1 s, close - 1 s].

Exclusions (fail closed): run level -- DIRECTOR_INCOMPLETE (no END), DIRECTOR_REFUSED
(REFUSE / DORMANT / GAP / LOG_CAP), DIRECTOR_STALL (any STALL); window level -- DIRECTOR_BUDGET
(FIX2: that window's own SELF total over 1% of the window, or more than 10 steps over 1 ms;
never another window), WINDOW_STALL, COUNTER_DISAGREE
(|game_ms - qpc_ms| > max(100, qpc_ms / 50)), NO_WINDOW_LINE, METER_SHORT (< 6 lines),
NOT_WORLD (a line under 500 draws/frame).

V1-8 MO-1c (SECMO-11, option 1): the Rust `mbench analyze-director` output is the single source of
the Director's run and motion verdicts. Every `invalid` code of the analysis is a run exclusion
(e.g. CAMERA_NOT_RENDERING, ANCHOR_UNREACHED, DIRECTOR_NO_END); `window_exclusions` (closed set
CAMERA_DEVIATION, TICK_COVERAGE, PATH_EXHAUSTED) exclude their window; `window_warnings` (closed set
TICK_COVERAGE_WARN) are copied to the window's `warnings`; `codes` are copied to `analysis_codes`.
The analysis must be of this Director log: its line count, WINDOW, MOTION and SKIP facts must equal
the ones parsed here (ANALYSIS_MISMATCH), its keys are a closed set (ANALYSIS_SCHEMA), and an unknown
window code refuses (ANALYSIS_CODE). The Director log's event kinds are a closed set: any other
event refuses (DIRECTOR_LINE). Exit 0 with JSON; exit 2 on unusable input.
Never prints positions (the logs hold none).
"""
import argparse
import datetime as dt
import json
import re
import sys

ALIGN_TOL_S = 1.0
MIN_LINES = 6
WORLD_DRAWS = 500
# FIX2: the per-window Director budget (director_log.rs self_over_budget).
BUDGET_WINDOW_PPM = 10000
BUDGET_SLOW_STEPS = 10
MAX_BYTES = 64 * 1024 * 1024

ANSI = re.compile(r"\x1b\[[0-9;]*m")
METER = re.compile(
    r"^([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,9})?)Z\s+INFO\s+larp_gpu::host: "
    r"([0-9]+(?:\.[0-9]+)?) fps, ([0-9]+(?:\.[0-9]+)?) ms/frame .*?, ([0-9]+) draws/frame;"
)
ELECT = re.compile(r"^\[([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{3})\] plugin scripts run in game script thread [0-9]+ ")
DLINE = re.compile(r"^(0|[1-9][0-9]{0,9}) ([A-Z_]+)((?: [!-~]+)*)$")
# V1-8 MO-1c (SECMO-11): the closed set of Director event kinds (director_log.rs grammar).
# MO-3 (SECMO3-8): DENSITY joins the set.
EVENTS = frozenset(("START", "DORMANT", "ARMED", "SCENE", "READBACK", "WINDOW", "SELF", "MOTION", "DENSITY", "FIRES", "HEARTBEAT",
                    "GAP", "STALL", "REFUSE", "TEARDOWN", "GO", "SKIP", "END"))
ANALYZE_SCHEMA = "lbench-director-analyze/1"
ANALYSIS_KEYS = frozenset(("schema", "director_log", "director", "hook_log", "hook_faults", "plugins_unloaded", "host",
                           "invalid", "codes", "window_exclusions", "window_warnings", "entity_counts", "partial"))
# FIX2: DIRECTOR_BUDGET is per window; a weather mismatch is the warning WEATHER_UNVERIFIED (the older
# WEATHER_DRIFT / WEATHER_PIN_MISMATCH stay accepted for analyses written before FIX2).
WINDOW_EXCLUSIONS = frozenset(("CAMERA_DEVIATION", "TICK_COVERAGE", "PATH_EXHAUSTED", "DENSITY_TICK_MISSED", "CLOCK_DRIFT",
                               "WEATHER_DRIFT", "DIRECTOR_BUDGET"))
WINDOW_WARNINGS = frozenset(("TICK_COVERAGE_WARN", "DENSITY_TICK_WARN", "CLOCK_PIN_MISMATCH", "WEATHER_PIN_MISMATCH", "FIRE_LEFTOVER",
                             "WEATHER_UNVERIFIED"))
# MO-3: which facts a window code needs (motion codes a MOTION line, density codes a DENSITY line;
# the clock/weather codes only the window itself).
MOTION_CODES = frozenset(("CAMERA_DEVIATION", "TICK_COVERAGE", "PATH_EXHAUSTED", "TICK_COVERAGE_WARN"))
DENSITY_CODES = frozenset(("DENSITY_TICK_MISSED", "DENSITY_TICK_WARN"))
DENSITY_KEYS = ("ticks", "frames", "missed")
CODE = re.compile(r"^[A-Z][A-Z0-9_]{0,39}$")
MOTION_KEYS = ("ticks", "frames", "readbacks", "dev_max_dm", "off_ms", "exhausted")


class Refuse(Exception):
    pass


def read_text(path):
    with open(path, "rb") as f:
        b = f.read(MAX_BYTES + 1)
    if len(b) > MAX_BYTES:
        raise Refuse("INPUT_TOO_LARGE")
    return b.decode("utf-8", errors="replace")


def parse_meter(text):
    out = []
    for raw in text.split("\n"):
        line = ANSI.sub("", raw.rstrip("\r"))
        m = METER.match(line)
        if not m:
            continue
        ts = m.group(1)
        if "." in ts:
            head, frac = ts.split(".")
            ts = head + "." + (frac + "000000")[:6]
            t = dt.datetime.strptime(ts, "%Y-%m-%dT%H:%M:%S.%f")
        else:
            t = dt.datetime.strptime(ts, "%Y-%m-%dT%H:%M:%S")
        out.append((t.replace(tzinfo=dt.timezone.utc), float(m.group(2)), float(m.group(3)), int(m.group(4))))
    if len(out) < 2:
        raise Refuse("NO_METER")
    for a, b in zip(out, out[1:]):
        if b[0] <= a[0]:
            raise Refuse("METER_NOT_MONOTONIC")
    return out


def election_utc(text, meter, tz_min):
    hits = [ELECT.match(l.rstrip("\r")) for l in text.split("\n")]
    hits = [h for h in hits if h]
    if not hits:
        raise Refuse("ALIGN_NO_ELECTION")
    if len(hits) > 1:
        raise Refuse("ALIGN_AMBIGUOUS")
    h, mi, s, ms = (int(x) for x in hits[0].groups())
    if h > 23 or mi > 59 or s > 59:
        raise Refuse("ALIGN_BAD_TIME")
    lo = meter[0][0] - dt.timedelta(hours=1)
    hi = meter[-1][0] + dt.timedelta(hours=1)
    cands = []
    for dd in (-1, 0, 1):
        day = meter[0][0].date() + dt.timedelta(days=dd)
        local = dt.datetime(day.year, day.month, day.day, h, mi, s, ms * 1000, tzinfo=dt.timezone.utc)
        u = local - dt.timedelta(minutes=tz_min)
        if lo <= u <= hi:
            cands.append(u)
    if len(cands) != 1:
        raise Refuse("ALIGN_OUT_OF_RANGE")
    return cands[0]


def parse_director(text):
    lines = text.split("\n")
    if not lines or lines[0] != "LBDIRECTOR 1":
        raise Refuse("DIRECTOR_HEADER")
    run = set()
    end = False
    wins = {}
    selfs = []
    facts = {"lines": len(text[:-1].split("\n")) if text.endswith("\n") else -1, "windows": [], "motion": [], "skips": [],
             "density": []}
    open_scene = None
    for raw in lines[1:]:
        if raw == "":
            continue
        if raw == "LOG_CAP":
            run.add("DIRECTOR_REFUSED")
            continue
        m = DLINE.match(raw)
        if not m:
            raise Refuse("DIRECTOR_LINE")
        t = int(m.group(1))
        ev = m.group(2)
        args = m.group(3).split()
        if ev not in EVENTS:
            raise Refuse("DIRECTOR_LINE")
        if ev == "END":
            end = True
        elif ev in ("REFUSE", "DORMANT", "GAP"):
            run.add("DIRECTOR_REFUSED")
        elif ev == "STALL":
            # Only a stall inside a measure window excludes that window (SECFIX8-4b);
            # a stall outside windows (e.g. the game's own world-load hitch) is informational.
            if open_scene is not None:
                wins[open_scene]["ex"].add("WINDOW_STALL")
        elif ev == "SCENE" and len(args) == 2 and args[1] in ("MEASURE_OPEN", "MEASURE_CLOSE"):
            s = int(args[0])
            if args[1] == "MEASURE_OPEN":
                if s in wins or open_scene is not None:
                    raise Refuse("DIRECTOR_WINDOW_ORDER")
                wins[s] = {"open": t, "close": None, "game_ms": None, "qpc_ms": None, "ex": set(), "warn": set(), "motion": False}
                open_scene = s
            else:
                if open_scene != s:
                    raise Refuse("DIRECTOR_WINDOW_ORDER")
                wins[s]["close"] = t
                open_scene = None
        elif ev == "WINDOW":
            s = int(args[0])
            kv = dict(a.split("=", 1) for a in args[1:] if "=" in a)
            if s not in wins or wins[s]["qpc_ms"] is not None:
                raise Refuse("DIRECTOR_WINDOW_ORDER")
            wins[s]["game_ms"] = int(kv["game_ms"])
            wins[s]["qpc_ms"] = int(kv["qpc_ms"])
            facts["windows"].append((s, wins[s]["game_ms"], wins[s]["qpc_ms"]))
        elif ev == "MOTION":
            # V1-8 MO-1c (SECMO-11): the motion verdicts come from the analysis; here only the facts.
            s = int(args[0])
            if s not in wins or wins[s]["qpc_ms"] is None or wins[s]["motion"]:
                raise Refuse("DIRECTOR_WINDOW_ORDER")
            kv = [a.split("=", 1) for a in args[1:]]
            if [k for k, _ in kv] != list(MOTION_KEYS):
                raise Refuse("DIRECTOR_LINE")
            wins[s]["motion"] = True
            facts["motion"].append((s,) + tuple(int(v) for _, v in kv))
        elif ev == "FIRES":
            # MO-4 (SECMO4-1): counts only; FIRE_LEFTOVER comes from the analysis.
            if len(args) != 3 or [a.split("=", 1)[0] for a in args[1:]] != ["stops", "left"]:
                raise Refuse("DIRECTOR_LINE")
            int(args[0])
        elif ev == "DENSITY":
            # MO-3 (SECMO3-8): facts only; the verdicts come from the analysis.
            s = int(args[0])
            if s not in wins or wins[s]["qpc_ms"] is None or wins[s].get("density"):
                raise Refuse("DIRECTOR_WINDOW_ORDER")
            kv = [a.split("=", 1) for a in args[1:]]
            if [k for k, _ in kv] != list(DENSITY_KEYS):
                raise Refuse("DIRECTOR_LINE")
            wins[s]["density"] = True
            facts["density"].append((s,) + tuple(int(v) for _, v in kv))
        elif ev == "SKIP":
            facts["skips"].append(int(args[0]))
        elif ev == "SELF":
            kv = dict(a.split("=", 1) for a in args[1:] if "=" in a)
            hist = kv.get("hist", "").split(",")
            # FIX2: the open (> 1 ms) bucket; a missing or malformed histogram counts as over (fail closed).
            slow = int(hist[7]) if len(hist) == 8 and hist[7].isdigit() else BUDGET_SLOW_STEPS + 1
            int(kv["steps"])
            selfs.append((int(args[0]), slow, int(kv["total_us"])))
    if not end:
        run.add("DIRECTOR_INCOMPLETE")
    for s, slow, total in selfs:
        if s not in wins:
            continue
        w = wins[s].get("qpc_ms") or 0
        if w == 0 or total * 1000000 > BUDGET_WINDOW_PPM * w * 1000 or slow > BUDGET_SLOW_STEPS:
            wins[s]["ex"].add("DIRECTOR_BUDGET")
    for s, w in wins.items():
        if w["close"] is None:
            w["ex"].add("NO_WINDOW_LINE")
        if w["qpc_ms"] is None:
            w["ex"].add("NO_WINDOW_LINE")
        elif abs(w["game_ms"] - w["qpc_ms"]) > max(100, w["qpc_ms"] // 50):
            w["ex"].add("COUNTER_DISAGREE")
    return run, wins, facts


def code_list(v, closed=None):
    if not isinstance(v, list) or not all(isinstance(c, str) and CODE.match(c) for c in v):
        raise Refuse("ANALYSIS_SCHEMA")
    if closed is not None and not set(v) <= closed:
        raise Refuse("ANALYSIS_CODE")
    return v


def is_uint(v):
    return isinstance(v, int) and not isinstance(v, bool) and v >= 0


def apply_analysis(a, run, wins, facts):
    """SECMO-11: take the run and motion verdicts from the Rust analysis of this same Director log."""
    if not isinstance(a, dict) or set(a) != ANALYSIS_KEYS or a["schema"] != ANALYZE_SCHEMA:
        raise Refuse("ANALYSIS_SCHEMA")
    d = a["director"]
    if a["director_log"] != "OK" or not isinstance(d, dict):
        raise Refuse("ANALYSIS_NO_DIRECTOR")
    try:
        got = {
            "lines": d["lines"],
            "windows": [(w["scene"], w["game_ms"], w["qpc_ms"]) for w in d["windows"]],
            "motion": [tuple(m[k] for k in ("scene",) + MOTION_KEYS[:-1]) + (m["exhausted"],) for m in d["motion"]],
            "skips": list(d["skips"]),
            "density": [tuple(x[k] for k in ("scene",) + DENSITY_KEYS) for x in d["density"]],
        }
    except (KeyError, TypeError):
        raise Refuse("ANALYSIS_SCHEMA")
    flat = [got["lines"]] + got["skips"] + [v for r in got["windows"] for v in r] + [v for r in got["motion"] for v in r[:-1]]
    flat += [v for r in got["density"] for v in r]
    if not all(is_uint(v) for v in flat) or not all(isinstance(r[-1], bool) for r in got["motion"]):
        raise Refuse("ANALYSIS_SCHEMA")
    got["motion"] = [r[:-1] + (int(r[-1]),) for r in got["motion"]]
    if got != facts:
        raise Refuse("ANALYSIS_MISMATCH")
    run |= set(code_list(a["invalid"]))
    codes = code_list(a["codes"])
    motion_scenes = {m[0] for m in facts["motion"]}
    density_scenes = {x[0] for x in facts["density"]}
    for key, closed, slot in (("window_exclusions", WINDOW_EXCLUSIONS, "ex"), ("window_warnings", WINDOW_WARNINGS, "warn")):
        v = a[key]
        if not isinstance(v, list):
            raise Refuse("ANALYSIS_SCHEMA")
        seen = set()
        for x in v:
            if not isinstance(x, dict) or set(x) != {"scene", "codes"} or not is_uint(x["scene"]):
                raise Refuse("ANALYSIS_SCHEMA")
            cs = code_list(x["codes"], closed)
            if not cs or x["scene"] in seen or x["scene"] not in wins:
                raise Refuse("ANALYSIS_MISMATCH")
            if (set(cs) & MOTION_CODES and x["scene"] not in motion_scenes) or (set(cs) & DENSITY_CODES and x["scene"] not in density_scenes):
                raise Refuse("ANALYSIS_MISMATCH")
            seen.add(x["scene"])
            wins[x["scene"]][slot] |= set(cs)
    return sorted(set(codes))


def analyze(director_text, vicehook_text, play_text, tz_min, analysis):
    meter = parse_meter(play_text)
    e = election_utc(vicehook_text, meter, tz_min)
    run, wins, facts = parse_director(director_text)
    analysis_codes = apply_analysis(analysis, run, wins, facts)
    tol = dt.timedelta(seconds=ALIGN_TOL_S)
    out = []
    for s in sorted(wins):
        w = wins[s]
        ex = set(w["ex"]) | run
        rec = {"scene": s, "lines": 0}
        if w["close"] is not None:
            lo = e + dt.timedelta(milliseconds=w["open"]) + tol
            hi = e + dt.timedelta(milliseconds=w["close"]) - tol
            sel = [b for a, b in zip(meter, meter[1:]) if a[0] >= lo and b[0] <= hi]
            rec["lines"] = len(sel)
            if sel:
                rec["fps_mean"] = round(sum(x[1] for x in sel) / len(sel), 3)
                rec["fps_min"] = min(x[1] for x in sel)
                rec["ms_per_frame_mean"] = round(sum(x[2] for x in sel) / len(sel), 3)
                if min(x[3] for x in sel) < WORLD_DRAWS:
                    ex.add("NOT_WORLD")
            if len(sel) < MIN_LINES:
                ex.add("METER_SHORT")
        rec["exclusions"] = sorted(ex)
        rec["warnings"] = sorted(w["warn"])
        rec["included"] = not ex
        out.append(rec)
    return {
        "schema": "lbench-vs-window-fps/2",
        "analysis_codes": analysis_codes,
        "election_utc": e.strftime("%Y-%m-%dT%H:%M:%S.%fZ"),
        "align_tolerance_s": ALIGN_TOL_S,
        "run_exclusions": sorted(run),
        "windows": out,
        "included_windows": sum(1 for r in out if r["included"]),
    }


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--director-log", required=True)
    ap.add_argument("--vicehook-log", required=True)
    ap.add_argument("--play-log", required=True)
    ap.add_argument("--analysis", required=True)
    ap.add_argument("--tz-offset-minutes", type=int, default=0)
    a = ap.parse_args(argv)
    if not -14 * 60 <= a.tz_offset_minutes <= 14 * 60:
        print("refused: TZ_OFFSET", file=sys.stderr)
        return 2
    try:
        try:
            analysis = json.loads(read_text(a.analysis))
        except ValueError:
            raise Refuse("ANALYSIS_SCHEMA")
        r = analyze(read_text(a.director_log), read_text(a.vicehook_log), read_text(a.play_log), a.tz_offset_minutes, analysis)
    except Refuse as x:
        print("refused: " + str(x), file=sys.stderr)
        return 2
    except (OSError, ValueError, KeyError, IndexError):
        print("refused: INPUT", file=sys.stderr)
        return 2
    print(json.dumps(r, indent=1, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
