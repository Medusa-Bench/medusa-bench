"""Fixture test for tools/vs-window-fps.py (V1-5b.VS SECVS-15, V1-8 MO-1c SECMO-11).
Run: python -I tools/vs-window-fps-test.py [--mbench <mbench.exe>]

Builds synthetic logs (no game data, no positions) in a temporary folder, runs the
script under `python -I` and checks the per-window numbers and every exclusion.
The `--analysis` input is a synthetic `mbench analyze-director` JSON carrying the
log's own facts (and, per case, verdicts); with `--mbench` the motion cases also run
against the real analyzer's output for a complete two-scene log.
Prints VS WINDOW FPS TEST OK (exit 0) or the failures (exit 1).
"""
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "vs-window-fps.py")
ELECT = "[10:00:00.000] plugin scripts run in game script thread 7 (calls on 36 of 60 frames, 1 threads seen)\n"
VH = "[09:59:50.000] ViceHook 0.6.0 in X\n" + ELECT + "[10:00:10.000] script ticks: 52.0 per second over 10 s, in game script thread 7\n"


def play(fps_at, start_s=0, end_s=400, draws=1200):
    """Meter lines every 5 s from 10:00:00Z + start_s; fps_at(t) gives the fps for the line at t."""
    out = ["2026-12-12T09:59:00.000000Z  INFO larp: starting\n"]
    for t in range(start_s, end_s + 1, 5):
        h, m, s = 10 + t // 3600, (t // 60) % 60, t % 60
        f = fps_at(t)
        out.append(
            "\x1b[2m2026-12-12T%02d:%02d:%02d.%06dZ\x1b[0m  INFO larp_gpu::host: %.1f fps, %.1f ms/frame (0.1 ms preparing), %d draws/frame; dropped per frame: 0\n"
            % (h, m, s, 1000, f, 1000.0 / f, draws)
        )
    return "".join(out)


def dlog(body, end=True):
    s = "LBDIRECTOR 1\n4 START hook=000600 build=1794606036\n57 ARMED records=24 scenes=2 probe=1\n1000 GO\n" + body
    if end:
        s += "400000 END\n"
    return s


W0 = "100000 SCENE 0 MEASURE_OPEN\n160000 SCENE 0 MEASURE_CLOSE\n160000 WINDOW 0 game_ms=60010 qpc_ms=60000\n160001 SELF 0 steps=3000 total_us=6000 max_us=40 hist=1,0,0,0,0,0,0,0\n"
W1 = "250000 SCENE 1 MEASURE_OPEN\n310000 SCENE 1 MEASURE_CLOSE\n310000 WINDOW 1 game_ms=60000 qpc_ms=60000\n310001 SELF 1 steps=3000 total_us=6000 max_us=40 hist=1,0,0,0,0,0,0,0\n"


def fps_two(t):
    if 100 <= t <= 160:
        return 50.0
    if 250 <= t <= 310:
        return 80.0
    return 30.0


def facts(d):
    """The Director facts `mbench analyze-director` serialises for log text `d` (synthetic mirror)."""
    lines = d[:-1].split("\n") if d.endswith("\n") else []
    f = {"lines": len(lines), "windows": [], "motion": [], "skips": [], "density": []}
    for l in lines[1:]:
        a = l.split(" ")
        if len(a) > 2 and a[1] == "WINDOW":
            kv = dict(x.split("=", 1) for x in a[3:])
            f["windows"].append({"scene": int(a[2]), "game_ms": int(kv["game_ms"]), "qpc_ms": int(kv["qpc_ms"]), "counter_disagree": False})
        elif len(a) > 2 and a[1] == "MOTION":
            kv = dict(x.split("=", 1) for x in a[3:])
            m = {"scene": int(a[2])}
            m.update({k: int(v) for k, v in kv.items()})
            m["exhausted"] = bool(m["exhausted"])
            f["motion"].append(m)
        elif len(a) > 2 and a[1] == "SKIP":
            f["skips"].append(int(a[2]))
        elif len(a) > 2 and a[1] == "DENSITY":
            kv = dict(x.split("=", 1) for x in a[3:])
            x = {"scene": int(a[2])}
            x.update({k: int(v) for k, v in kv.items()})
            f["density"].append(x)
    return f


