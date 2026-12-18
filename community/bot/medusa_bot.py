#!/usr/bin/env python3
"""Medusa Bench community bot: always-on Fluxer Gateway client.

  python community/bot/medusa_bot.py [--config ../server.toml] [--log-file medusa_bot.log] [--no-console]

Env: FLUXER_BOT_TOKEN, FLUXER_INSTANCE (fluxer.com), FLUXER_GUILD_ID; optional MBENCH_BOT_TOKEN
(name set by [site] token_env) for the results-site bot API. Tokens are never logged or printed.
Features:
  - reaction roles ([reaction_roles])
  - rules gate: react emoji -> role ([rules_gate], only when rules_gate = true)
  - site bridge ([site], off while base_url is empty): polls /api/v1/bot/events, posts accepted results
    to #share-results, keeps the #leaderboard message in step, results counter from /api/v1/stats,
    !mb leaderboard/top/gpu/result/stats/packs/link/claim/me/flag/verify
  - live counters for members/results ([categories] channels with live_stat)
  - welcome on join ([bot])
  - tickets: reaction on #open-a-ticket, !ticket, !close ([tickets])
  - results pipeline: post_result() + JSON inbox dir -> #share-results + #leaderboard + Results counter
  - forum automation: bug-report Needs info tagging + auto-close after N days,
    settings-by-spec auto tags, !solved / !tag / !untag commands ([forums])
Operating it (start, state files, log codes such as MB_GATE_DRIFT): community/bot/RUNBOOK.md.
"""
import argparse
import asyncio
import collections
import json
import logging
import logging.handlers
import os
import random
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import plan_server as ps  # noqa: E402

log = logging.getLogger("medusa")
UA = "medusa-bench-community-bot"
FATAL_CLOSE = {4004, 4010, 4011, 4012}
THREAD_TYPES = (10, 11, 12)
LEADERBOARD_MARKER = "**Medusa Bench Leaderboard**"
LEADERBOARD_FOOTER = "Medusa Bench · score = geometric mean of rendered fps × 100 / 60 · self-reported, unverified"
EMBED_COLOR = 0xFF7A45
RESULT_FOOTER = "Medusa Bench · self-reported, unverified"
DEFAULT_MIN_N = 20
COUNTER_MIN_GAP = 600          # seconds between two renames of the same counter channel
QUEUE_LIMIT = 1000             # gateway events waiting for a handler before the lowest-value ones are dropped
DEFAULT_TICKET_TEXT = ("Hi {mention}, this is your private ticket. Only you and staff can see it. Staff will answer here.\n\n"
                       "{staff}\n\nType `!close` when done: the channel is locked and deleted later.")


def defang(x):
    """Neutralise @everyone, @here and <@id> / <@!id> / <@&id> mentions in every string of a site response
    (a zero-width space after the @), so text from the results site can never ping anyone."""
    if isinstance(x, str):
        return re.sub(r"@(?=(?:everyone|here)\b)", "@\u200b", x, flags=re.I).replace("<@", "<@\u200b")
    if isinstance(x, list):
        return [defang(v) for v in x]
    if isinstance(x, dict):
        return {k: defang(v) for k, v in x.items()}
    return x


def norm_emoji(e):
    return (e or "").replace("\ufe0f", "")


class Redact(logging.Filter):
    """Removes secrets (one token or a list) from every log record."""

    def __init__(self, token):
        super().__init__()
        self.tokens = [t for t in (token if isinstance(token, (list, tuple)) else [token]) if t]

    def filter(self, record):
        if self.tokens:
            msg = str(record.getMessage())
            for t in self.tokens:
                msg = msg.replace(t, "***")
            record.msg = msg
            record.args = ()
        return True


class SiteError(Exception):
    """A results-site call failed. `status` is the HTTP code (None = unreachable); `code` the site's error field."""

    def __init__(self, status, code):
        super().__init__(f"site {status or 'unreachable'}: {code}")
        self.status, self.code = status, code


class SiteClient:
    """Tiny JSON client for the Medusa Bench results site (stdlib urllib, run in a thread).

    Bot routes send `Authorization: Bot <token>`; the token comes from an env var only and never appears in
    errors or logs (error text is the path + the site's error code, never a request/response body dump)."""

    def __init__(self, base_url, token=None, timeout=15, opener=None):
        self.base = (base_url or "").rstrip("/")
        self.token = token or None
        self.timeout = timeout
        self.opener = opener or urllib.request.urlopen

    @property
    def enabled(self):
        return bool(self.base)

    def request(self, method, path, body=None, auth=False):
        if not self.base:
            raise SiteError(None, "not_configured")
        if auth and not self.token:
            raise SiteError(None, "no_token")
        data = json.dumps(body).encode() if body is not None else None
        r = urllib.request.Request(self.base + path, data=data, method=method)
        r.add_header("Accept", "application/json")
        r.add_header("User-Agent", UA)
        if data is not None:
            r.add_header("Content-Type", "application/json")
        if auth:
            r.add_header("Authorization", f"Bot {self.token}")
        try:
            with self.opener(r, timeout=self.timeout) as resp:
                raw = resp.read()
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as e:
            code = "http_error"
            try:
                code = str(json.loads(e.read() or b"{}").get("error") or code)[:60]
            except Exception:
                pass
            raise SiteError(e.code, code) from None
        except (urllib.error.URLError, TimeoutError, OSError, ValueError) as e:
            raise SiteError(None, type(e).__name__) from None

    async def get_json(self, path, auth=False):
        return await asyncio.to_thread(self.request, "GET", path, None, auth)

    async def post_json(self, path, body, auth=False):
        return await asyncio.to_thread(self.request, "POST", path, body, auth)


TIERS = ("self-reported", "validated", "evidence-attached", "staff-reviewed")
OUTLIER = "SCORE_MAD_OUTLIER"
RUN_ID_RE = re.compile(r"^[a-z2-7]{26}$")


def sanitize_display(s):
    """Nickname for the site: no control chars, mentions or markdown, max 64 chars."""
    t = re.sub(r"[\x00-\x1f\x7f<>@`*_~|\\]", "", str(s or ""))
    return re.sub(r"\s+", " ", t).strip()[:64] or None


def fmt_num(v, nd=1):
    n = _num(v)
    return "-" if n is None else f"{n:.{nd}f}"


