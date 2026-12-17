<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Check run (about 20 minutes)

One short guided session on the **test copy** that shows whether the newest features work with the real game.
You start it by hand. The script never touches the real install and refuses to start while the game runs.

## Before

- [ ] Close the game and any launcher that could start it.
- [ ] Leave the PC alone during the runs (no clicks in the game window; overlay is fine to watch).
- [ ] Build in place: `mbench.exe` from the main checkout `target\release`.

## Start

```powershell
powershell -ExecutionPolicy Bypass -File tools\check-run\check-run.ps1
```

Options: `-OutDir`, `-Pack` (default `v02-drive`), `-StopWaitMinutes`. Everything is written to
`runs\check-run-<stamp>\`; the sheet is `check-sheet.txt` there.

## What it does

1. `mbench recover` (clean state first).
2. Normal run: `v02-drive`, `--probe vs-drive --spawn`, PresentMon, series-x, 1440p (the full-run-6 flags).
3. Second run, stopped by the script with `mbench pack stop` a few seconds after the first `MEASURE_OPEN`.
4. Third run with `--my-settings`.
5. Pass/fail sheet.

## Automatic checks (the sheet)

| Check | Pass when |
|---|---|
| CROWD lines | at least one `CROWD` line in the Director log, numbers ordered min <= median <= max, samples > 0 |
| RUN_STOPPED + saves | `RUN_STOPPED` reported, record has `saves_restored = true` and `stopped_early = true` |
| Personal tag | record has `personal = true`, preset `my-settings`; card text says so |
| Data folder | `%LOCALAPPDATA%\mbench` has content; nothing new in `%LOCALAPPDATA%\lbench` |
| New log | `lbench.log.jsonl` in each run folder |
| OS events | `os-events.json` in each run folder |

## Manual checks

- [ ] Taskbar progress shows during a run and clears afterwards.
- [ ] Window position is remembered (move the launcher, close, reopen).
- [ ] Overlay shows stage + percent.
- [ ] Stopped run card says partial/stopped.
- [ ] The normal launcher still starts the game afterwards.

## If something fails

Run `mbench recover`, then send `check-sheet.txt` and the three `*.console.txt` files (they hold no paths to
coordinates or personal data beyond your Windows folder names; look before sharing).
Known limits: the script finds the live Director log in a few likely places; if it cannot, it asks you to press
Enter when the overlay shows "Measuring" and sends the stop then. Log field names follow the code at the time of
writing; a FAIL on a name check may be a script issue, so read the detail column.