def ana(d, invalid=(), codes=(), wex=(), wwarn=()):
    """A synthetic analysis of log `d`: its facts plus the given verdicts (wex / wwarn: (scene, [codes]))."""
    return {
        "schema": "lbench-director-analyze/1", "director_log": "OK", "director": facts(d), "hook_log": "OK",
        "hook_faults": 0, "plugins_unloaded": 0, "host": {"marker_held": True}, "invalid": list(invalid), "codes": list(codes),
        "window_exclusions": [{"scene": s, "codes": c} for s, c in wex], "window_warnings": [{"scene": s, "codes": c} for s, c in wwarn],
        "entity_counts": "unmeasured", "partial": None,
    }


MBENCH = None


def real_analysis(d, v):
    """The real `mbench analyze-director --json` output for logs d (Director) and v (ViceHook)."""
    with tempfile.TemporaryDirectory() as td:
        for name, text in (("lbench-director.log", d), ("ViceHook.log", v)):
            with open(os.path.join(td, name), "w", newline="\n", encoding="utf-8") as f:
                f.write(text)
        r = subprocess.run([MBENCH, "analyze-director", "--dir", td, "--marker-held", "--json"], capture_output=True, text=True, timeout=60)
    if r.returncode not in (0, 3):
        raise RuntimeError("analyze-director exit %d" % r.returncode)
    return json.loads(r.stdout)


def run(d, v, p, extra=(), analysis=None):
    """analysis: None = the synthetic facts-only analysis of d; a dict = that JSON; a str = raw file text."""
    if analysis is None:
        analysis = ana(d)
    if not isinstance(analysis, str):
        analysis = json.dumps(analysis)
    with tempfile.TemporaryDirectory() as td:
        paths = []
        for name, text in (("d.log", d), ("v.log", v), ("p.log", p), ("a.json", analysis)):
            fp = os.path.join(td, name)
            with open(fp, "w", newline="\n", encoding="utf-8") as f:
                f.write(text)
            paths.append(fp)
        r = subprocess.run(
            [sys.executable, "-I", SCRIPT, "--director-log", paths[0], "--vicehook-log", paths[1], "--play-log", paths[2], "--analysis", paths[3], *extra],
            capture_output=True, text=True, timeout=60,
        )
    return r.returncode, (json.loads(r.stdout) if r.returncode == 0 else r.stderr.strip())


FAILS = []


def check(name, cond, info=""):
    print(("pass " if cond else "FAIL ") + name + ("" if cond else ": " + str(info)))
    if not cond:
        FAILS.append(name)


MO = "310002 MOTION 1 ticks=3000 frames=3000 readbacks=59 dev_max_dm=0 off_ms=0 exhausted=0\n"
W1M = W1 + MO


def scene_log(s, t0, open_ms, motion=None):
    """One complete scene of a real-grammar log (the director_log.rs order), window [open_ms, open_ms + 60 s]."""
    c = open_ms + 60000
    out = ["%d SCENE %d GATE" % (t0, s), "%d SCENE %d PIN" % (t0 + 1, s), "%d SCENE %d STREAM" % (t0 + 2, s),
           "%d SCENE %d TELEPORT" % (t0 + 2000, s), "%d READBACK %d coords 1" % (t0 + 4000, s), "%d SCENE %d STAGE" % (t0 + 4000, s),
           "%d SCENE %d CAMERA" % (t0 + 4001, s), "%d SCENE %d SETTLE" % (open_ms - 60000, s), "%d SCENE %d MEASURE_OPEN" % (open_ms, s),
           "%d SCENE %d MEASURE_CLOSE" % (c, s), "%d WINDOW %d game_ms=60000 qpc_ms=60000 qpc0_ms=987654321" % (c, s),
           "%d SELF %d steps=3000 total_us=6000 max_us=40 hist=3000,0,0,0,0,0,0,0" % (c + 1, s)]
    if motion:
        out.append("%d MOTION %d %s" % (c + 2, s, motion))
    out += ["%d SCENE %d TEARDOWN" % (c + 3, s), "%d TEARDOWN %d 1" % (c + 4, s), "%d SCENE %d DONE" % (c + 5, s)]
    return "\n".join(out) + "\n"