class Rest:
    def __init__(self, base, token):
        self.base, self.token = base, token

    def request(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        for _ in range(5):
            r = urllib.request.Request(self.base + path, data=data, method=method)
            r.add_header("Authorization", f"Bot {self.token}")
            r.add_header("Content-Type", "application/json")
            r.add_header("User-Agent", UA)
            try:
                with urllib.request.urlopen(r, timeout=30) as resp:
                    raw = resp.read()
                    return json.loads(raw) if raw else {}
            except urllib.error.HTTPError as e:
                raw = e.read()
                text = raw.decode("utf-8", "replace").replace(self.token, "***")[:300]
                if e.code == 429:
                    try:
                        wait = float(json.loads(text).get("retry_after", 5))
                    except Exception:
                        wait = 5
                    time.sleep(wait + 0.5)
                    continue
                raise RuntimeError(f"{method} {path} -> {e.code}: {text}")
        raise RuntimeError(f"{method} {path}: rate limited too long")


class GatewayClosed(Exception):
    def __init__(self, code=None):
        super().__init__(f"closed {code}")
        self.code = code


class Gateway:
    """Identify / heartbeat / resume / reconnect loop. `connect(url)` returns an object with
    async send(str), recv() -> str|bytes (raises GatewayClosed), close()."""

    def __init__(self, url, token, on_dispatch, connect, sleep=asyncio.sleep, max_sessions=None):
        self.url, self.token, self.on_dispatch, self.connect, self.sleep = url, token, on_dispatch, connect, sleep
        self.seq, self.session_id = None, None
        self.max_sessions, self.sessions = max_sessions, 0   # max_sessions is for tests

    async def run(self):
        backoff = 1
        while self.max_sessions is None or self.sessions < self.max_sessions:
            self.sessions += 1
            try:
                await self.session()
                backoff = 1
            except GatewayClosed as e:
                log.warning("gateway closed (%s)", e.code)
                if e.code in FATAL_CLOSE:
                    log.error("MB_GATEWAY_FATAL close code %s (bad token, version or shard): stopping", e.code)
                    return e.code
                if e.code == 4008:
                    backoff = max(backoff, 30)
            except Exception as e:
                log.warning("gateway error: %s", str(e).replace(self.token, "***"))
            await self.sleep(backoff + random.random())
            backoff = min(backoff * 2, 60)

    async def session(self):
        ws = await self.connect(self.url)
        hb = None
        acked = True
        try:
            hello = json.loads(await ws.recv())
            if hello.get("op") != 10:
                raise RuntimeError("expected Hello")
            interval = hello["d"]["heartbeat_interval"] / 1000

            async def beat():
                nonlocal acked
                await self.sleep(interval * random.random())
                while True:
                    if not acked:
                        log.warning("no heartbeat ack: reconnecting")
                        await ws.close(4009)
                        return
                    acked = False
                    await ws.send(json.dumps({"op": 1, "d": self.seq}))
                    await self.sleep(interval)

            hb = asyncio.ensure_future(beat())
            if self.session_id and self.seq is not None:
                log.info("resuming session")
                await ws.send(json.dumps({"op": 6, "d": {"token": self.token, "session_id": self.session_id, "seq": self.seq}}))
            else:
                await ws.send(json.dumps({"op": 2, "d": {"token": self.token,
                              "properties": {"os": "Windows", "browser": "Medusa Bench Bot", "device": "bot"}}}))
            while True:
                msg = json.loads(await ws.recv())
                op = msg.get("op")
                if msg.get("s") is not None:
                    self.seq = msg["s"]
                if op == 0:
                    if msg["t"] == "READY":
                        self.session_id = msg["d"].get("session_id")
                        log.info("gateway ready")
                    try:
                        await self.on_dispatch(msg["t"], msg.get("d") or {})
                    except Exception as e:
                        log.exception("handler error in %s: %s", msg["t"], e)
                elif op == 11:
                    acked = True
                elif op == 1:
                    await ws.send(json.dumps({"op": 1, "d": self.seq}))
                elif op == 7:
                    log.info("server asked to reconnect")
                    return
                elif op == 9:
                    log.info("invalid session: re-identifying")
                    self.session_id, self.seq = None, None
                    await self.sleep(1 + random.random() * 4)
                    await ws.send(json.dumps({"op": 2, "d": {"token": self.token,
                                  "properties": {"os": "Windows", "browser": "Medusa Bench Bot", "device": "bot"}}}))
        finally:
            if hb:
                hb.cancel()
            try:
                await ws.close()
            except Exception:
                pass


class Dispatcher:
    """Runs gateway events off the read loop, so reading, heartbeat acks and resumes never wait on REST calls.

    Events go into one ordered lane per channel (guild-level events share the "guild" lane), each lane drained by its
    own task. READY and GUILD_CREATE are barriers: other lanes wait until they are handled, so setup still runs before
    later events, as when every handler was awaited in the read loop. The backlog is bounded (`limit`): when full, the
    oldest queued low-value event (value 0: counter-only work) is dropped first, otherwise the new event is dropped;
    each drop logs one MB_QUEUE_DROP line. Events nobody handles (`wanted`) are not queued at all."""

    BARRIERS = ("READY", "GUILD_CREATE")

    def __init__(self, handler, value=lambda t, d: 1, wanted=lambda t: True, limit=QUEUE_LIMIT):
        self.handler, self.value, self.wanted, self.limit = handler, value, wanted, limit
        self.lanes = {}          # lane key -> deque of (type, data)
        self.tasks = {}          # lane key -> task draining it
        self.size = 0
        self.dropped = 0
        self.barriers = 0
        self.clear = asyncio.Event()
        self.clear.set()

    @staticmethod
    def lane(t, d):
        if t in Dispatcher.BARRIERS:
            return "guild"
        if t.startswith("THREAD_") and d.get("id") and t != "THREAD_LIST_SYNC":
            return "ch:" + str(d["id"])            # a thread is a channel: keep it in step with its messages
        if d.get("channel_id"):
            return "ch:" + str(d["channel_id"])
        return "guild"

    def _drop(self, t, why):
        self.dropped += 1
        log.warning("MB_QUEUE_DROP dropped %s event (%s; backlog %d, %d dropped since start)", t, why, self.size, self.dropped)

    def _shed(self, t, d):
        """Backlog full: drop the oldest queued low-value event and accept the new one, else drop the new one."""
        for lane in self.lanes.values():
            for item in lane:
                if self.value(*item) <= 0:
                    lane.remove(item)
                    self.size -= 1
                    self._drop(item[0], "backlog full, lowest value first")
                    return True
        self._drop(t, "backlog full")
        return False

    async def submit(self, t, d):
        """Called from the gateway read loop: queues the event and returns at once."""
        if not self.wanted(t):
            return
        if t in self.BARRIERS:
            self.barriers += 1
            self.clear.clear()
        elif self.size >= self.limit and not self._shed(t, d):
            return
        key = self.lane(t, d)
        self.lanes.setdefault(key, collections.deque()).append((t, d))
        self.size += 1
        if key not in self.tasks:
            self.tasks[key] = asyncio.ensure_future(self._drain(key))

    async def _drain(self, key):
        lane = self.lanes[key]
        try:
            while lane:
                if key != "guild":
                    await self.clear.wait()        # setup (READY/GUILD_CREATE) first
                if not lane:
                    break
                t, d = lane.popleft()
                self.size -= 1
                try:
                    await self.handler(t, d)
                except Exception as e:
                    log.exception("handler error in %s: %s", t, e)
                finally:
                    if t in self.BARRIERS:
                        self.barriers -= 1
                        if self.barriers <= 0:
                            self.barriers = 0
                            self.clear.set()
        finally:
            self.tasks.pop(key, None)
            if not lane:
                self.lanes.pop(key, None)

    async def idle(self):
        """Wait until every queued event has been handled (tests and shutdown)."""
        while self.tasks:
            await asyncio.gather(*list(self.tasks.values()), return_exceptions=True)

    def close(self):
        for task in list(self.tasks.values()):
            task.cancel()


def _num(v, default=None):
    try:
        if isinstance(v, bool):
            return default
        return float(v)
    except (TypeError, ValueError):
        return default


def fps_from_score(score):
    """Rendered fps equivalent of a score (score = geometric mean rendered fps * 100 / 60)."""
    s = _num(score)
    return None if s is None else s * 60.0 / 100.0


def _fg_on(v):
    """Interpret frame-generation values from site events and local/inbox results."""
    if isinstance(v, bool):
        return v
    if isinstance(v, (int, float)):
        return v != 0
    s = str(v or "").strip().lower()
    return s in ("on", "1", "true", "yes", "enabled")


def _iso_ts(s):
    """Parse an ISO8601 timestamp to epoch seconds; None on failure."""
    if not s:
        return None
    try:
        if s.endswith("Z"):
            s = s[:-1] + "+00:00"
        return datetime.fromisoformat(s).timestamp()
    except Exception:
        return None


RELEASES_REPO = "Medusa-Bench/medusa-bench"


def _fmt_mb(size):
    n = _num(size)
    return f"{n / 1048576:.1f} MB" if n else ""


def release_embed(rel, repo=RELEASES_REPO):
    """GitHub release JSON -> the rich #releases embed (title, notes, Download / SHA-256 / Verify fields)."""
    tag = str(rel.get("tag_name") or "")
    title = str(rel.get("name") or f"Medusa Bench {tag.lstrip('v')}").strip()
    raw_body = (rel.get("body") or "").replace("\r\n", "\n").replace("\r", "\n")
    body = re.sub(r"(?ms)^#{1,4}\s*SHA-?256\b.*\Z", "", raw_body)                                   # hash section -> field
    body = re.sub(r"(?ms)^```[a-z]*\n(?:(?!```).)*Get-FileHash(?:(?!```).)*\n```[ \t]*\n?", "", body)  # verify snippet -> field
    body = re.sub(r"(?m)^SHA-?256\b.*\n?", "", body)
    lines = body.split("\n")
    if lines and re.match(r"^#{1,2}\s+", lines[0]) and any(x and x in lines[0] for x in (title, tag, "Medusa Bench")):
        lines = lines[1:]                                                                             # the title is the embed title
    out = []
    for ln in lines:
        h = re.match(r"^#{1,4}\s+(.*\S)\s*$", ln)
        out.append(f"**{h.group(1)}**" if h else ("• " + ln[2:] if ln.startswith("- ") else ln))
    body = re.sub(r"\n{3,}", "\n\n", "\n".join(out)).strip()
    if rel.get("prerelease"):
        body = ("**Pre-release build.**\n\n" + body).strip()
    if len(body) > 3900:
        body = body[:3900].rsplit("\n", 1)[0].rstrip() + "\n…"
    assets = rel.get("assets") or []
    zip_a = next((a for a in assets if str(a.get("name", "")).lower().endswith(".zip")), None)
    sums_a = next((a for a in assets if str(a.get("name", "")).upper() == "SHA256SUMS"), None)
    sha = ""
    if zip_a and str(zip_a.get("digest") or "").startswith("sha256:"):
        sha = zip_a["digest"].split(":", 1)[1]
    if not sha:
        m = re.search(r"\b([0-9a-f]{64})\b", raw_body.lower())
        sha = m.group(1) if m else ""
    fields = []
    if zip_a:
        size = _fmt_mb(zip_a.get("size"))
        fields.append({"name": "Download", "inline": False,
                       "value": f"[{zip_a['name']}]({zip_a.get('browser_download_url') or ''})" + (f" · {size}" if size else "")})
    if sha:
        fields.append({"name": "SHA-256", "value": f"`{sha}`", "inline": False})
    if zip_a and sums_a:
        fields.append({"name": "Verify", "inline": False,
                       "value": f"[SHA256SUMS]({sums_a.get('browser_download_url') or ''}) · `Get-FileHash .\\{zip_a['name']} -Algorithm SHA256`"})
    return {"title": title, "description": body,
            "url": rel.get("html_url") or f"https://github.com/{repo}/releases/tag/{tag}",
            "color": EMBED_COLOR, "footer": {"text": f"Medusa Bench · github.com/{repo}"}, "fields": fields}


def fetch_releases(repo=RELEASES_REPO, opener=urllib.request.urlopen):
    """Published releases from the GitHub API, newest first."""
    req = urllib.request.Request(f"https://api.github.com/repos/{repo}/releases?per_page=10",
                                 headers={"User-Agent": UA, "Accept": "application/vnd.github+json"})
    with opener(req, timeout=20) as r:
        return json.loads(r.read())


class Medusa:
    def __init__(self, cfg, guild, rest, sleep=asyncio.sleep, state_file=None, now=time.time, site=None):
        self.cfg, self.guild, self.rest, self.sleep, self.now = cfg, str(guild), rest, sleep, now
        self.state_file = Path(state_file) if state_file else None
        self.site_cfg = cfg.get("site") or {}
        # site=None and an empty [site] base_url -> no site: every site-backed feature falls back or says so.
        self.site = site if site is not None else (SiteClient(self.site_cfg.get("base_url")) if self.site_cfg.get("base_url") else None)
        self.lb_dirty = None        # pending leaderboard.updated data (debounced)
        self.lb_last = -1e9
        self.event_failures = {}    # event id -> failed attempts (skip after 5)
        self.flag_last = {}         # user id -> time of last !mb flag
        self.state = {"tickets": {}, "results": [], "watch": {}, "seen_threads": [],
                      "events_since": None, "seen_events": [], "announcements": {}, "announced_releases": []}
        if self.state_file and self.state_file.exists():
            try:
                raw = json.loads(self.state_file.read_text(encoding="utf-8"))
                if isinstance(raw, dict) and "tickets" in raw:
                    self.state.update({k: raw.get(k, self.state[k]) for k in self.state})
                elif isinstance(raw, dict):   # legacy tickets.json
                    self.state["tickets"] = raw
            except Exception as e:
                log.warning("could not read state file: %s", e)
        self.tickets = self.state["tickets"]
        self.results = self.state["results"]
        self.watch = self.state["watch"]                 # thread_id -> bug-report watch info
        self.seen_threads = list(self.state["seen_threads"])[:500]
        self.last_open = {}    # user id -> time of last ticket request
        self.ticket_msg = None
        self.bot_id = None
        self.member_count = None
        self.watch_rr = {}     # message_id -> {normalised emoji: role id}  (reaction roles)
        self.watch_channel = None
        self.gate = None       # (channel_id, message_id, emoji, role_id)
        self.chan_ids = {}
        self.threads = {}      # thread id -> thread object
        self.forums = {}       # forum kind -> {"channel_id", "tags", "cfg"}
        self.forum_by_channel = {}  # forum channel id -> kind
        self.channels = []
        self.roles = {}
        self.ready_done = False
        self.opts = cfg.get("bot", {})
        self.results_cfg = cfg.get("results", {})
        self.releases_cfg = cfg.get("releases") or {}
        self.releases_ch = None      # #releases channel id (release announcements)
        self.rel_webhook = None      # cached {"id", "token"} of the #releases incoming webhook (None = not looked up, {} = none)
        self.gate_drift = False      # rules_gate = false in config, but the server still hides member categories
        self.counter_last = {}       # counter channel id -> time of the last rename attempt
        self.site_runs = None        # runs_valid from the last /api/v1/stats read (None = unknown, use local count)
        self._warned = set()         # keys of MB_* warnings already logged once

    def warn_once(self, key, msg, *args):
        if key not in self._warned:
            self._warned.add(key)
            log.warning(msg, *args)

    # ---------------------------------------------------------------- state
    def save(self):
        if not self.state_file:
            return
        self.state["tickets"] = self.tickets
        self.state["results"] = self.results
        self.state["watch"] = self.watch
        self.state["seen_threads"] = self.seen_threads[-500:]
        self.state["seen_events"] = self.state["seen_events"][-500:]
        ann = self.state["announcements"]
        while len(ann) > 2000:
            ann.pop(next(iter(ann)))
        try:
            self.state_file.write_text(json.dumps(self.state, indent=1), encoding="utf-8")
        except Exception as e:
            log.warning("could not save state: %s", e)

    def mark_seen(self, tid):
        if tid not in self.seen_threads:
            self.seen_threads.append(tid)
            self.seen_threads = self.seen_threads[-500:]
            self.save()

    # ---------------------------------------------------------------- dispatch
    async def call(self, method, path, body=None):
        return await asyncio.to_thread(self.rest.request, method, path, body)

    async def on_dispatch(self, t, d):
        if t == "READY":
            self.bot_id = (d.get("user") or {}).get("id")
        elif t == "GUILD_CREATE" and str(d.get("id")) == self.guild:
            if d.get("member_count") is not None:
                self.member_count = d["member_count"]
            for th in d.get("threads") or []:
                self.cache_thread(th)
            await self.setup()
        elif t == "GUILD_COUNTS_UPDATE":
            for c in d.get("counts", []):
                if str(c.get("guild_id")) == self.guild:
                    self.member_count = c.get("member_count")
                    await self.stats_tick(refresh=False)
        elif t == "GUILD_MEMBER_ADD" and str(d.get("guild_id")) == self.guild:
            if self.member_count is not None:
                self.member_count += 1
            await self.welcome(d)
            await self.stats_tick(refresh=False)
        elif t == "GUILD_MEMBER_REMOVE" and str(d.get("guild_id")) == self.guild:
            if self.member_count:
                self.member_count -= 1
            await self.stats_tick(refresh=False)
        elif t == "MESSAGE_CREATE" and str(d.get("guild_id")) == self.guild:
            await self.on_message(d)
        elif t == "MESSAGE_CREATE" and not d.get("guild_id"):
            await self.on_dm(d)
        elif t in ("MESSAGE_REACTION_ADD", "MESSAGE_REACTION_REMOVE") and str(d.get("guild_id")) == self.guild:
            await self.on_reaction(t == "MESSAGE_REACTION_ADD", d)
        elif t == "THREAD_CREATE":
            await self.on_thread_create(d)
        elif t == "THREAD_UPDATE":
            self.cache_thread(d)
        elif t == "THREAD_DELETE":
            tid = str(d.get("id"))
            self.threads.pop(tid, None)
            if tid in self.watch:
                del self.watch[tid]
                self.save()
        elif t == "THREAD_LIST_SYNC":
            for th in d.get("threads") or []:
                self.cache_thread(th)
            for tid in d.get("channel_ids") or []:
                for x in d.get("threads") or []:
                    if str(x.get("parent_id")) == str(tid):
                        self.cache_thread(x)

    HANDLED = frozenset({"READY", "GUILD_CREATE", "GUILD_COUNTS_UPDATE", "GUILD_MEMBER_ADD", "GUILD_MEMBER_REMOVE",
                         "MESSAGE_CREATE", "MESSAGE_REACTION_ADD", "MESSAGE_REACTION_REMOVE", "THREAD_CREATE",
                         "THREAD_UPDATE", "THREAD_DELETE", "THREAD_LIST_SYNC"})

    def event_value(self, t, d):
        """0 = only feeds the live counters (first to drop when the event backlog is full); 1 = everything else."""
        if t in ("GUILD_COUNTS_UPDATE", "GUILD_MEMBER_REMOVE"):
            return 0
        if t == "GUILD_MEMBER_ADD" and not self.opts.get("welcome_on_join"):
            return 0
        return 1

    def cache_thread(self, th):
        tid = str(th.get("id") or "")
        if not tid:
            return
        merged = dict(self.threads.get(tid, {}))
        merged.update(th)
        self.threads[tid] = merged
        if str(merged.get("guild_id") or self.guild) != self.guild:
            self.threads.pop(tid, None)

    # ---------------------------------------------------------------- setup
    async def find_message(self, channel_id, marker):
        try:
            msgs = await self.call("GET", f"/channels/{channel_id}/messages?limit=100") or []
        except Exception as e:
            log.warning("could not read messages in channel %s: %s", channel_id, e)
            return None
        for m in msgs:
            if self._marker_match(m.get("content"), marker):
                return m["id"]
            for e in m.get("embeds") or []:
                if self._marker_match(e.get("title"), marker):
                    return m["id"]
        return None

    @staticmethod
    def _marker_match(text, marker):
        t = (text or "").strip()
        return bool(t) and (t.startswith(marker) or t.lstrip("*").startswith(marker.strip("*")))

    async def setup(self):
        """Resolve role ids, locate messages, seed reactions. Safe to repeat."""
        cfg = self.cfg
        role_list = await self.call("GET", f"/guilds/{self.guild}/roles") or []
        roles = {r["name"]: r["id"] for r in role_list if r.get("name") and r.get("id")}
        chans = await self.call("GET", f"/guilds/{self.guild}/channels") or []
        self.roles, self.channels = roles, chans

        def cid(name):
            for c in chans:
                base = c.get("name", "")
                if base == name or base.endswith("\u30fb" + name):
                    return c["id"]
            return None

        def need_channel(name, what):
            c = cid(name)
            if not c:
                self.warn_once(("channel", name), "MB_CHANNEL_MISSING channel #%s is not on the server: %s is off", name, what)
            return c

        def need_role(name, what):
            r = roles.get(name)
            if not r:
                self.warn_once(("role", name), "MB_ROLE_MISSING role %s is not on the server: %s skipped", name, what)
            return r

        self.chan_ids = {k: cid(k) for k in {cfg.get("bot", {}).get("welcome_channel", "welcome"), "rules", "roles"}}
        if self.opts.get("welcome_on_join"):
            need_channel(self.opts.get("welcome_channel", "welcome"), "the welcome message")

        # reaction roles (entries whose role is missing are skipped: no reaction, no grant)
        rr = cfg["reaction_roles"]
        rc = need_channel(rr["channel"], "reaction roles")
        self.watch_rr = {}
        if rc:
            mid = await self.find_message(rc, rr["intro"].strip()[:40])
            if mid:
                entries = [e for g in rr["groups"] for e in g["entries"]
                           if need_role(e["role"], f"its reaction {e['emoji']} in #{rr['channel']}")]
                self.watch_rr[mid] = {norm_emoji(e["emoji"]): roles[e["role"]] for e in entries}
                self.watch_channel = rc
                for e in entries:
                    await self.add_reaction(rc, mid, e["emoji"])
                log.info("reaction-role message found (%d emojis)", len(self.watch_rr[mid]))
            else:
                self.warn_once(("message", "reaction_roles"), "MB_MESSAGE_MISSING reaction-role message not found in #%s "
                               "(post it with plan_server.py sync --post)", rr["channel"])

        # rules gate. rules_gate = false only switches it off when the server agrees: if the live permissions still
        # hide member categories from @everyone, the gate stays on so nobody is locked out (MB_GATE_DRIFT).
        rg = cfg.get("rules_gate")
        self.gate = None
        self.gate_drift = False
        if rg:
            want = bool(rg.get("rules_gate"))
            if not want:
                hidden = self.hidden_member_categories(chans, role_list)
                if hidden:
                    self.gate_drift = want = True
                    log.warning("MB_GATE_DRIFT server.toml has rules_gate = false, but the server hides %s from @everyone. "
                                "Still granting %s on #%s so new members can see the server. Fix: run plan_server.py sync "
                                "(dry-run, then --execute) to open those categories, or set rules_gate = true.",
                                ", ".join(hidden), rg["role"], rg["channel"])
                else:
                    log.info("MB_GATE_OFF rules gate is off ([rules_gate] rules_gate = false) and the server agrees")
            if want:
                gc = need_channel(rg["channel"], "the rules gate")
                marker = cfg["messages"][rg["message"]]["text"].strip().splitlines()[0]
                gm = await self.find_message(gc, marker) if gc else None
                gr = need_role(rg["role"], "the rules gate")
                if gm and gr:
                    self.gate = (gc, gm, norm_emoji(rg["emoji"]), gr)
                    await self.add_reaction(gc, gm, rg["emoji"])
                    log.info("MB_GATE_ON rules gate active (role %s)%s", rg["role"], " because of MB_GATE_DRIFT" if self.gate_drift else "")
                else:
                    log.warning("MB_GATE_BROKEN rules gate wanted but %s: new members cannot get %s",
                                "the rules message was not found" if not gm else f"role {rg['role']} is missing", rg["role"])

        # tickets
        self.ticket_channel = None
        self.log_channel = cid("mod-log")
        tk = cfg.get("tickets")
        if tk:
            tc = need_channel(tk["channel"], "ticket reactions")
            self.ticket_channel = tc
            self.ticket_cat = next((c.get("parent_id") for c in chans if c["id"] == tc), None)
            if tk.get("log_channel"):
                self.log_channel = need_channel(tk["log_channel"], "the mod log") or self.log_channel
            for name in dict.fromkeys(list(tk.get("staff_roles", [])) + list(tk.get("deny_roles", ["Member"]))):
                need_role(name, "its ticket access entry")
            self.ticket_msg = await self.find_message(tc, cfg["messages"][tk["message"]]["text"].strip().splitlines()[0]) if tc else None
            if self.ticket_msg:
                await self.add_reaction(tc, self.ticket_msg, tk["emoji"])
                log.info("ticket message found")
            elif tc:
                self.warn_once(("message", "ticket"), "MB_MESSAGE_MISSING ticket message not found in #%s: only !ticket works", tk["channel"])
        if self.opts.get("welcome_on_join") and ps.placeholders(self.opts.get("welcome_text", "")):
            self.warn_once(("placeholder", "welcome_text"), "MB_PLACEHOLDER [bot] welcome_text still has %s: welcome messages are not posted",
                           ", ".join(ps.placeholders(self.opts.get("welcome_text", ""))))
        if tk and ps.placeholders(tk.get("template", "")):
            self.warn_once(("placeholder", "ticket"), "MB_PLACEHOLDER [tickets] template still has %s: tickets use a short built-in text",
                           ", ".join(ps.placeholders(tk.get("template", ""))))

        # results channels
        self.leaderboard_ch = need_channel(self.results_cfg.get("leaderboard_channel", "leaderboard"), "the #leaderboard message")
        self.share_ch = need_channel(self.results_cfg.get("share_channel", "share-results"), "result posts")
        # releases: rich announcement for every new GitHub release (posted through the #releases webhook when there is one)
        self.releases_ch = cid(self.releases_cfg.get("channel", "releases")) if self.releases_cfg.get("enabled", True) else None
        base_dir = self.state_file.parent if self.state_file else Path.cwd()
        self.inbox_dir = base_dir / self.results_cfg.get("inbox_dir", "results_inbox")
        try:
            self.inbox_dir.mkdir(parents=True, exist_ok=True)
        except Exception as e:
            log.warning("could not create results inbox: %s", e)

        # forums (tags resolved from channel available_tags)
        self.forums = {}
        self.forum_by_channel = {}
        for kind, fcfg in (cfg.get("forums") or {}).items():
            fc = cid(fcfg.get("channel", ""))
            if not fc:
                log.warning("forum channel for %s not found", kind)
                continue
            chan = next((c for c in chans if c["id"] == fc), {})
            tags = {str(t.get("name", "")).lower(): t.get("id") for t in (chan.get("available_tags") or [])}
            self.forums[kind] = {"channel_id": fc, "tags": tags, "cfg": fcfg, "name": chan.get("name", kind)}
            self.forum_by_channel[fc] = kind
        if self.forums:
            log.info("forums active: %s", ", ".join(f"{k} ({len(v['tags'])} tags)" for k, v in self.forums.items()))

        # active threads: cache + process unseen ones from the last 14 days
        try:
            active = await self.call("GET", f"/guilds/{self.guild}/threads/active")
            for th in (active or {}).get("threads") or []:
                self.cache_thread(th)
                if str(th.get("parent_id")) in self.forum_by_channel:
                    await self.on_thread_create(th, startup=True)
        except Exception as e:
            log.warning("could not list active threads: %s", e)

        if self.member_count is None:
            try:
                g = await self.call("GET", f"/guilds/{self.guild}")
                self.member_count = g.get("member_count")
            except Exception as e:
                log.warning("could not read member count: %s", e)

        self.ready_done = True
        log.info("MB_READY setup done: %d reaction roles, rules gate %s, %d forums, site %s", sum(len(v) for v in self.watch_rr.values()),
                 "on" if self.gate else "off", len(self.forums), "on" if self.site else "off")
        await self.stats_tick()
        await self.process_inbox()

    def hidden_member_categories(self, chans, role_list):
        """Names of member categories (the ones the rules gate would hide: not public, not role-gated, open to @everyone
        by their preset) that the live channel data hides from @everyone. Categories not found live are skipped."""
        view = 1 << ps.PERM_BITS["VIEW_CHANNEL"]
        everyone = next((r for r in role_list if str(r.get("id")) == self.guild), {})
        try:
            base_view = bool(int(everyone["permissions"]) & view) if everyone.get("permissions") is not None else None
        except (TypeError, ValueError):
            base_view = None
        hidden = []
        for cat in ps.active(self.cfg.get("categories", [])):
            if cat.get("public") or ps.role_gates(cat, None):
                continue
            prof = (self.cfg.get("presets", {}).get(cat.get("preset")) or {}).get("@everyone")
            if not prof or ps.overwrite_for(self.cfg, prof)[1] & view:
                continue                                   # hidden by design (staff-only and similar)
            live = next((c for c in chans if c.get("type") == 4 and ps._name_match(c.get("name", ""), cat, self.cfg, False)), None)
            if not live:
                continue
            ow = next((o for o in live.get("permission_overwrites") or [] if str(o.get("id")) == self.guild), None) or {}
            try:
                allow, deny = int(ow.get("allow") or 0), int(ow.get("deny") or 0)
            except (TypeError, ValueError):
                continue
            if deny & view or (base_view is False and not allow & view):
                hidden.append(cat["name"])
        return hidden

    async def add_reaction(self, channel, message, emoji):
        try:
            await self.call("PUT", f"/channels/{channel}/messages/{message}/reactions/{urllib.parse.quote(emoji)}/@me")
            await self.sleep(0.5)
        except Exception as e:
            log.warning("could not seed reaction %s: %s", emoji, e)

    async def mod_log(self, text):
        if getattr(self, "log_channel", None):
            try:
                await self.call("POST", f"/channels/{self.log_channel}/messages", {"content": text})
            except Exception as e:
                log.warning("mod-log post failed: %s", e)

    # ---------------------------------------------------------------- reactions
    async def on_reaction(self, added, d):
        uid, mid = str(d.get("user_id")), str(d.get("message_id"))
        if uid == str(self.bot_id) or not self.ready_done:
            return
        emoji = norm_emoji((d.get("emoji") or {}).get("name"))
        tk = self.cfg.get("tickets")
        if tk and added and mid == self.ticket_msg and emoji == norm_emoji(tk["emoji"]):
            await self.open_ticket(uid, d.get("member"))
            try:   # clear the reaction so it can be used again
                await self.call("DELETE", f"/channels/{d['channel_id']}/messages/{mid}/reactions/{urllib.parse.quote(tk['emoji'])}/{uid}")
            except Exception:
                pass
            return
        if self.gate and mid == self.gate[1] and emoji == self.gate[2]:
            if added:
                await self.set_role(True, uid, self.gate[3], "member gate")
            return
        role = self.watch_rr.get(mid, {}).get(emoji)
        if role:
            await self.set_role(added, uid, role, "reaction role")

    async def set_role(self, add, uid, role_id, why):
        try:
            await self.call("PUT" if add else "DELETE", f"/guilds/{self.guild}/members/{uid}/roles/{role_id}")
            log.info("%s role %s user %s (%s)", "granted" if add else "removed", role_id, uid, why)
        except Exception as e:
            log.warning("role change failed (%s): %s", why, e)

    # ---------------------------------------------------------------- tickets
    def ticket_overwrites(self, opener, locked=False):
        P = ps.PERM_BITS
        view = (1 << P["VIEW_CHANNEL"]) | (1 << P["READ_MESSAGE_HISTORY"])
        talk = view | (1 << P["SEND_MESSAGES"]) | (1 << P["ATTACH_FILES"]) | (1 << P["EMBED_LINKS"]) | (1 << P["ADD_REACTIONS"])
        deny_view = str(1 << P["VIEW_CHANNEL"])
        out = [{"id": self.guild, "type": 0, "allow": "0", "deny": deny_view}]
        # explicitly deny the gate role (and any other configured roles) so category
        # inherits (Support category allows Member to view) don't leak ticket channels
        for rname in self.cfg["tickets"].get("deny_roles", ["Member"]):
            rid = self.roles.get(rname)
            if rid:
                out.append({"id": rid, "type": 0, "allow": "0", "deny": deny_view})
        out.append({"id": str(opener), "type": 1, "allow": str(view if locked else talk), "deny": str(1 << P["SEND_MESSAGES"] if locked else 0)})
        for name in self.cfg["tickets"]["staff_roles"]:
            if self.roles.get(name):
                out.append({"id": self.roles[name], "type": 0, "allow": str(talk | (1 << P["MANAGE_MESSAGES"])), "deny": "0"})
        if self.bot_id:
            out.append({"id": str(self.bot_id), "type": 1, "allow": str(talk | (1 << P["MANAGE_CHANNELS"])), "deny": "0"})
        return out

    def staff_mentions(self):
        names = self.cfg.get("tickets", {}).get("staff_roles", [])
        return " ".join(f"<@&{self.roles[n]}>" for n in names if self.roles.get(n))

    async def open_ticket(self, uid, member=None):
        tk = self.cfg["tickets"]
        uid = str(uid)
        for cid_, t in self.tickets.items():
            if t["opener"] == uid and not t.get("closed_at"):
                await self.notify(uid, f"<@{uid}> you already have an open ticket: <#{cid_}>")
                return None
        if self.now() - self.last_open.get(uid, -1e9) < tk.get("cooldown_seconds", 300):
            log.info("ticket rate limit hit by %s", uid)
            return None
        self.last_open[uid] = self.now()
        name = f"ticket-{uid[-4:]}-{int(self.now()) % 10000}"
        body = {"type": 0, "name": name, "permission_overwrites": self.ticket_overwrites(uid)}
        if getattr(self, "ticket_cat", None):
            body["parent_id"] = self.ticket_cat
        ch = await self.call("POST", f"/guilds/{self.guild}/channels", body)
        self.tickets[ch["id"]] = {"opener": uid, "created": self.now(), "closed_at": None}
        self.save()
        template = tk["template"]
        if ps.placeholders(template):        # never post an unfilled <LINK> placeholder (MB_PLACEHOLDER at setup)
            template = DEFAULT_TICKET_TEXT
        try:
            content = template.format(mention=f"<@{uid}>", staff=self.staff_mentions())
        except Exception:
            content = template.replace("{mention}", f"<@{uid}>").replace("{staff}", self.staff_mentions())
        await self.call("POST", f"/channels/{ch['id']}/messages", {"content": content})
        await self.mod_log(f"Ticket opened: <#{ch['id']}> by <@{uid}>")
        return ch["id"]

    async def notify(self, uid, text):
        """DM the user; fall back to the ticket channel if DMs fail."""
        try:
            ch = await self.call("POST", "/users/@me/channels", {"recipient_id": str(uid)})
            cid_ = (ch or {}).get("id")
            if cid_:
                await self.call("POST", f"/channels/{cid_}/messages", {"content": text})
                return
        except Exception as e:
            log.info("DM failed for %s (%s) - falling back to ticket channel", uid, e)
        ch = getattr(self, "ticket_channel", None)
        if ch:
            try:
                await self.call("POST", f"/channels/{ch}/messages", {"content": text})
            except Exception:
                pass

    async def is_staff(self, uid, member=None):
        roles = (member or {}).get("roles") if isinstance(member, dict) else None
        if roles is None:
            try:
                roles = (await self.call("GET", f"/guilds/{self.guild}/members/{uid}")).get("roles", [])
            except Exception:
                roles = []
        names = set(self.cfg["tickets"]["staff_roles"]) if self.cfg.get("tickets") else set()
        return any(self.roles.get(n) in roles for n in names)

    async def close_ticket(self, channel_id, by):
        t = self.tickets[channel_id]
        hours = self.cfg["tickets"].get("delete_after_hours", 24)
        t["closed_at"] = self.now()
        self.save()
        await self.call("PATCH", f"/channels/{channel_id}", {"permission_overwrites": self.ticket_overwrites(t["opener"], locked=True)})
        await self.call("POST", f"/channels/{channel_id}/messages", {"content": f"Ticket closed by <@{by}>. It is locked and will be deleted in {hours} h."})
        await self.mod_log(f"Ticket closed: <#{channel_id}> (opener <@{t['opener']}>, closed by <@{by}>)")

    async def ticket_sweep(self):
        hours = self.cfg["tickets"].get("delete_after_hours", 24)
        for cid_, t in list(self.tickets.items()):
            if t.get("closed_at") and self.now() - t["closed_at"] >= hours * 3600:
                try:
                    await self.call("DELETE", f"/channels/{cid_}")
                except Exception as e:
                    if "404" not in str(e):
                        log.warning("ticket delete failed: %s", e)
                        continue
                del self.tickets[cid_]
                self.save()
                await self.mod_log(f"Ticket channel {cid_} deleted after {hours} h")

    # ---------------------------------------------------------------- messages / commands
    async def on_message(self, d):
        author = d.get("author") or {}
        uid = str(author.get("id"))
        if author.get("bot") or uid == str(self.bot_id) or not self.ready_done:
            return
        cid = str(d.get("channel_id"))
        text = (d.get("content") or "").strip().lower()
        # accept both "!cmd" and "!mb cmd"
        if text == "!mb":
            text = "!help"
        elif text.startswith("!mb "):
            text = "!" + text[4:]
        await self.recheck_bug_thread(d)
        if text == "!ticket" and self.cfg.get("tickets"):
            await self.open_ticket(uid, d.get("member"))
        elif text == "!close" and self.cfg.get("tickets"):
            t = self.tickets.get(cid)
            if t and not t.get("closed_at") and (uid == t["opener"] or await self.is_staff(uid, d.get("member"))):
                await self.close_ticket(cid, uid)
        elif text == "!solved":
            await self.cmd_solved(d, uid, cid)
        elif text.startswith("!tag ") or text.startswith("!untag "):
            await self.cmd_tag(d, uid, cid, text)
        else:
            await self.site_command(d, uid, cid, text, dm=False)

    @staticmethod
    def _args(d):
        """Arguments after the command word, original case ("!mb verify X tier note" -> ["X", "tier", "note"])."""
        raw = (d.get("content") or "").strip()
        parts = raw.split()
        if parts and parts[0].lower() == "!mb":
            parts = parts[1:]
        return parts[1:]

    async def on_dm(self, d):
        """Direct messages: !mb claim/link/me and the read-only commands. Nothing else happens in DMs."""
        author = d.get("author") or {}
        uid = str(author.get("id"))
        if author.get("bot") or uid == str(self.bot_id) or not self.ready_done:
            return
        text = (d.get("content") or "").strip().lower()
        if text == "!mb":
            text = "!help"
        elif text.startswith("!mb "):
            text = "!" + text[4:]
        if text.startswith("!"):
            await self.site_command(d, uid, str(d.get("channel_id")), text, dm=True)

    async def site_command(self, d, uid, cid, text, dm):
        cmd = text.split()[0] if text.split() else ""
        if cmd in ("!leaderboard", "!lb"):
            await self.cmd_leaderboard(cid, text)
        elif cmd == "!top":
            await self.cmd_top(cid, text)
        elif cmd == "!gpu":
            await self.cmd_gpu(cid, text)
        elif cmd == "!stats":
            await self.cmd_stats(cid)
        elif cmd in ("!help", "!commands"):
            await self.cmd_help(cid)
        elif cmd == "!result":
            await self.cmd_result(cid, self._args(d))
        elif cmd == "!packs":
            await self.cmd_packs(cid)
        elif cmd == "!link":
            await self.cmd_link(d, uid, cid, dm)
        elif cmd == "!claim":
            await self.cmd_claim(d, uid, cid, dm)
        elif cmd == "!me":
            await self.cmd_me(uid, cid)
        elif cmd == "!flag" and not dm:
            await self.cmd_flag(uid, cid, self._args(d))
        elif cmd == "!verify" and not dm:
            await self.cmd_verify(d, uid, cid, self._args(d))

    async def _say(self, cid, content):
        try:
            return await self.call("POST", f"/channels/{cid}/messages", {"content": content[:1990]})
        except Exception as e:
            log.warning("reply failed: %s", e)

    # ---------------------------------------------------------------- site-backed commands
    def _site_off(self):
        return "The results site is not configured on this bot yet ([site] base_url is empty)."

    @staticmethod
    def _site_err(e):
        if isinstance(e, SiteError) and e.code == "not_configured":
            return "The results site is not configured on this bot yet."
        if isinstance(e, SiteError) and e.status == 503:
            return "The results site has its bot API switched off right now."
        if isinstance(e, SiteError) and e.status is None and e.code == "no_token":
            return "The bot has no site token configured, so it cannot do that."
        return "The results site is unreachable right now. Try again later."

    async def site_get(self, path, auth=False):
        """Every site read goes through here: mentions in the response are neutralised before anything is posted."""
        return defang(await self.site.get_json(path, auth=auth))

    async def site_post(self, path, body, auth=False):
        return defang(await self.site.post_json(path, body, auth=auth))

    def site_url(self, path=""):
        base = ((self.site.base if self.site else "") or "").rstrip("/")
        if not base:
            return ""
        if path and not path.startswith("/"):
            path = "/" + path
        return base + path

    def _min_n(self):
        try:
            return max(1, int(self.site_cfg.get("min_n", DEFAULT_MIN_N)))
        except (TypeError, ValueError):
            return DEFAULT_MIN_N

    @staticmethod
    def parse_lb_args(words):
        """`[pack] [gpu] [preset] [fg on|off] [resolution] [n]` -> (query dict, limit). Unknown words = GPU search."""
        q, gpu, n, i = {}, [], None, 0
        presets = {"low", "medium", "high", "ultra", "quality", "performance", "balanced"}
        while i < len(words):
            w = words[i].lower()
            if w in ("fg", "framegen", "frame-gen") and i + 1 < len(words) and words[i + 1].lower() in ("on", "off"):
                q["frame_gen"] = "1" if words[i + 1].lower() == "on" else "0"
                i += 2
                continue
            if "=" in w:
                k, v = w.split("=", 1)
                if k in ("pack", "pack_id"):
                    q["pack_id"] = v
                elif k in ("preset", "console", "resolution", "vendor", "group_key"):
                    q[k] = v
                elif k in ("fg", "frame_gen"):
                    q["frame_gen"] = "1" if v in ("1", "on", "yes") else "0"
            elif re.fullmatch(r"v\d{2}[a-z0-9-]*", w):
                q["pack_id"] = w
            elif re.fullmatch(r"\d{3,4}p|4k|\d{3,4}x\d{3,4}", w):
                q["resolution"] = w
            elif w.startswith("series-") or w in presets:
                q["preset"] = w
            elif w in ("nvidia", "amd", "intel"):
                q["vendor"] = w
            elif w.isdigit() and int(w) <= 25 and n is None and len(w) <= 2:
                n = max(1, int(w))
            else:
                gpu.append(w)
            i += 1
        if gpu:
            q["gpu"] = " ".join(gpu)
        return q, n

    def _group_line(self, g):
        if not g:
            return ""
        bits = [f"{g.get('pack_id') or 'pack ?'} ({(g.get('pack_sha256') or '')[:8]})", g.get("console") or g.get("preset"),
                g.get("resolution"), "Frame gen ON" if g.get("frame_gen_on") else "Frame gen OFF",
                f"build {g['title_build']}" if g.get("title_build") else None, g.get("runtime")]
        return " · ".join(b for b in bits if b)

    def render_site_leaderboard(self, data, title=LEADERBOARD_MARKER, limit=10):
        """Text for the GPU ranking (same rules as the site: median, n >= min_n, never mixed groups)."""
        min_n = data.get("min_n") or self._min_n()
        lines = [title]
        if not data.get("group_key"):
            lines += ["", "No validated runs for this group yet."]
            return "\n".join(lines)
        runs = data.get("n_runs", 0)
        lines.append(f"Group: {self._group_line(data.get('group'))}")
        lines.append(f"Median score per GPU · {runs} run{'' if runs == 1 else 's'} in this group")
        lines.append("")
        rows = data.get("rows") or []
        ranked = [r for r in rows if r.get("enough")][:limit]
        ghosts = [r for r in rows if not r.get("enough")]
        if not ranked:
            lines.append(f"Not enough runs yet: no GPU has {min_n} run{'' if min_n == 1 else 's'} in this group.")
        for r in ranked:
            med = r.get("median")
            lines.append(f"{r.get('rank')}. **{r.get('gpu')}** — median {fmt_num(med)} score · {fmt_num(fps_from_score(med))} fps")
        if ghosts:
            shown = ", ".join(f"{g.get('gpu')} ({g.get('n')} of {min_n} runs)" for g in ghosts[:5])
            more = f" and {len(ghosts) - 5} more" if len(ghosts) > 5 else ""
            lines.append(f"Not enough runs yet: {shown}{more}")
        lines += ["", "Score = geometric mean of rendered fps × 100 / 60. Self-reported, unverified."]
        if self.site and data.get("group_key"):
            lines.append(self.site_url("/leaderboard.html?group_key=" + urllib.parse.quote(data["group_key"], safe="")))
        return "\n".join(lines)[:1990]

    def render_site_leaderboard_embed(self, data, title="Medusa Bench Leaderboard", limit=10):
        """Embed for the pinned #leaderboard message: one row per GPU, ranked by median score."""
        min_n = data.get("min_n") or self._min_n()
        embed = {"title": title[:256], "color": EMBED_COLOR, "footer": {"text": LEADERBOARD_FOOTER}}
        if not data.get("group_key"):
            embed["description"] = "No validated runs for this group yet."
            return embed
        group = data.get("group") or {}
        runs = data.get("n_runs", 0)
        url = self.site_url("/leaderboard.html?group_key=" + urllib.parse.quote(data["group_key"], safe="")) if self.site else None
        if url:
            embed["url"] = url
        desc = [f"**{self._group_line(group)}**",
                f"Median score per GPU · {runs} run{'' if runs == 1 else 's'} in this group"]
        if url:
            desc.append(f"[Open full leaderboard]({url})")
        embed["description"] = "\n".join(desc)[:2000]
        rows = data.get("rows") or []
        ranked = [r for r in rows if r.get("enough")][:limit]
        ghosts = [r for r in rows if not r.get("enough")]
        medals = {1: "🥇", 2: "🥈", 3: "🥉"}
        fields = []
        for r in ranked:
            rank = r.get("rank")
            med = r.get("median")
            prefix = medals.get(rank, f"{rank}.")
            fields.append({
                "name": f"{prefix} {r.get('gpu') or 'GPU ?'}"[:256],
                "value": f"Median **{fmt_num(med)}** score · **{fmt_num(fps_from_score(med))}** fps",
                "inline": False,
            })
        if not ranked:
            fields.append({"name": "No runs yet", "value": f"No GPU has {min_n} run{'' if min_n == 1 else 's'} in this group yet.", "inline": False})
        if ghosts:
            shown = ", ".join(f"{g.get('gpu')} ({g.get('n')} of {min_n} runs)" for g in ghosts[:5])
            more = f" and {len(ghosts) - 5} more" if len(ghosts) > 5 else ""
            fields.append({"name": "Not enough runs yet", "value": (shown + more)[:1024], "inline": False})
        if fields:
            embed["fields"] = fields[:25]
        return embed

    async def cmd_leaderboard(self, cid, text):
        words = text.split()[1:]
        q, n = self.parse_lb_args(words)
        if self.site:
            try:
                data = await self.site_get("/api/v1/leaderboard?" + urllib.parse.urlencode({**q, "view": "gpus", "limit": 50}))
                await self._say(cid, self.render_site_leaderboard(data, "**Medusa Bench leaderboard**", n or 10))
                return
            except Exception as e:
                log.warning("site leaderboard failed: %s", e)
                await self._say(cid, self._site_err(e) + " Showing the bot's local list instead.")
        else:
            await self._say(cid, self._site_off() + " Showing the bot's local list instead.")
        await self.cmd_local_leaderboard(cid, n or 10)

    async def cmd_top(self, cid, text):
        words = text.split()[1:]
        q, n = self.parse_lb_args(words)
        n = n or 10
        if self.site:
            try:
                data = await self.site_get("/api/v1/leaderboard?" + urllib.parse.urlencode({**q, "view": "runs", "limit": n}))
                rows = data.get("rows") or []
                if not rows:
                    await self._say(cid, "No validated runs for this group yet.")
                    return
                lines = [f"**Top {len(rows)} runs** · {self._group_line(data.get('group'))}", ""]
                for r in rows:
                    flag = " ⚠" if OUTLIER in (r.get("flags") or []) else ""
                    sc = r.get("score")
                    lines.append(f"{r.get('rank')}. {fmt_num(sc)} score · {fmt_num(fps_from_score(sc))} fps — **{r.get('gpu')}** · {r.get('cpu') or '-'} · "
                                 f"{r.get('verification')}{flag} · <{self.site_url('/r/' + str(r.get('upload_id')))}>")
                await self._say(cid, "\n".join(lines))
                return
            except Exception as e:
                log.warning("site top failed: %s", e)
                await self._say(cid, self._site_err(e) + " Showing the bot's local list instead.")
        else:
            await self._say(cid, self._site_off() + " Showing the bot's local list instead.")
        await self.cmd_local_leaderboard(cid, n)

    async def cmd_local_leaderboard(self, cid, n=10):
        n = max(1, min(25, n))
        ranked = sorted([r for r in self.results if self._is_ranked(r)],
                        key=lambda r: -float(r.get("avg_fps") or 0))[:n]
        if not ranked:
            await self._say(cid, "No validated results yet.")
            return
        lines = [f"**Medusa Bench leaderboard — top {len(ranked)}**", ""]
        for i, r in enumerate(ranked, 1):
            extra = " / ".join(x for x in (r.get("resolution"), r.get("preset")) if x)
            lines.append(f"{i}. **{r.get('gpu')}** — {r.get('avg_fps'):g} fps" + (f" · {extra}" if extra else ""))
        lines.append("")
        lines.append("Scores = geometric mean rendered fps × 100 / 60.")
        await self._say(cid, "\n".join(lines))

    async def cmd_gpu(self, cid, text):
        q = text.split(None, 1)[1].strip() if len(text.split(None, 1)) > 1 else ""
        if not q:
            await self._say(cid, "Usage: `!mb gpu <name>`")
            return
        if self.site:
            try:
                slug = re.sub(r"[^a-z0-9]+", "-", q.lower()).strip("-")
                data = await self.site_get("/api/v1/gpus/" + urllib.parse.quote(slug))
                min_n = data.get("min_n") or self._min_n()
                lines = [f"**{data.get('gpu')}** — {sum(g.get('n', 0) for g in data.get('groups') or [])} validated run(s)", ""]
                for g in (data.get("groups") or [])[:8]:
                    med, best = g.get("median"), g.get("best")
                    if g.get("enough"):
                        lines.append(f"• {self._group_line(g)}: median {fmt_num(med)} score · {fmt_num(fps_from_score(med))} fps"
                                     f" (#{g.get('rank')} of {g.get('n_gpus_ranked')} GPUs)"
                                     f" · best {fmt_num(best)} score ({fmt_num(fps_from_score(best))} fps)")
                    else:
                        lines.append(f"• {self._group_line(g)}: not enough runs yet ({g.get('n')} of {min_n} runs)"
                                     f" · best {fmt_num(best)} score ({fmt_num(fps_from_score(best))} fps)")
                lines.append(self.site_url("/gpu/" + str(data.get("slug") or slug)))
                await self._say(cid, "\n".join(lines))
                return
            except Exception as e:
                if isinstance(e, SiteError) and e.status == 404:
                    await self._say(cid, f"No validated results for a GPU called **{sanitize_display(q)}** on the site. Try the full name, e.g. `rtx 4070`.")
                    return
                log.warning("site gpu failed: %s", e)
                await self._say(cid, self._site_err(e) + " Showing the bot's local list instead.")
        else:
            await self._say(cid, self._site_off() + " Showing the bot's local list instead.")
        q = q.lower()
        matches = sorted([r for r in self.results if q in str(r.get("gpu", "")).lower() and self._is_ranked(r)],
                         key=lambda r: -float(r.get("avg_fps") or 0))
        if not matches:
            await self._say(cid, f"No validated results for a GPU matching **{q}**.")
            return
        lines = [f"**{matches[0].get('gpu')}** — {len(matches)} validated result(s)", ""]
        for r in matches[:10]:
            extra = " / ".join(x for x in (r.get("resolution"), r.get("preset")) if x)
            lines.append(f"• {r.get('avg_fps'):g} fps" + (f" · {extra}" if extra else "") + (f" · {r.get('validity')}" if r.get("validity") else ""))
        await self._say(cid, "\n".join(lines))

    async def site_stats(self):
        """/api/v1/stats or None (site off/unreachable)."""
        if not self.site:
            return None
        try:
            return await self.site_get("/api/v1/stats")
        except Exception as e:
            log.warning("site stats failed: %s", e)
            return None

    async def cmd_stats(self, cid):
        st = await self.site_stats()
        if st:
            lines = ["**Medusa Bench stats**",
                     f"Members: {self.member_count if self.member_count is not None else '?'}",
                     f"Results: {st.get('runs_valid', 0)} validated ({st.get('runs_today', 0)} today, {st.get('runs_total', 0)} stored)",
                     f"GPUs: {st.get('gpus', 0)} · packs: {st.get('packs', 0)}",
                     f"Latest accepted: {st.get('latest_accepted_at') or '-'}"]
            await self._say(cid, "\n".join(lines))
            return
        valid = sum(1 for r in self.results if self._is_ranked(r))
        lines = ["**Medusa Bench stats (bot cache)**",
                 f"Members: {self.member_count if self.member_count is not None else '?'}",
                 f"Results: {len(self.results)} ({valid} validated)",
                 f"Tickets tracked: {sum(1 for t in self.tickets.values() if not t.get('closed_at'))} open"]
        if self.site:
            lines.append("(results site unreachable: local numbers)")
        else:
            lines.append("(results site not configured: bot cache only)")
        await self._say(cid, "\n".join(lines))

    async def cmd_help(self, cid):
        lines = [
            "**Medusa Bench bot commands** (`!mb <command>` or `!<command>`; alias `!commands`)",
            f"`!mb leaderboard [pack] [gpu] [preset] [fg on|off]` (`!mb lb`) — GPU ranking (median, needs {self._min_n()} runs)",
            "`!mb top [n]` — top individual runs · `!mb gpu <name>` — one GPU across groups",
            "`!mb result <id>` — one uploaded result · `!mb stats` · `!mb packs`",
            "`!mb link` — get a one-time link to connect your uploads (sent by DM; open within 10 minutes, works once)",
            "`!mb claim <upload_id> <delete_token>` — DM the bot only; it attaches the result to you",
            "`!mb me` — your claimed results · `!mb flag <id> [reason]` — report a result to staff",
            "Staff: `!mb verify <id> <self-reported|validated|evidence-attached|staff-reviewed> [note]`, `!tag`/`!untag`",
            "`!ticket` — private ticket · `!close` — close your ticket · `!solved` — mark a help post Solved",
        ]
        if self.site and self.site.base:
            lines.append(f"Site: {self.site_url('/')}")
        else:
            lines.append("Site: not configured yet.")
        await self._say(cid, "\n".join(lines))

    async def cmd_result(self, cid, args):
        if not args or not RUN_ID_RE.match(args[0].lower()):
            await self._say(cid, "Usage: `!mb result <upload id>` (26 characters, from the result link).")
            return
        if not self.site:
            await self._say(cid, self._site_off())
            return
        rid = args[0].lower()
        try:
            d = await self.site_get(f"/api/v1/results/{rid}")
        except Exception as e:
            if isinstance(e, SiteError) and e.status == 404:
                await self._say(cid, "No result with that id.")
            else:
                log.warning("site result failed: %s", e)
                await self._say(cid, self._site_err(e))
            return
        doc = d.get("result") or {}
        res, st, hw, pk = doc.get("result") or {}, doc.get("settings") or {}, doc.get("hw") or {}, doc.get("pack") or {}
        lines = [f"**{hw.get('gpu_name') or 'GPU ?'} — {fmt_num(res.get('score'))}**",
                 f"{fmt_num(res.get('rendered_fps'))} avg rendered fps · 1% low {fmt_num(res.get('low1_fps'))} · 60 fps = 100",
                 f"{st.get('console') or st.get('preset') or '-'} · {st.get('resolution') or '-'} · FG {'on' if st.get('frame_gen_on') else 'off'}"
                 f" · pack {pk.get('pack_id') or '-'} {(pk.get('pack_sha256') or '')[:8]} · {doc.get('date') or d.get('accepted_day')}",
                 f"Standing: {self._standing_text(d.get('standing'), d.get('personal'))}",
                 f"Verification: {(d.get('verification') or {}).get('tier', 'self-reported')}"
                 + (" · ⚠ flagged for review" if OUTLIER in (d.get("flags") or []) else ""),
                 self.site_url(f"/r/{rid}")]
        await self._say(cid, "\n".join(lines))

    async def cmd_packs(self, cid):
        if not self.site:
            await self._say(cid, self._site_off())
            return
        try:
            data = await self.site_get("/api/v1/packs")
        except Exception as e:
            await self._say(cid, self._site_err(e))
            return
        packs = data.get("packs") or []
        if not packs:
            await self._say(cid, "No packs registered on the site yet.")
            return
        lines = ["**Scene packs**"]
        for p in packs[:15]:
            h = (p.get("pack_sha256") or "")[:8] or "hash not published"
            lines.append(f"• {p.get('pack_id')} {p.get('version')} — {p.get('title') or ''} · {h} · {len(p.get('scenes') or [])} scenes"
                         + (" · **current**" if p.get("current") else ""))
        lines.append(self.site_url("/packs.html"))
        await self._say(cid, "\n".join(lines))

    async def _dm(self, uid, text):
        """DM only (no fallback to a public channel: used for links that must stay private). True when sent."""
        try:
            ch = await self.call("POST", "/users/@me/channels", {"recipient_id": str(uid)})
            if (ch or {}).get("id"):
                await self.call("POST", f"/channels/{ch['id']}/messages", {"content": text})
                return True
        except Exception as e:
            log.info("DM failed for %s (%s)", uid, e)
        return False

    @staticmethod
    def _display(d):
        a = d.get("author") or {}
        m = d.get("member") or {}
        return sanitize_display(m.get("nick") or a.get("global_name") or a.get("username"))

    async def cmd_link(self, d, uid, cid, dm):
        if not self.site:
            await self._say(cid, self._site_off())
            return
        try:
            r = await self.site_post("/api/v1/bot/link", {"provider": "fluxer", "provider_user_id": uid, "display": self._display(d)}, auth=True)
        except Exception as e:
            log.warning("site link failed: %s", e)
            await self._say(cid, self._site_err(e))
            return
        text = (f"Open this link within 10 minutes to connect results uploaded from your browser to your Fluxer profile: {r.get('url')}\n"
                "It works once. Do not share it.")
        if dm:
            await self._say(cid, text)
        elif await self._dm(uid, text):
            await self._say(cid, f"<@{uid}> I sent you a DM with your link.")
        else:
            await self._say(cid, f"<@{uid}> I could not DM you. Allow DMs from server members and try again.")

    async def cmd_claim(self, d, uid, cid, dm):
        mid = d.get("id")
        if mid:   # the message holds a delete token: remove it wherever it was posted
            try:
                await self.call("DELETE", f"/channels/{cid}/messages/{mid}")
            except Exception:
                pass
        if not dm:
            await self._say(cid, f"<@{uid}> DM me `!mb claim <upload_id> <delete_token>` instead. Never post a delete token in a channel"
                                 " — if you did, your message was removed.")
            return
        args = self._args(d)
        if len(args) != 2 or not RUN_ID_RE.match(args[0].lower()):
            await self._say(cid, "Usage (DM only): `!mb claim <upload_id> <delete_token>`")
            return
        if not self.site:
            await self._say(cid, self._site_off())
            return
        body = {"upload_id": args[0].lower(), "delete_token": args[1], "provider": "fluxer", "provider_user_id": uid, "display": self._display(d)}
        try:
            r = await self.site_post("/api/v1/claims", body, auth=True)
            await self._say(cid, f"Done: result `{r.get('upload_id')}` is now linked to your profile. {self.site_url('/r/' + str(r.get('upload_id')))}")
            await self.mod_log(f"Result `{r.get('upload_id')}` claimed by <@{uid}>")
        except SiteError as e:
            msg = {404: "That upload id and delete token do not match.", 409: "That result is already claimed by another profile.",
                   400: "That does not look like an upload id and delete token."}.get(e.status)
            await self._say(cid, msg or self._site_err(e))
        except Exception as e:
            await self._say(cid, self._site_err(e))

    async def cmd_me(self, uid, cid):
        if not self.site:
            await self._say(cid, self._site_off())
            return
        try:
            r = await self.site_get("/api/v1/bot/profile?" + urllib.parse.urlencode({"provider": "fluxer", "provider_user_id": uid}), auth=True)
        except Exception as e:
            if isinstance(e, SiteError) and e.status == 404:
                await self._say(cid, "No results linked to you yet. Use `!mb link`, or DM me `!mb claim <upload_id> <delete_token>`.")
            else:
                log.warning("site profile failed: %s", e)
                await self._say(cid, self._site_err(e))
            return
        res = r.get("results") or []
        lines = [f"**{(r.get('profile') or {}).get('display') or 'Your profile'}** — {len(res)} linked result(s)"]
        for it in (r.get("best_per_group") or [])[:5]:
            sc = it.get("score")
            lines.append(f"• best {fmt_num(sc)} score · {fmt_num(fps_from_score(sc))} fps — {it.get('gpu')} · {it.get('preset') or '-'} · {it.get('resolution') or '-'}"
                         f" · <{self.site_url('/r/' + str(it.get('upload_id')))}>")
        await self._say(cid, "\n".join(lines))

    async def cmd_flag(self, uid, cid, args):
        if not args or not RUN_ID_RE.match(args[0].lower()):
            await self._say(cid, "Usage: `!mb flag <upload id> [reason]`")
            return
        if self.now() - self.flag_last.get(uid, -1e9) < 300:
            await self._say(cid, f"<@{uid}> you can flag one result every 5 minutes.")
            return
        self.flag_last[uid] = self.now()
        reason = sanitize_display(" ".join(args[1:])) or "no reason given"
        await self.mod_log(f"⚠ Result `{args[0].lower()}` flagged by <@{uid}>: {reason} {self.site_url('/r/' + args[0].lower()) if self.site else ''}".strip())
        await self._say(cid, "Thanks — staff will take a look.")

    async def cmd_verify(self, d, uid, cid, args):
        if not await self.is_staff(uid, d.get("member")):
            return
        if len(args) < 2 or not RUN_ID_RE.match(args[0].lower()) or args[1].lower() not in TIERS:
            await self._say(cid, "Usage: `!mb verify <upload id> <" + "|".join(TIERS) + "> [note]`")
            return
        if not self.site:
            await self._say(cid, self._site_off())
            return
        rid, tier = args[0].lower(), args[1].lower()
        note = " ".join(args[2:])[:300] or None
        try:
            await self.site_post("/api/v1/bot/verify", {"upload_id": rid, "tier": tier, "by": self._display(d) or uid, "note": note}, auth=True)
        except Exception as e:
            if isinstance(e, SiteError) and e.status == 404:
                await self._say(cid, "No result with that id.")
            else:
                log.warning("site verify failed: %s", e)
                await self._say(cid, self._site_err(e))
            return
        await self._say(cid, f"Result `{rid}` is now **{tier}**.")

    def _standing_text(self, s, personal=False):
        if personal:
            return "personal run (My settings), not ranked"
        if not s:
            return "not ranked"
        if not s.get("enough"):
            return f"not enough data ({s.get('n')}/{self._min_n()})"
        top = max(1, -(-int(s["rank"]) * 100 // max(1, int(s["n"]))))
        return f"#{s['rank']} of {s['n']} (top {top}%)"

    async def get_thread_parent(self, cid):
        th = self.threads.get(cid)
        if th and th.get("parent_id"):
            return str(th["parent_id"])
        try:
            ch = await self.call("GET", f"/channels/{cid}")
            if ch.get("parent_id") and ch.get("type") in THREAD_TYPES:
                self.cache_thread(ch)
                return str(ch["parent_id"])
        except Exception:
            pass
        return None

    async def current_tags(self, tid):
        th = self.threads.get(tid) or {}
        if "applied_tags" not in th:
            try:
                th2 = await self.call("GET", f"/channels/{tid}")
                self.cache_thread(th2)
                th = th2
            except Exception:
                th = {}
        return list(th.get("applied_tags") or [])

    async def apply_tags(self, tid, tags):
        tags = list(dict.fromkeys(tags))[:5]
        await self.call("PATCH", f"/channels/{tid}", {"applied_tags": tags})
        th = self.threads.get(tid) or {}
        th["applied_tags"] = tags
        self.threads[tid] = th

    async def cmd_solved(self, d, uid, cid):
        parent = await self.get_thread_parent(cid)
        if not parent or self.forum_by_channel.get(parent) != "help_forum":
            return
        th = self.threads.get(cid) or {}
        owner = str(th.get("owner_id") or "")
        if uid != owner and not await self.is_staff(uid, d.get("member")):
            return
        info = self.forums["help_forum"]
        tag_id = info["tags"].get((info["cfg"].get("solved_tag") or "Solved").lower())
        if not tag_id:
            return
        tags = await self.current_tags(cid)
        if tag_id not in tags:
            tags.append(tag_id)
            await self.apply_tags(cid, tags)
        try:
            await self.call("POST", f"/channels/{cid}/messages", {"content": "Marked as **Solved**. Thanks!"})
        except Exception:
            pass
        await self.mod_log(f"Help post <#{cid}> marked Solved by <@{uid}>")

    async def cmd_tag(self, d, uid, cid, text):
        if not await self.is_staff(uid, d.get("member")):
            return
        parent = await self.get_thread_parent(cid)
        kind = self.forum_by_channel.get(parent)
        if not kind:
            return
        info = self.forums[kind]
        parts = text.split(None, 1)
        action = parts[0]
        name = (parts[1] if len(parts) > 1 else "").strip()
        tag_id = info["tags"].get(name)
        if not tag_id:
            avail = ", ".join(sorted(info["tags"].keys()))
            await self.call("POST", f"/channels/{cid}/messages", {"content": f"Unknown tag. Available: {avail}"})
            return
        tags = await self.current_tags(cid)
        if action == "!tag":
            if tag_id not in tags:
                tags.append(tag_id)
            await self.apply_tags(cid, tags)
            await self.call("POST", f"/channels/{cid}/messages", {"content": f"Tag **{name}** applied."})
        else:
            if tag_id in tags:
                tags.remove(tag_id)
            await self.apply_tags(cid, tags)
            await self.call("POST", f"/channels/{cid}/messages", {"content": f"Tag **{name}** removed."})

    # ---------------------------------------------------------------- results
    def _normalise_result(self, result):
        if not isinstance(result, dict):
            raise ValueError("result must be a dict")
        gpu = result.get("gpu") or result.get("GPU") or result.get("card")
        avg = None
        for k in ("avg_fps", "fps", "avg", "average_fps", "rendered_fps"):
            if k in result:
                avg = _num(result.get(k))
                if avg is not None:
                    break
        score = _num(result.get("score"))
        if score is None:
            score = avg
        if avg is None:
            avg = score
        if not gpu or score is None:
            raise ValueError("result needs gpu and a numeric score/avg_fps")
        low = None
        for k in ("low_1pct", "1pct_low", "low1pct", "low1_fps"):
            if k in result:
                low = _num(result.get(k))
                if low is not None:
                    break
        raw_validity = result.get("validity") or result.get("validity_line")
        if isinstance(raw_validity, dict):
            valid = raw_validity.get("valid")
            validity = "valid" if valid is True else ("invalid" if valid is False else "not stated")
        else:
            validity = str(raw_validity or "").strip() or "not stated"
        entry = {
            "gpu": str(gpu),
            "cpu": str(result.get("cpu") or result.get("CPU") or ""),
            "ram": str(result.get("ram") or result.get("RAM") or ""),
            "resolution": str(result.get("resolution") or result.get("res") or ""),
            "preset": str(result.get("preset") or result.get("settings") or ""),
            "avg_fps": avg,
            "score": score,
            "low_1pct": low,
            "framegen": str(result.get("framegen") or result.get("frame_gen") or ""),
            "frame_gen_on": result.get("frame_gen_on"),
            "validity": validity,
            "launcher": str(result.get("launcher") or ""),
            "version": str(result.get("version") or ""),
            "user": str(result.get("user") or result.get("user_id") or ""),
            "share_file": str(result.get("share_file") or ""),
            "submitted_at": result.get("submitted_at") or datetime.now(timezone.utc).isoformat(timespec="seconds"),
        }
        for k in ("title", "notes", "url", "tier", "rank", "pack_id", "pack_sha256", "standing", "personal",
                  "flags", "verification", "rendered_fps", "console"):
            if k in result and result[k] is not None:
                entry[k] = result[k]
        if not re.fullmatch(r"\d{1,25}", entry["user"]):
            entry["user"] = ""                       # only a numeric user id becomes a "Submitted by" mention
        return defang(entry)

    @staticmethod
    def _is_ranked(entry):
        if entry.get("rank") is False:
            return False
        v = str(entry.get("validity") or "").lower()
        if "invalid" in v or "fail" in v:
            return False
        return True

    def _leaderboard_text(self):
        ranked = sorted([r for r in self.results if self._is_ranked(r)], key=lambda r: -float(r.get("avg_fps") or 0))[:25]
        lines = [LEADERBOARD_MARKER, "", "Validated results, sorted by average fps.", ""]
        if not ranked:
            lines.append("No validated results yet.")
        for i, r in enumerate(ranked, 1):
            extra = " / ".join(x for x in (r.get("resolution"), r.get("preset")) if x)
            lines.append(f"{i}. **{r.get('gpu')}** — {r.get('avg_fps'):g} fps" + (f" · {extra}" if extra else ""))
        return "\n".join(lines)[:3900]

    def _leaderboard_embed(self):
        """Local/inbox fallback for the pinned #leaderboard message (same shape as the site embed)."""
        ranked = sorted([r for r in self.results if self._is_ranked(r)], key=lambda r: -float(r.get("avg_fps") or 0))[:25]
        lines = ["Validated results, sorted by average fps.", ""]
        if not ranked:
            lines.append("No validated results yet.")
        for i, r in enumerate(ranked, 1):
            extra = " / ".join(x for x in (r.get("resolution"), r.get("preset")) if x)
            lines.append(f"{i}. **{r.get('gpu')}** — {r.get('avg_fps'):g} fps" + (f" · {extra}" if extra else ""))
        return {"title": "Medusa Bench Leaderboard", "description": "\n".join(lines)[:4000], "color": EMBED_COLOR,
                "footer": {"text": LEADERBOARD_FOOTER}}

    def _result_embed(self, r):
        """#share-results embed for the local/inbox path, same title/fields/color as site event embeds."""
        avg = _num(r.get("rendered_fps"))
        if avg is None:
            avg = _num(r.get("avg_fps"))
        score = _num(r.get("score"))
        if score is None:
            score = _num(r.get("avg_fps"))
        if score is None:
            score = avg
        low = _num(r.get("low_1pct"))
        if low is None:
            low = _num(r.get("low1_fps"))
        st = r.get("standing")
        raw_validity = r.get("validity")
        if isinstance(raw_validity, dict):
            valid = raw_validity.get("valid")
            valid_txt = "Not stated" if valid is None else ("Valid" if valid else "Not valid")
            vl = ""
        else:
            validity = str(raw_validity or "").strip()
            vl = validity.lower()
            if not validity or vl in ("not stated", "unknown", "n/a"):
                valid_txt = "Not stated"
            elif "invalid" in vl or "not valid" in vl or "fail" in vl:
                valid_txt = "Not valid"
            else:
                valid_txt = "Valid"
        tier = r.get("verification") or r.get("tier") or "self-reported"
        flags = r.get("flags") or []
        if isinstance(flags, str):
            flags = [flags]
        flagged = OUTLIER in flags or "flagged" in vl
        fg = r.get("frame_gen_on")
        if fg is None:
            fg = r.get("framegen")
        fields = [
            {"name": "Score", "value": f"{fmt_num(score)} (60 fps = 100)", "inline": True},
            {"name": "Avg / 1% low", "value": f"{fmt_num(avg)} / {fmt_num(low)} fps", "inline": True},
            {"name": "Preset · resolution · FG",
             "value": f"{r.get('preset') or r.get('console') or '-'} · {r.get('resolution') or '-'} · FG {'on' if _fg_on(fg) else 'off'}",
             "inline": True},
            {"name": "Pack", "value": f"{r.get('pack_id') or '-'} · {(r.get('pack_sha256') or '')[:8] or '-'}", "inline": True},
            {"name": "Standing", "value": self._standing_text(st if isinstance(st, dict) else None, bool(r.get("personal"))), "inline": True},
            {"name": "Validity", "value": f"{valid_txt} · {tier}" + (" · ⚠ flagged for review" if flagged else ""), "inline": True},
        ]
        desc_bits = []
        if isinstance(st, dict) and st.get("enough") and st.get("rank") == 1:
            desc_bits.append("New #1 in this group.")
        if r.get("notes"):
            desc_bits.append(str(r["notes"]))
        if r.get("user"):
            desc_bits.append(f"Submitted by <@{r['user']}>")
        embed = {
            "title": f"{r.get('gpu') or 'GPU ?'} — {fmt_num(score)} score · {fmt_num(avg)} fps"[:250],
            "description": "\n".join(desc_bits).strip()[:2000],
            "color": EMBED_COLOR,
            "fields": fields,
            "footer": {"text": RESULT_FOOTER},
        }
        if r.get("url"):
            embed["url"] = r["url"]
        return embed

    async def post_result(self, result):
        """Post a validated result to #share-results and update the #leaderboard message + counter."""
        entry = self._normalise_result(result)
        self.results.append(entry)
        self.save()
        embed = self._result_embed(entry)
        if self.share_ch:
            try:
                await self.call("POST", f"/channels/{self.share_ch}/messages", {"embeds": [embed]})
            except Exception as e:
                log.warning("share-results post failed: %s", e)
        if self.leaderboard_ch and not self.site:   # with a site, the site owns the leaderboard message
            await self.write_leaderboard(embed=self._leaderboard_embed())
        await self.stats_tick()
        log.info("result posted: %s %.1f fps (total %d)", entry["gpu"], entry["avg_fps"], len(self.results))
        return entry

    async def process_inbox(self):
        if not self.ready_done:
            return
        try:
            files = sorted(self.inbox_dir.glob("*.json"))
        except Exception:
            return
        for p in files:
            try:
                data = json.loads(p.read_text(encoding="utf-8"))
                items = data if isinstance(data, list) else [data]
                for item in items:
                    await self.post_result(item)
                done = self.inbox_dir / "done"
                done.mkdir(exist_ok=True)
                p.replace(done / p.name)
            except Exception as e:
                log.warning("result inbox %s failed: %s", p.name, e)
                bad = self.inbox_dir / "failed"
                bad.mkdir(exist_ok=True)
                try:
                    p.replace(bad / p.name)
                except Exception:
                    pass

    # ---------------------------------------------------------------- site events (pull)
    async def poll_site_once(self, max_pages=5):
        """One poll of GET /api/v1/bot/events. At-least-once: the cursor only moves past handled (or 5x failed) events."""
        if not self.site or not self.ready_done:
            return 0
        if self.state.get("events_since") is None and not self.site_cfg.get("backfill", False):
            head = await self.site_get("/api/v1/bot/events?since=latest", auth=True)
            self.state["events_since"] = head.get("next") or ""
            self.save()
            log.info("site events: starting at the current head (no backfill)")
            return 0
        handled = 0
        for _ in range(max_pages):
            since = self.state.get("events_since") or ""
            r = await self.site_get("/api/v1/bot/events?" + urllib.parse.urlencode({"since": since, "limit": 100}), auth=True)
            if r.get("reset"):
                log.warning("site events: cursor unknown to the site, skipping to the head")
                self.state["events_since"] = r.get("next") or ""
                self.save()
                return handled
            events = r.get("events") or []
            for ev in events:
                eid = str(ev.get("id"))
                if eid not in self.state["seen_events"]:
                    try:
                        await self.handle_event(ev)
                    except Exception as e:
                        n = self.event_failures.get(eid, 0) + 1
                        self.event_failures[eid] = n
                        if n < 5:
                            log.warning("site event %s (%s) failed (attempt %d): %s", eid, ev.get("type"), n, e)
                            self.save()
                            return handled
                        log.error("site event %s (%s) failed 5 times, skipping", eid, ev.get("type"))
                        await self.mod_log(f"Bot skipped site event `{eid}` ({ev.get('type')}) after 5 failures")
                    self.state["seen_events"].append(eid)
                    self.state["seen_events"] = self.state["seen_events"][-500:]
                    handled += 1
                self.state["events_since"] = eid
            self.save()
            if len(events) < 100:
                break
        return handled

    async def handle_event(self, ev):
        t, data = ev.get("type"), ev.get("data") or {}
        if t == "result.accepted":
            await self.on_result_accepted(data)
        elif t == "result.flagged":
            await self.on_result_flagged(data)
        elif t == "result.deleted":
            await self.on_result_deleted(data)
        elif t == "verification.updated":
            await self.on_verification(data)
        elif t == "leaderboard.updated":
            self.lb_dirty = data
        elif t == "result.claimed":
            await self.mod_log(f"Result `{data.get('upload_id')}` linked to profile **{sanitize_display(data.get('display')) or data.get('profile_id')}** (via {data.get('via')})")

    def result_embed(self, d, tier=None):
        """#share-results embed from a result.accepted event (numbers come from the site, never from chat)."""
        st = d.get("standing")
        flagged = OUTLIER in (d.get("flags") or [])
        fields = [
            {"name": "Score", "value": f"{fmt_num(d.get('score'))} (60 fps = 100)", "inline": True},
            {"name": "Avg / 1% low", "value": f"{fmt_num(d.get('rendered_fps'))} / {fmt_num(d.get('low1_fps'))} fps", "inline": True},
            {"name": "Preset · resolution · FG", "value": f"{d.get('console') or d.get('preset') or '-'} · {d.get('resolution') or '-'} · FG {'on' if d.get('frame_gen_on') else 'off'}", "inline": True},
            {"name": "Pack", "value": f"{d.get('pack_id') or '-'} · {(d.get('pack_sha256') or '')[:8] or '-'}", "inline": True},
            {"name": "Standing", "value": self._standing_text(st, d.get("personal")), "inline": True},
            {"name": "Validity", "value": ("Valid" if (d.get("validity") or {}).get("valid") else "Not valid") + f" · {tier or d.get('verification') or 'self-reported'}"
             + (" · ⚠ flagged for review" if flagged else ""), "inline": True},
        ]
        desc = "New #1 in this group." if st and st.get("enough") and st.get("rank") == 1 else ""
        embed = {"title": f"{d.get('gpu') or 'GPU ?'} — {fmt_num(d.get('score'))} score · {fmt_num(d.get('rendered_fps'))} fps"[:250], "description": desc, "color": EMBED_COLOR,
                 "fields": fields, "footer": {"text": RESULT_FOOTER}}
        if d.get("url"):
            embed["url"] = d["url"]
        return embed

    async def on_result_accepted(self, d):
        uid = str(d.get("upload_id") or "")
        if not uid:
            return
        if d.get("personal"):
            log.info("result %s is personal (My settings): site only, not posted", uid)
            return
        ann = self.state["announcements"]
        if uid in ann or not self.share_ch:
            return
        msg = await self.call("POST", f"/channels/{self.share_ch}/messages", {"embeds": [self.result_embed(d)]})
        mid = (msg or {}).get("id")
        if not mid:
            return
        ann[uid] = {"channel_id": self.share_ch, "message_id": mid, "kind": "share", "tier": d.get("verification") or "self-reported",
                    "flagged": OUTLIER in (d.get("flags") or []), "data": {k: d.get(k) for k in (
                        "upload_id", "url", "score", "rendered_fps", "low1_fps", "gpu", "preset", "console", "resolution", "frame_gen_on",
                        "pack_id", "pack_sha256", "standing", "validity", "flags", "personal", "verification")}}
        self.save()
        if ann[uid]["flagged"]:
            await self.add_reaction(self.share_ch, mid, "⚠️")
        log.info("result %s posted to share-results", uid)

    async def on_result_flagged(self, d):
        uid = str(d.get("upload_id") or "")
        a = self.state["announcements"].get(uid)
        if a and not a.get("flagged"):
            a["flagged"] = True
            self.save()
            await self.add_reaction(a["channel_id"], a["message_id"], "⚠️")
        await self.mod_log(f"⚠ Site flagged result `{uid}`: {', '.join(d.get('flags') or [])} ({d.get('reason') or 'no reason'})"
                           f" {self.site_url('/r/' + uid)}")

    async def on_result_deleted(self, d):
        uid = str(d.get("upload_id") or "")
        a = self.state["announcements"].pop(uid, None)
        if a:
            try:
                await self.call("DELETE", f"/channels/{a['channel_id']}/messages/{a['message_id']}")
            except Exception as e:
                if "404" not in str(e):
                    self.state["announcements"][uid] = a
                    raise
            self.save()
            log.info("result %s deleted by its owner: announcement removed", uid)

    async def on_verification(self, d):
        uid, tier = str(d.get("upload_id") or ""), d.get("tier")
        a = self.state["announcements"].get(uid)
        if a:
            a["tier"] = tier
            self.save()
            if a.get("data"):
                data = dict(a["data"])
                if a.get("flagged"):
                    data["flags"] = list(set((data.get("flags") or []) + [OUTLIER]))
                try:
                    await self.call("PATCH", f"/channels/{a['channel_id']}/messages/{a['message_id']}", {"embeds": [self.result_embed(data, tier)]})
                except Exception as e:
                    log.warning("could not edit announcement for %s: %s", uid, e)
        note = f" — {sanitize_display(d.get('note'))}" if d.get("note") else ""
        await self.mod_log(f"Verification: result `{uid}` is now **{tier}** (by {sanitize_display(d.get('by')) or 'staff'}){note}")

    async def flush_leaderboard(self, force=False):
        """Rebuild the #leaderboard message from the site, at most once per 60 s."""
        if self.lb_dirty is None or not self.leaderboard_ch:
            return False
        if not force and self.now() - self.lb_last < 60:
            return False
        data_evt, self.lb_dirty = self.lb_dirty, None
        self.lb_last = self.now()
        fixed = (self.site_cfg.get("leaderboard_query") or "").strip()
        query = fixed if fixed else urllib.parse.urlencode({"group_key": data_evt.get("group_key") or ""}) if data_evt.get("group_key") else ""
        try:
            data = await self.site_get("/api/v1/leaderboard?" + "&".join(x for x in (query, "view=gpus&limit=50") if x))
            embed = self.render_site_leaderboard_embed(data)
        except Exception as e:
            log.warning("site leaderboard refresh failed, using local list: %s", e)
            embed = self._leaderboard_embed()
        await self.write_leaderboard(embed=embed)
        return True

    async def write_leaderboard(self, text=None, embed=None):
        payload = {"content": "", "embeds": [embed]} if embed is not None else {"content": text or ""}
        mid = await self.find_message(self.leaderboard_ch, LEADERBOARD_MARKER)
        try:
            if mid:
                try:
                    await self.call("PATCH", f"/channels/{self.leaderboard_ch}/messages/{mid}", payload)
                    return
                except Exception as e:
                    if "404" not in str(e):
                        raise
            await self.call("POST", f"/channels/{self.leaderboard_ch}/messages", payload)
        except Exception as e:
            log.warning("leaderboard update failed: %s", e)

    # ---------------------------------------------------------------- release announcements
    async def release_webhook(self):
        """The #releases incoming webhook ({id, token}) when the channel has one, else None."""
        if self.rel_webhook is not None:
            return self.rel_webhook or None
        self.rel_webhook = {}
        if not self.releases_ch:
            return None
        name = self.releases_cfg.get("webhook_name", "MedusaBench Releases")
        try:
            hooks = await self.call("GET", f"/channels/{self.releases_ch}/webhooks") or []
        except Exception as e:
            log.warning("could not list webhooks in #releases: %s", e)
            return None
        for h in hooks:
            if isinstance(h, dict) and str(h.get("name", "")) == name and h.get("id") and h.get("token"):
                self.rel_webhook = {"id": h["id"], "token": h["token"]}
                break
        return self.rel_webhook or None

    def webhook_execute(self, wh, payload):
        """POST through a channel webhook without bot auth: the message shows as the webhook's name and avatar."""
        r = urllib.request.Request(f"{self.rest.base}/webhooks/{wh['id']}/{wh['token']}?wait=true",
                                   data=json.dumps(payload).encode(), method="POST")
        r.add_header("Content-Type", "application/json")
        r.add_header("User-Agent", UA)
        with urllib.request.urlopen(r, timeout=30) as resp:
            raw = resp.read()
            return json.loads(raw) if raw else {}

    async def post_release(self, rel):
        """Announce one GitHub release in #releases. True when it was posted."""
        if not self.releases_ch:
            return False
        embed = release_embed(rel, self.releases_cfg.get("repo", RELEASES_REPO))
        wh = await self.release_webhook()
        if wh:
            try:
                await asyncio.to_thread(self.webhook_execute, wh, {"embeds": [embed]})
            except Exception as e:
                log.warning("releases webhook failed (%s), posting as the bot", e)
                self.rel_webhook = {}          # do not retry the webhook this session
            else:
                log.info("release %s announced in #releases (webhook)", rel.get("tag_name"))
                return True
        try:
            await self.call("POST", f"/channels/{self.releases_ch}/messages", {"embeds": [embed]})
        except Exception as e:
            log.warning("could not post release %s: %s", rel.get("tag_name"), e)
            return False
        log.info("release %s announced in #releases", rel.get("tag_name"))
        return True

    async def release_check(self):
        """Post every published GitHub release that has not been announced yet (oldest first). Returns the count posted."""
        if not self.releases_ch:
            return 0
        rels = await asyncio.to_thread(fetch_releases, self.releases_cfg.get("repo", RELEASES_REPO))
        rels = [r for r in (rels or []) if isinstance(r, dict) and not r.get("draft") and r.get("tag_name")]
        seen = self.state["announced_releases"]
        if not seen:
            # first check: remember the existing releases and announce only the newest one
            for r in rels[1:]:
                seen.append(r["tag_name"])
            self.save()
            rels = rels[:1]
        else:
            rels = [r for r in rels if r["tag_name"] not in seen]
        posted = 0
        for r in reversed(rels):                 # oldest first
            if not await self.post_release(r):
                break
            seen.append(r["tag_name"])
            self.state["announced_releases"] = seen[-100:]
            seen = self.state["announced_releases"]
            self.save()
            posted += 1
        return posted

    async def release_loop(self):
        """Check GitHub for new releases every [releases] poll_seconds (default 300). Never raises."""
        interval = max(60, int(self.releases_cfg.get("poll_seconds", 300)))
        delay = 0
        while True:
            await self.sleep(delay)
            delay = interval
            try:
                await self.release_check()
            except Exception as e:
                log.warning("release check failed: %s", e)

    async def site_loop(self):
        """Poll the site's event feed every [site] poll_seconds (backoff up to 10 min on errors). Never raises."""
        interval = max(5, int(self.site_cfg.get("poll_seconds", 30)))
        delay = interval
        while True:
            await self.sleep(delay)
            if not self.site:
                continue
            try:
                await self.poll_site_once()
                delay = interval
            except Exception as e:
                delay = min(max(delay, interval) * 2, 600)
                log.warning("site poll failed (next try in %ds): %s", delay, e)
            try:
                await self.flush_leaderboard()
            except Exception as e:
                log.warning("leaderboard flush failed: %s", e)

    # ---------------------------------------------------------------- welcome
    async def welcome(self, d):
        if not self.opts.get("welcome_on_join") or not self.ready_done:
            return
        ch = self.chan_ids.get(self.opts.get("welcome_channel", "welcome"))
        uid = (d.get("user") or {}).get("id")
        if not ch or not uid or ps.placeholders(self.opts.get("welcome_text", "")):
            return
        try:
            text = self.opts["welcome_text"].format(mention=f"<@{uid}>", rules=self._m("rules"), roles=self._m("roles"))
        except Exception:
            text = self.opts["welcome_text"].replace("{mention}", f"<@{uid}>").replace("{rules}", self._m("rules")).replace("{roles}", self._m("roles"))
        try:
            await self.call("POST", f"/channels/{ch}/messages", {"content": text})
        except Exception as e:
            log.warning("welcome failed: %s", e)

    def _m(self, name):
        c = self.chan_ids.get(name)
        return f"<#{c}>" if c else f"#{name}"

    # ---------------------------------------------------------------- counters
    async def stats_tick(self, refresh=True):
        """Bring the counter channels in step. refresh=True re-reads the member count and the site's results count
        (REST); refresh=False uses what is known (member join/leave events). Renames are coalesced: at most one per
        counter channel every COUNTER_MIN_GAP seconds and only when the text changed; stats_loop retries every minute."""
        if not self.ready_done:
            return
        if refresh:
            try:
                g = await self.call("GET", f"/guilds/{self.guild}")
                if g.get("member_count") is not None:
                    self.member_count = g["member_count"]
            except Exception as e:
                log.warning("stats refresh failed: %s", e)
            st = await self.site_stats()
            self.site_runs = st["runs_valid"] if st and st.get("runs_valid") is not None else None
        results = self.site_runs if self.site_runs is not None else len(self.results)
        values = {"members": self.member_count, "results": results}
        for cat in self.cfg.get("categories", []):
            for ch in cat.get("channels", []):
                stat = ch.get("live_stat")
                if stat not in values or values[stat] is None:
                    continue
                base = ch["name"].split(":")[0]
                target_base = ps.disp(self.cfg, {**ch, "name": base})
                for c in self.channels:
                    if c.get("name", "").split(":")[0] in (base, target_base):
                        new = ps.disp(self.cfg, {**ch, "name": f"{base}: {values[stat]}"})
                        if c.get("name") != new and self.now() - self.counter_last.get(c["id"], -1e9) >= COUNTER_MIN_GAP:
                            self.counter_last[c["id"]] = self.now()
                            try:
                                await self.call("PATCH", f"/channels/{c['id']}", {"name": new})
                                c["name"] = new
                                log.info("counter %s -> %s", stat, new)
                            except Exception as e:
                                log.warning("counter rename failed: %s", e)
                        break

    async def stats_loop(self):
        """Every minute: rename counters whose 10-minute gap is over (no REST unless a rename is due); every
        stats_interval_seconds (at least 600): also re-read the member and results counts."""
        interval = max(600, int(self.opts.get("stats_interval_seconds", 600)))
        last_refresh = self.now()
        while True:
            await self.sleep(60)
            try:
                refresh = self.now() - last_refresh >= interval
                if refresh:
                    last_refresh = self.now()
                await self.stats_tick(refresh=refresh)
            except Exception as e:
                log.warning("stats tick failed: %s", e)

    async def sweep_loop(self):
        while True:
            await self.sleep(300)
            try:
                if self.cfg.get("tickets"):
                    await self.ticket_sweep()
            except Exception as e:
                log.warning("ticket sweep failed: %s", e)
            try:
                await self.forum_sweep()
            except Exception as e:
                log.warning("forum sweep failed: %s", e)

    async def inbox_loop(self):
        interval = max(5, int(self.results_cfg.get("inbox_poll_seconds", 15)))
        while True:
            await self.sleep(interval)
            try:
                await self.process_inbox()
            except Exception as e:
                log.warning("inbox loop failed: %s", e)

    # ---------------------------------------------------------------- forums
    async def post_data(self, forum_id, tid):
        try:
            resp = await self.call("POST", f"/channels/{forum_id}/post-data", {"thread_ids": [tid]})
            return ((resp or {}).get("threads") or {}).get(tid) or {}
        except Exception as e:
            log.warning("post-data failed for %s: %s", tid, e)
            return {}

    async def on_thread_create(self, d, startup=False):
        tid = str(d.get("id"))
        parent = str(d.get("parent_id"))
        self.cache_thread(d)
        if not tid or tid in self.seen_threads:
            return
        kind = self.forum_by_channel.get(parent)
        if not kind:
            self.mark_seen(tid)
            return
        if startup:
            created = _iso_ts((d.get("thread_metadata") or {}).get("create_timestamp"))
            if created is not None and self.now() - created > 14 * 86400:
                self.mark_seen(tid)
                return
        self.mark_seen(tid)
        if kind == "bug_reports":
            await self.check_bug_report(d, self.forums[kind])
        elif kind == "settings_by_spec" and self.forums[kind]["cfg"].get("auto_tag", True):
            await self.auto_tag_settings(d, self.forums[kind])

    @staticmethod
    def _has_version(content):
        m = re.search(r"(?im)^\s*[-*]?\s*medusa(?:\s*bench)?\s*version\s*:?\s*(.+?)\s*$", content)
        if m and not re.fullmatch(r"[\s*_`\-—:]*", m.group(1) or ""):
            return True
        if re.search(r"(?i)\bversion\b[^\n]{0,30}\bv?\d+\.\d+(?:\.\d+)?\b", content):
            return True
        if re.search(r"(?im)^\s*[-*]?\s*(?:medusa\s*)?version\s*:?\s*v?\d+\.\d+", content):
            return True
        return False

    @staticmethod
    def _has_bundle(attachments):
        images = (".png", ".jpg", ".jpeg", ".webp", ".gif")
        for a in attachments or []:
            fn = str(a.get("filename") or "").lower()
            if "bundle" in fn or not fn.endswith(images):
                return True
        return False

    async def _bug_thread_state(self, tid, parent):
        data = await self.post_data(parent, tid)
        first = (data or {}).get("first_message") or {}
        content = first.get("content") or ""
        atts = list(first.get("attachments") or [])
        try:
            msgs = await self.call("GET", f"/channels/{tid}/messages?limit=20") or []
            for m in msgs:
                content += "\n" + (m.get("content") or "")
                atts.extend(m.get("attachments") or [])
        except Exception:
            pass
        return self._has_version(content), self._has_bundle(atts)

    async def check_bug_report(self, th, info):
        tid, parent = str(th["id"]), info["channel_id"]
        cfg = info["cfg"]
        version_ok, bundle_ok = await self._bug_thread_state(tid, parent)
        if version_ok and bundle_ok:
            return
        needs_name = (cfg.get("needs_info_tag") or "Needs info").lower()
        needs_id = info["tags"].get(needs_name)
        tags = await self.current_tags(tid)
        if needs_id and needs_id not in tags:
            tags.append(needs_id)
            try:
                await self.apply_tags(tid, tags)
            except Exception as e:
                log.warning("could not tag Needs info on %s: %s", tid, e)
        missing = []
        if not version_ok:
            missing.append("Medusa Bench version")
        if not bundle_ok:
            missing.append("bug bundle attachment")
        days = int(cfg.get("close_after_days", 7))
        text = (f"<@{th.get('owner_id')}> this bug report is missing: {', '.join(missing)}. "
                f"Add it to your post or attach it in a reply. It is tagged **Needs info** and will be closed after {days} days without the required info.")
        try:
            await self.call("POST", f"/channels/{tid}/messages", {"content": text})
        except Exception as e:
            log.warning("bug report reply failed: %s", e)
        self.watch[tid] = {"kind": "bug_reports", "parent": parent, "due": self.now() + days * 86400,
                           "tag": needs_id, "days": days}
        self.save()
        await self.mod_log(f"Bug report <#{tid}> tagged Needs info (missing: {', '.join(missing)})")

    async def recheck_bug_thread(self, d):
        """A new message in a watched bug thread may supply the missing version/bundle."""
        tid = str(d.get("channel_id"))
        w = self.watch.get(tid)
        if not w or w.get("kind") != "bug_reports":
            return
        version_ok, bundle_ok = await self._bug_thread_state(tid, w["parent"])
        if not (version_ok and bundle_ok):
            return
        tags = await self.current_tags(tid)
        tag_id = w.get("tag")
        if tag_id and tag_id in tags:
            tags = [t for t in tags if t != tag_id]
            try:
                await self.apply_tags(tid, tags)
            except Exception as e:
                log.warning("could not clear Needs info on %s: %s", tid, e)
        del self.watch[tid]
        self.save()
        try:
            await self.call("POST", f"/channels/{tid}/messages", {"content": "Thanks — the required info is there now, **Needs info** removed."})
        except Exception:
            pass
        await self.mod_log(f"Bug report <#{tid}> info complete, Needs info removed")

    async def auto_tag_settings(self, th, info):
        tid, parent = str(th["id"]), info["channel_id"]
        data = await self.post_data(parent, tid)
        first = (data or {}).get("first_message") or {}
        text = str(th.get("name") or "") + "\n" + str(first.get("content") or "")
        tags = info["tags"]
        wanted = []

        def add(name):
            t = tags.get(name.lower())
            if t and t not in wanted:
                wanted.append(t)

        if re.search(r"(?i)\b(nvidia|geforce|rtx|gtx)\b", text):
            add("NVIDIA")
        if re.search(r"(?i)\b(amd|radeon|rx\s?\d)", text):
            add("AMD")
        if re.search(r"(?i)\b(intel)\b|\barc\s*a?\d", text):
            add("Intel Arc")
        if re.search(r"(?i)\b(laptop|notebook)\b", text):
            add("Laptop")
        if re.search(r"(?i)\b(handheld|steam\s*deck|rog\s*ally)\b", text):
            add("Handheld")
        if re.search(r"(?i)(frame\s*gen|frame generation|\bfg\b|dlss\s*fg|fsr\s*fg)", text):
            add("Frame gen")
        fps_vals = [int(x) for x in re.findall(r"(?i)(\d{2,3})\s*(?:fps|avg)", text)]
        if fps_vals:
            mx = max(fps_vals)
            if mx >= 60:
                add("60 fps+")
            elif mx >= 20:
                add("30-60 fps")
        m = re.search(r"(?i)(\d{1,2})\s*gb\s*(?:vram)", text) or re.search(r"(?i)\b(?:rtx|gtx|rx)\s*[a-z]*\s*(\d{1,2})\s*gb\b", text)
        if m:
            n = int(m.group(1))
            if n <= 6:
                add("6 GB")
            elif n <= 8:
                add("8 GB")
            elif n <= 12:
                add("10-12 GB")
            else:
                add("16 GB+")
        if not wanted:
            return
        existing = await self.current_tags(tid)
        new = existing + [t for t in wanted if t not in existing]
        if new[:5] != existing:
            try:
                await self.apply_tags(tid, new[:5])
                log.info("auto-tagged settings post %s (%d tags)", tid, len(new[:5]))
            except Exception as e:
                log.warning("auto-tag failed on %s: %s", tid, e)

    async def forum_sweep(self):
        for tid, w in list(self.watch.items()):
            if w.get("kind") != "bug_reports":
                continue
            if self.now() < w.get("due", 0):
                continue
            try:
                th = await self.call("GET", f"/channels/{tid}")
            except Exception as e:
                if "404" in str(e):
                    del self.watch[tid]
                    self.save()
                continue
            tags = list(th.get("applied_tags") or [])
            if w.get("tag") and w["tag"] not in tags:
                del self.watch[tid]
                self.save()
                continue
            days = w.get("days", 7)
            try:
                await self.call("POST", f"/channels/{tid}/messages",
                                {"content": f"Closed after {days} days without the required info. Reopen the post when you have the version and bug bundle."})
                await self.call("PATCH", f"/channels/{tid}", {"archived": True, "locked": True, "applied_tags": tags})
            except Exception as e:
                log.warning("could not close bug report %s: %s", tid, e)
                continue
            del self.watch[tid]
            self.save()
            await self.mod_log(f"Bug report <#{tid}> closed after {days} days (Needs info)")


async def real_connect(url):
    import websockets  # pip install websockets
    ws = await websockets.connect(url, max_size=None)

    class W:
        async def send(self, m):
            await ws.send(m)

        async def recv(self):
            try:
                return await ws.recv()
            except websockets.exceptions.ConnectionClosed as e:
                raise GatewayClosed(getattr(e.rcvd, "code", None))

        async def close(self, code=1000):
            await ws.close(code)
    return W()


def discover(instance):
    req = urllib.request.Request(f"https://{instance}/.well-known/fluxer", headers={"User-Agent": UA})
    with urllib.request.urlopen(req, timeout=30) as r:
        ep = json.load(r)["endpoints"]
    gw = ep["gateway"]
    gw += ("&" if "?" in gw else "?") + "v=1&encoding=json"
    return ep["api_public"].rstrip("/") + "/v1", gw


async def discover_forever(instance, sleep=asyncio.sleep, fetch=discover):
    """discover() until it works: waits 2, 4, 8 ... 60 s (then 60 s) between tries, one MB_DISCOVER_RETRY line per failed try."""
    delay, tries = 1, 0
    while True:
        tries += 1
        try:
            return await asyncio.to_thread(fetch, instance)
        except Exception as e:
            delay = min(delay * 2, 60)
            log.warning("MB_DISCOVER_RETRY could not read https://%s/.well-known/fluxer (try %d, %s: %s); next try in %d s",
                        instance, tries, type(e).__name__, str(e)[:120], delay)
            await sleep(delay)


async def amain(args):
    token = os.environ.get("FLUXER_BOT_TOKEN", "")
    instance, guild = os.environ.get("FLUXER_INSTANCE", ""), os.environ.get("FLUXER_GUILD_ID", "")
    if not (token and instance and guild):
        raise SystemExit("Set FLUXER_BOT_TOKEN, FLUXER_INSTANCE and FLUXER_GUILD_ID in this shell (see community/README.md).")
    handlers = [logging.handlers.RotatingFileHandler(args.log_file, maxBytes=1_000_000, backupCount=3, encoding="utf-8")]
    if not args.no_console:
        handlers.append(logging.StreamHandler())
    for h in handlers:
        h.addFilter(Redact(token))
        h.setFormatter(logging.Formatter("%(asctime)s %(levelname)s %(message)s"))
        log.addHandler(h)
    log.setLevel(logging.INFO)
    cfg = ps.load(args.config)
    ps.validate(cfg)
    site_cfg = cfg.get("site") or {}
    site_token = os.environ.get(site_cfg.get("token_env") or "MBENCH_BOT_TOKEN", "")
    for h in handlers:
        h.filters.clear()
        h.addFilter(Redact([token, site_token]))
    site = SiteClient(site_cfg["base_url"], site_token) if site_cfg.get("base_url") else None
    log.info("results site: %s", f"{site.base} (bot token {'set' if site_token else 'NOT set'})" if site else "off ([site] base_url empty)")
    state_file = Path(args.log_file).with_name("bot_state.json")
    log.info("MB_START config %s, state %s", Path(args.config).name, state_file.name)
    base, gw_url = await discover_forever(instance)
    bot = Medusa(cfg, guild, Rest(base, token), state_file=str(state_file), site=site)
    events = Dispatcher(bot.on_dispatch, value=bot.event_value, wanted=lambda t: t in Medusa.HANDLED)
    gw = Gateway(gw_url, token, events.submit, real_connect)
    tasks = [asyncio.ensure_future(bot.stats_loop()), asyncio.ensure_future(bot.sweep_loop()),
             asyncio.ensure_future(bot.inbox_loop()), asyncio.ensure_future(bot.site_loop()),
             asyncio.ensure_future(bot.release_loop())]
    try:
        code = await gw.run()
    finally:
        events.close()
        for t in tasks:
            t.cancel()
    return 1 if code else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    here = Path(__file__).resolve().parent
    ap.add_argument("--config", default=str(here.parent / "server.toml"))
    ap.add_argument("--log-file", default=str(here / "medusa_bot.log"),
                    help="log file; bot_state.json and the results inbox live in the same folder")
    ap.add_argument("--no-console", action="store_true", help="log to the file only (used by run_bot.ps1)")
    return asyncio.run(amain(ap.parse_args()))


if __name__ == "__main__":
    sys.exit(main())
