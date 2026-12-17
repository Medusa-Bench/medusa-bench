#!/bin/bash
# Template for a recorded multi-part session (Git Bash). Parts run one after the other; the console is
# minimised before each part and the game window is brought forward by the product's focus keeper.
# Usage: tools/session-record.sh <out.mkv> <packs-dir> "<part pack> <extra args>" ...
OUT="$1"; PACKS="$2"; shift 2
HERE="$(cd "$(dirname "$0")" && pwd)"; MB="${MBENCH:-$HERE/../target/release/mbench.exe}"
ffmpeg -hide_banner -loglevel error -f gdigrab -framerate 20 -i desktop -vf "scale=-2:720,format=yuv420p" -c:v libx264 -preset ultrafast -crf 32 -t 7200 "$(cygpath -w "$OUT")" &
FF=$!
for part in "$@"; do
  set -- $part; pack=$1; shift
  powershell -NoProfile -File "$(cygpath -w "$HERE/min-console.ps1")"
  "$MB" pack run --pack "$(cygpath -w "$PACKS/$pack")" --max-launches 1 "$@"
  "$MB" recover; sleep 15
done
powershell -NoProfile -File "$(cygpath -w "$HERE/min-console.ps1")" -Restore
kill $FF 2>/dev/null