def full_log(motion):
    return ("LBDIRECTOR 1\n4 START hook=000600 build=1794606036\n57 ARMED records=40 scenes=2 probe=1\n1000 GO\n"
            + scene_log(0, 1001, 100000) + scene_log(1, 160010, 250000, motion) + "400000 END\n")


def mo1c():
    """V1-8 MO-1c (SECMO-11): exclusions and warnings come from the analysis; unknown lines refuse."""
    d = dlog(W0 + W1M)
    rc, j = run(d, VH, play(fps_two))
    check("MO-1c clean MOTION window included (no MOTION_UNCHECKED)", rc == 0 and j["included_windows"] == 2 and j["windows"][1]["warnings"] == [], j)
    for code in ("TICK_COVERAGE", "CAMERA_DEVIATION", "PATH_EXHAUSTED"):
        rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=[code], wex=[(1, [code])]))
        check("MO-1c %s excludes its window only" % code,
              rc == 0 and j["windows"][1]["exclusions"] == [code] and j["windows"][0]["included"] and code in j["analysis_codes"], j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=["TICK_COVERAGE_WARN"], wwarn=[(1, ["TICK_COVERAGE_WARN"])]))
    check("MO-1c TICK_COVERAGE_WARN: window included with a warning",
          rc == 0 and j["windows"][1]["included"] and j["windows"][1]["warnings"] == ["TICK_COVERAGE_WARN"], j)
    sk = dlog(W0 + "200000 SKIP 1 CAMERA_NOT_RENDERING\n")
    rc, j = run(sk, VH, play(fps_two), analysis=ana(sk, invalid=["CAMERA_NOT_RENDERING"]))
    check("MO-1c CAMERA_NOT_RENDERING (analysis invalid) excludes every window",
          rc == 0 and "CAMERA_NOT_RENDERING" in j["run_exclusions"] and j["included_windows"] == 0, j)
    for ev in ("6001 READY 0\n", "6001 IDLE_CAMERA 1\n", "6001 PATH 1 x\n"):
        bad = dlog(ev + W0 + W1M)
        rc, j = run(bad, VH, play(fps_two))
        check("MO-1c unknown event %s: refused DIRECTOR_LINE" % ev.split()[1], rc == 2 and "DIRECTOR_LINE" in j, j)
    rc, j = run(dlog(W0 + W1 + MO.replace(" exhausted=0", " idle=0 exhausted=0")), VH, play(fps_two), analysis="{}")
    check("MO-1c MOTION with an idle field: refused DIRECTOR_LINE", rc == 2 and "DIRECTOR_LINE" in j, j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, wex=[(1, ["IDLE_CAMERA"])]))
    check("MO-1c unknown window code: refused ANALYSIS_CODE", rc == 2 and "ANALYSIS_CODE" in j, j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, wwarn=[(1, ["TICK_COVERAGE"])]))
    check("MO-1c exclusion code as a warning: refused ANALYSIS_CODE", rc == 2 and "ANALYSIS_CODE" in j, j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, wex=[(0, ["TICK_COVERAGE"])]))
    check("MO-1c exclusion for a window without MOTION: refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)
    other = dlog(W0 + W1M.replace("ticks=3000", "ticks=2000"))
    rc, j = run(d, VH, play(fps_two), analysis=ana(other))
    check("MO-1c analysis of another log (MOTION differs): refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)
    other = dlog(W0.replace("game_ms=60010", "game_ms=60011") + W1M)
    rc, j = run(d, VH, play(fps_two), analysis=ana(other))
    check("MO-1c analysis of another log (WINDOW differs): refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d + "399999 HEARTBEAT\n"))
    check("MO-1c analysis of another log (line count): refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)
    a = ana(d)
    a["extra"] = 1
    rc, j = run(d, VH, play(fps_two), analysis=a)
    check("MO-1c analysis with an unknown key: refused ANALYSIS_SCHEMA", rc == 2 and "ANALYSIS_SCHEMA" in j, j)
    a = ana(d)
    a["schema"] = "lbench-director-analyze/2"
    rc, j = run(d, VH, play(fps_two), analysis=a)
    check("MO-1c analysis with another schema: refused ANALYSIS_SCHEMA", rc == 2 and "ANALYSIS_SCHEMA" in j, j)
    a = ana(d)
    a["director_log"], a["director"] = "FOREIGN_LINE", None
    rc, j = run(d, VH, play(fps_two), analysis=a)
    check("MO-1c analysis without Director facts: refused ANALYSIS_NO_DIRECTOR", rc == 2 and "ANALYSIS_NO_DIRECTOR" in j, j)
    a = ana(d)
    a["director"]["windows"][0]["qpc_ms"] = 60000.0
    rc, j = run(d, VH, play(fps_two), analysis=a)
    check("MO-1c a float in the analysis: refused ANALYSIS_SCHEMA", rc == 2 and "ANALYSIS_SCHEMA" in j, j)
    a = ana(d, invalid=["lower"])
    rc, j = run(d, VH, play(fps_two), analysis=a)
    check("MO-1c a malformed invalid code: refused ANALYSIS_SCHEMA", rc == 2 and "ANALYSIS_SCHEMA" in j, j)
    rc, j = run(d, VH, play(fps_two), analysis="not json")
    check("MO-1c analysis not JSON: refused ANALYSIS_SCHEMA", rc == 2 and "ANALYSIS_SCHEMA" in j, j)
    with tempfile.TemporaryDirectory() as td:
        r = subprocess.run([sys.executable, "-I", SCRIPT, "--director-log", os.path.join(td, "x"), "--vicehook-log", os.path.join(td, "x"),
                            "--play-log", os.path.join(td, "x")], capture_output=True, text=True, timeout=60)
    check("MO-1c --analysis is required", r.returncode == 2 and "--analysis" in r.stderr, r.stderr)
    if MBENCH is None:
        print("skip MO-1c real-analyzer cases (no --mbench)")
        return
    # The real analyzer's output for complete two-scene logs (scene 1 a camera path).
    for motion, want_ex, want_warn in (
        ("ticks=3000 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", [], []),
        ("ticks=1199 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", ["TICK_COVERAGE"], []),
        ("ticks=1200 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", [], ["TICK_COVERAGE_WARN"]),
        ("ticks=1799 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", [], ["TICK_COVERAGE_WARN"]),
        ("ticks=1800 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", [], []),
        ("ticks=0 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0", ["TICK_COVERAGE"], []),
        ("ticks=3000 frames=3000 readbacks=59 dev_max_dm=80 off_ms=1000 exhausted=0", ["CAMERA_DEVIATION"], []),
        ("ticks=3000 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=1", ["PATH_EXHAUSTED"], []),
    ):
        fl = full_log(motion)
        ra = real_analysis(fl, VH)
        rc, j = run(fl, VH, play(fps_two), analysis=ra)
        ok = rc == 0 and ra["invalid"] == [] and j["windows"][0]["included"] and j["windows"][1]["exclusions"] == want_ex and j["windows"][1]["warnings"] == want_warn
        check("MO-1c real analyzer: %s -> %s %s" % (motion.split(" ")[0], want_ex, want_warn), ok, (rc, ra.get("invalid"), j))
    fl = full_log("ticks=3000 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0")
    cut = fl.index("250000 SCENE 1 MEASURE_OPEN")
    skipped = fl[:fl.index("190000 SCENE 1 SETTLE")] + "165000 SKIP 1 CAMERA_NOT_RENDERING\n165001 SCENE 1 TEARDOWN\n165002 TEARDOWN 1 1\n165003 SCENE 1 DONE\n400000 END\n"
    assert cut > 0
    ra = real_analysis(skipped, VH)
    rc, j = run(skipped, VH, play(fps_two), analysis=ra)
    check("MO-1c real analyzer: camera skip invalidates the run",
          rc == 0 and "CAMERA_NOT_RENDERING" in j["run_exclusions"] and j["included_windows"] == 0, (rc, ra.get("invalid"), j))
    rc, j = run(full_log("ticks=3000 frames=3000 readbacks=59 dev_max_dm=3 off_ms=0 exhausted=0"), VH, play(fps_two), analysis=ra)
    check("MO-1c real analyzer of another log: refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)


def mo3():
    """MO-3 (SECMO3-8): DENSITY facts and the world window codes come from the analysis."""
    dn = "160002 DENSITY 0 ticks=3000 frames=3000 missed=0\n"
    d = dlog(W0 + dn + W1)
    rc, j = run(d, VH, play(fps_two))
    check("MO-3 clean DENSITY window included", rc == 0 and j["included_windows"] == 2, j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=["DENSITY_TICK_MISSED"], wex=[(0, ["DENSITY_TICK_MISSED"])]))
    check("MO-3 DENSITY_TICK_MISSED excludes its window only", rc == 0 and j["windows"][0]["exclusions"] == ["DENSITY_TICK_MISSED"] and j["windows"][1]["included"], j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=["DENSITY_TICK_WARN"], wwarn=[(0, ["DENSITY_TICK_WARN"])]))
    check("MO-3 DENSITY_TICK_WARN: window included with a warning", rc == 0 and j["windows"][0]["included"] and j["windows"][0]["warnings"] == ["DENSITY_TICK_WARN"], j)
    for code in ("CLOCK_DRIFT", "WEATHER_DRIFT"):
        rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=[code], wex=[(1, [code])]))
        check("MO-3 %s excludes a window without MOTION/DENSITY" % code, rc == 0 and j["windows"][1]["exclusions"] == [code] and j["windows"][0]["included"], j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=["WEATHER_UNVERIFIED"], wwarn=[(0, ["WEATHER_UNVERIFIED"]), (1, ["WEATHER_UNVERIFIED"])]))
    check("FIX2 WEATHER_UNVERIFIED: both windows included with a warning",
          rc == 0 and j["included_windows"] == 2 and all(w["warnings"] == ["WEATHER_UNVERIFIED"] for w in j["windows"]), j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, codes=["DIRECTOR_BUDGET"], wex=[(1, ["DIRECTOR_BUDGET"])]))
    check("FIX2 analysis DIRECTOR_BUDGET excludes its window only", rc == 0 and j["windows"][1]["exclusions"] == ["DIRECTOR_BUDGET"] and j["windows"][0]["included"], j)
    rc, j = run(d, VH, play(fps_two), analysis=ana(d, wex=[(1, ["DENSITY_TICK_MISSED"])]))
    check("MO-3 density exclusion for a window without DENSITY: refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)
    rc, j = run(dlog(W0 + dn.replace("missed=0", "missed=0 peds=4") + W1), VH, play(fps_two), analysis="{}")
    check("MO-3 DENSITY with a count field: refused DIRECTOR_LINE", rc == 2 and "DIRECTOR_LINE" in j, j)
    other = dlog(W0 + dn.replace("ticks=3000", "ticks=2999").replace("missed=0", "missed=1") + W1)
    rc, j = run(d, VH, play(fps_two), analysis=ana(other))
    check("MO-3 analysis of another log (DENSITY differs): refused ANALYSIS_MISMATCH", rc == 2 and "ANALYSIS_MISMATCH" in j, j)


def fix4():
    """FIX4: the C Director's FIRES line (inside teardown(): after SCENE <s> TEARDOWN, before TEARDOWN <s> <ok>),
    as in the real v01fx-a log; the real analyzer accepts it and the script keeps both windows."""
    if MBENCH is None:
        print("skip FIX4 real-analyzer case (no --mbench)")
        return
    fl = full_log(None)
    td = "%d SCENE 1 TEARDOWN\n" % 310003
    assert td in fl
    fl = fl.replace(td, td + "310004 FIRES 1 stops=4 left=0\n")
    ra = real_analysis(fl, VH)
    rc, j = run(fl, VH, play(fps_two), analysis=ra)
    check("FIX4 real FIRES order: analyzer OK, both windows included",
          ra["director_log"] == "OK" and ra["invalid"] == [] and rc == 0 and j["included_windows"] == 2, (ra.get("director_log"), ra.get("invalid"), rc, j))
    rc, j = run(fl.replace("FIRES 1 stops=4 left=0", "FIRES 1 left=0 stops=4"), VH, play(fps_two), analysis=ra)
    check("FIX4 FIRES with keys out of order: refused DIRECTOR_LINE", rc == 2 and "DIRECTOR_LINE" in j, j)


def main():
    rc, j = run(dlog(W0 + W1), VH, play(fps_two))
    check("clean: exit 0", rc == 0, j)
    if rc == 0:
        w = {x["scene"]: x for x in j["windows"]}
        check("clean: two windows included", j["included_windows"] == 2 and not j["run_exclusions"], j)
        # Window 0: [101 s, 159 s] holds the lines whose interval (prev, t] fits: t = 110..155 -> 10 lines, all 50.
        check("clean: window 0 fps 50 from 10 lines", w[0]["fps_mean"] == 50.0 and w[0]["lines"] == 10, w[0])
        check("clean: window 1 fps 80", w[1]["fps_mean"] == 80.0 and w[1]["fps_min"] == 80.0, w[1])
        check("clean: boundary lines (30 fps) never inside", w[0]["fps_min"] == 50.0, w[0])
    # Alignment: a +3600 s local offset moves the election to 09:00Z; the windows then miss the 50/80 fps lines.
    rc, j = run(dlog(W0 + W1), VH, play(fps_two, start_s=-3600), ["--tz-offset-minutes", "60"])
    check("tz offset: exit 0 and window 0 sees 30 fps", rc == 0 and j["windows"][0]["fps_mean"] == 30.0, j)
    rc, j = run(dlog(W0.replace("100000 SCENE 0 MEASURE_OPEN\n", "100000 SCENE 0 MEASURE_OPEN\n120000 STALL 0 2500\n") + W1), VH, play(fps_two))
    check("WINDOW_STALL excludes only its own window (SECFIX8-4b)",
          rc == 0 and "WINDOW_STALL" in j["windows"][0]["exclusions"] and j["windows"][1]["included"] and j["run_exclusions"] == [] and j["included_windows"] == 1, j)
    rc2, j2 = run(dlog(W0 + W1).replace("100000 SCENE 0 MEASURE_OPEN\n", "90000 STALL 0 2214\n100000 SCENE 0 MEASURE_OPEN\n"), VH, play(fps_two))
    check("a stall outside every window excludes nothing",
          rc2 == 0 and j2["included_windows"] == 2 and j2["run_exclusions"] == [], j2)
    rc, j = run(dlog(W0.replace("game_ms=60010", "game_ms=61300") + W1), VH, play(fps_two))
    check("COUNTER_DISAGREE excludes window 0 only",
          rc == 0 and j["windows"][0]["exclusions"] == ["COUNTER_DISAGREE"] and j["windows"][1]["included"], j)
    rc, j = run(dlog(W0.replace("game_ms=60010", "game_ms=61200") + W1), VH, play(fps_two))
    check("1200 ms on 60000 is within max(100, 2%)", rc == 0 and j["windows"][0]["included"], j)
    rc, j = run(dlog(W0 + W1 + "320000 REFUSE THREAD_LOST\n"), VH, play(fps_two))
    check("REFUSE excludes every window", rc == 0 and "DIRECTOR_REFUSED" in j["run_exclusions"] and j["included_windows"] == 0, j)
    rc, j = run(dlog(W0 + W1, end=False), VH, play(fps_two))
    check("no END excludes every window", rc == 0 and "DIRECTOR_INCOMPLETE" in j["run_exclusions"] and j["included_windows"] == 0, j)
    # FIX2: the budget is per window and proportionate (1% of the window, or > 10 steps over 1 ms).
    rc, j = run(dlog(W0.replace("total_us=6000", "total_us=90000") + W1), VH, play(fps_two))
    check("FIX2 SELF at 0.15% of the window (old mean rule): both windows included", rc == 0 and j["included_windows"] == 2 and not j["run_exclusions"], j)
    rc, j = run(dlog(W0.replace("total_us=6000", "total_us=600000") + W1), VH, play(fps_two))
    check("FIX2 SELF at exactly 1%: included", rc == 0 and j["included_windows"] == 2, j)
    rc, j = run(dlog(W0.replace("total_us=6000", "total_us=600001") + W1), VH, play(fps_two))
    check("FIX2 SELF over 1%: DIRECTOR_BUDGET excludes window 0 only",
          rc == 0 and j["windows"][0]["exclusions"] == ["DIRECTOR_BUDGET"] and j["windows"][1]["included"] and not j["run_exclusions"], j)
    rc, j = run(dlog(W0.replace("max_us=40 hist=1,0,0,0,0,0,0,0", "max_us=900 hist=0,0,0,0,0,0,1,0") + W1), VH, play(fps_two))
    check("FIX2 one sub-millisecond spike: included", rc == 0 and j["included_windows"] == 2, j)
    rc, j = run(dlog(W0.replace("max_us=40 hist=1,0,0,0,0,0,0,0", "max_us=2500 hist=0,0,0,0,0,0,0,10") + W1), VH, play(fps_two))
    check("FIX2 10 steps over 1 ms: included", rc == 0 and j["included_windows"] == 2, j)
    rc, j = run(dlog(W0.replace("max_us=40 hist=1,0,0,0,0,0,0,0", "max_us=2500 hist=0,0,0,0,0,0,0,11") + W1), VH, play(fps_two))
    check("FIX2 11 steps over 1 ms: window 0 only", rc == 0 and j["windows"][0]["exclusions"] == ["DIRECTOR_BUDGET"] and j["windows"][1]["included"], j)
    rc, j = run(dlog(W0 + W1), VH, play(fps_two, draws=300))
    check("under 500 draws/frame: NOT_WORLD", rc == 0 and all("NOT_WORLD" in w["exclusions"] for w in j["windows"]), j)
    rc, j = run(dlog(W0 + W1), VH, play(fps_two, end_s=130))
    check("meter stops mid-window: METER_SHORT", rc == 0 and "METER_SHORT" in j["windows"][0]["exclusions"], j)
    rc, j = run(dlog("100000 SCENE 0 MEASURE_OPEN\n160000 SCENE 0 MEASURE_CLOSE\n"), VH, play(fps_two))
    check("no WINDOW line: NO_WINDOW_LINE", rc == 0 and "NO_WINDOW_LINE" in j["windows"][0]["exclusions"], j)
    rc, j = run(dlog(W0 + W1), "[09:59:50.000] ViceHook 0.6.0 in X\n", play(fps_two))
    check("no election line: refused", rc == 2 and "ALIGN_NO_ELECTION" in j, j)
    rc, j = run(dlog(W0 + W1), VH + ELECT, play(fps_two))
    check("two election lines: refused", rc == 2 and "ALIGN_AMBIGUOUS" in j, j)
    rc, j = run(dlog(W0 + W1), VH.replace("[10:00:00.000] plugin", "[20:00:00.000] plugin"), play(fps_two))
    check("election outside the meter span: refused", rc == 2 and "ALIGN_OUT_OF_RANGE" in j, j)
    rc, j = run("LBDIRECTOR 2\n", VH, play(fps_two))
    check("bad Director header: refused", rc == 2 and "DIRECTOR_HEADER" in j, j)
    rc, j = run(dlog(W0 + "x SCENE 1 MEASURE_OPEN\n"), VH, play(fps_two))
    check("malformed Director line: refused", rc == 2 and "DIRECTOR_LINE" in j, j)
    rc, j = run(dlog(W0 + W0), VH, play(fps_two))
    check("two windows for one scene: refused", rc == 2 and "DIRECTOR_WINDOW_ORDER" in j, j)
    rc, j = run(dlog("90000 MOTION 0 ticks=1 frames=1 readbacks=0 dev_max_dm=0 off_ms=0 exhausted=0\n" + W0), VH, play(fps_two), analysis="{}")
    check("V1-8 MOTION before its WINDOW: refused", rc == 2 and "DIRECTOR_WINDOW_ORDER" in j, j)
    mo1c()
    mo3()
    fix4()
    rc, j = run(dlog(W0 + W1), VH, "no meter here\n")
    check("no meter lines: refused", rc == 2 and "NO_METER" in j, j)
    print("VS WINDOW FPS TEST " + ("OK" if not FAILS else "FAILED (%d)" % len(FAILS)))
    return 0 if not FAILS else 1


if __name__ == "__main__":
    if sys.argv[1:2] == ["--mbench"] and len(sys.argv) == 3:
        MBENCH = os.path.abspath(sys.argv[2])
    elif sys.argv[1:]:
        print("usage: python -I tools/vs-window-fps-test.py [--mbench <mbench.exe>]")
        sys.exit(2)
    sys.exit(main())
