#!/usr/bin/env python3
"""Offline tests for medusa_bot.py: the full bot feature set on a synthetic layout built from
community/server.toml, plus the results-site bridge with a fake site.

    python3 community/bot/tests/test_bot.py
"""
import asyncio
import copy
import json
import sys
import tempfile
import unittest
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
BOT = HERE.parent
sys.path.insert(0, str(BOT))
sys.path.insert(0, str(BOT.parent))
import plan_server as ps  # noqa: E402
import medusa_bot as mb  # noqa: E402

sys.stdout.reconfigure(encoding="utf-8")
GID = "100"
BASE_CFG = ps.load(BOT.parent / "server.toml")


def layout(cfg):
    """Live-like roles/channels from server.toml: display names with emoji, forum tags with ids."""
    roles = [{"id": GID, "name": "@everyone"}] + [{"id": "R" + r["name"], "name": r["name"]} for r in cfg["roles"] if r["name"] != "@everyone"]
    chans = []
    for i, cat in enumerate(cfg["categories"]):
        cat_id = f"cat{i}"
        chans.append({"id": cat_id, "name": ps.disp(cfg, cat), "type": 4})
        for ch in cat["channels"]:
            if ch.get("remove"):
                continue
            c = {"id": "ch-" + ch["name"], "name": ps.disp(cfg, ch), "type": 15 if ch["type"] == "forum" else 0, "parent_id": cat_id}
            if ch.get("live_stat"):
                c["type"] = 2
            if ch.get("tags"):
                c["available_tags"] = [{"id": f"tag-{ch['name']}-{t}", "name": t} for t in ch["tags"]]
            chans.append(c)
    return roles, chans


class FakeRest:
    def __init__(self, cfg):
        self.cfg = cfg
        self.roles, self.channels = layout(cfg)
        self.calls = []
        self.threads = {}
        self.first_messages = {}
        self.seq = 1000
        self.fail_delete = False
        self.fail_dm = False
        self.webhooks = []
        self.base = "https://fluxer.test/v1"
        self.msgs = {
            "ch-roles": [{"id": "M-roles", "content": cfg["reaction_roles"]["intro"]}],
            "ch-rules": [{"id": "M-rules", "content": cfg["messages"]["rules"]["text"].strip()}],
            "ch-open-a-ticket": [{"id": "M-ticket", "content": cfg["messages"]["ticket"]["text"].strip()}],
        }

    def request(self, method, path, body=None):
        self.calls.append((method, path, body))
        base = path.split("?")[0]
        if method == "GET" and base == f"/guilds/{GID}/roles":
            return self.roles
        if method == "GET" and base == f"/guilds/{GID}/channels":
            return self.channels
        if method == "GET" and base == f"/guilds/{GID}":
            return {"id": GID, "member_count": 2}
        if method == "GET" and base == f"/guilds/{GID}/threads/active":
            return {"threads": list(self.threads.values())}
        if method == "GET" and base.endswith("/messages"):
            return self.msgs.get(base.split("/")[2], [])
        if method == "GET" and base.startswith("/channels/") and base.endswith("/webhooks"):
            return self.webhooks
        if method == "POST" and base.endswith("/post-data"):
            return {"threads": {t: {"first_message": self.first_messages.get(t)} for t in (body or {}).get("thread_ids", [])}}
        if method == "GET" and base.startswith("/channels/") and base.count("/") == 2:
            return self.threads.get(base.split("/")[2], {})
        if method == "POST" and base == f"/guilds/{GID}/channels":
            return {"id": "new-ticket-1"}
        if method == "POST" and base == "/users/@me/channels":
            if self.fail_dm:
                raise RuntimeError("DM -> 403: forbidden")
            return {"id": "dm-" + str((body or {}).get("recipient_id"))}
        if method == "POST" and base.endswith("/messages"):
            self.seq += 1
            return {"id": str(self.seq)}
        if method == "PATCH" and base.startswith("/channels/"):
            cid = base.split("/")[2]
            if cid in self.threads and body and "applied_tags" in body:
                self.threads[cid]["applied_tags"] = list(body["applied_tags"])
            return {"id": cid}
        if method == "DELETE" and self.fail_delete:
            raise RuntimeError("DELETE -> 500: boom")
        return {}

    def posts(self, cid):
        return [c[2] for c in self.calls if c[0] == "POST" and c[1] == f"/channels/{cid}/messages"]


class FakeSite:
    """Async stand-in for SiteClient: routes by path, records calls, can fail."""

    def __init__(self):
        self.base = "https://bench.test"
        self.calls = []
        self.events = []
        self.down = False
        self.stats = {"runs_total": 12, "runs_valid": 9, "runs_today": 2, "gpus": 3, "packs": 1, "latest_accepted_at": "2026-12-14T15:49:00Z"}
        self.lb = {"min_n": 20, "group_key": "c2|k", "n_runs": 64, "group": {"pack_id": "v02", "pack_sha256": "8f3a" + "b" * 60, "console": "series-x",
                   "resolution": "2560x1440", "frame_gen_on": False, "title_build": "1.0.2.1", "runtime": "larp 1.3.1"},
                   "rows": [{"rank": 1, "gpu": "RX 9070 XT", "n": 30, "median": 212.4, "best": 231.5, "p10": 188.0, "p90": 228.1, "enough": True},
                            {"rank": 2, "gpu": "RTX 4070", "n": 25, "median": 147.5, "best": 160.0, "p10": 130.0, "p90": 155.0, "enough": True},
                            {"rank": None, "gpu": "Arc B580", "n": 9, "enough": False}]}
        self.posted = []
        self.profile = None

    async def get_json(self, path, auth=False):
        self.calls.append(("GET", path, auth))
        if self.down:
            raise mb.SiteError(None, "URLError")
        p = urllib.parse.urlparse(path)
        q = dict(urllib.parse.parse_qsl(p.query))
        if p.path == "/api/v1/bot/events":
            assert auth
            if q.get("since") == "latest":
                return {"events": [], "next": self.events[-1]["id"] if self.events else None}
            ids = [e["id"] for e in self.events]
            start = ids.index(q["since"]) + 1 if q.get("since") in ids else 0
            batch = self.events[start:start + int(q.get("limit", 100))]
            return {"events": batch, "next": batch[-1]["id"] if batch else q.get("since") or None}
        if p.path == "/api/v1/stats":
            return self.stats
        if p.path == "/api/v1/leaderboard":
            if q.get("view") == "runs":
                return {"group": self.lb["group"], "rows": [{"rank": 1, "upload_id": "a" * 26, "score": 231.5, "gpu": "RX 9070 XT", "cpu": "7800X3D",
                                                              "verification": "validated", "flags": ["SCORE_MAD_OUTLIER"]}]}
            return self.lb
        if p.path.startswith("/api/v1/gpus/"):
            if "nope" in p.path:
                raise mb.SiteError(404, "not_found")
            return {"gpu": "NVIDIA GeForce RTX 4070", "slug": "nvidia-geforce-rtx-4070", "min_n": 20,
                    "groups": [dict(self.lb["group"], n=25, enough=True, median=147.5, rank=2, n_gpus_ranked=5, best=160.0)]}
        if p.path.startswith("/api/v1/results/"):
            return {"accepted_day": "2026-12-14", "personal": False, "flags": [], "standing": {"enough": True, "rank": 4, "n": 74, "percentile": 94.6},
                    "verification": {"tier": "validated"}, "result": {"hw": {"gpu_name": "RTX 4070"}, "result": {"score": 147.5, "rendered_fps": 88.5, "low1_fps": 61},
                                                                     "settings": {"preset": "series-x", "resolution": "2560x1440"}, "pack": {"pack_id": "v02"}, "date": "2026-12-14"}}
        if p.path == "/api/v1/packs":
            return {"packs": [{"pack_id": "v02", "version": "0.2.0", "title": "Benchmark v0.2", "pack_sha256": None, "scenes": [{}, {}], "current": True}]}
        if p.path == "/api/v1/bot/profile":
            if self.profile is not None:
                return self.profile
            raise mb.SiteError(404, "not_found")
        raise mb.SiteError(404, "not_found")

    async def post_json(self, path, body, auth=False):
        self.calls.append(("POST", path, auth))
        self.posted.append((path, body))
        if self.down:
            raise mb.SiteError(None, "URLError")
        if path == "/api/v1/claims":
            if body["delete_token"] == "taken":
                raise mb.SiteError(409, "already_claimed")
            if body["delete_token"] != "goodtoken":
                raise mb.SiteError(404, "not_found_or_bad_token")
            return {"claimed": True, "upload_id": body["upload_id"]}
        if path == "/api/v1/bot/link":
            return {"code": "c" * 16, "url": "https://bench.test/link?code=" + "c" * 16, "expires_at": "x"}
        if path == "/api/v1/bot/verify":
            if body["upload_id"] == "z" * 26:
                raise mb.SiteError(404, "not_found")
            return {"upload_id": body["upload_id"], "verification": {"tier": body["tier"]}}
        raise mb.SiteError(404, "not_found")


def accepted(uid, **over):
    d = {"upload_id": uid, "url": f"https://bench.test/r/{uid}", "score": 147.5, "rendered_fps": 88.5, "low1_fps": 61.0, "gpu": "RTX 4070",
         "preset": "series-x", "console": "series-x", "resolution": "2560x1440", "frame_gen_on": False, "pack_id": "v02", "pack_sha256": "8f3a" + "b" * 60,
         "personal": False, "flags": [], "validity": {"valid": True}, "verification": "self-reported",
         "standing": {"group_key": "c2|k", "n": 74, "enough": True, "rank": 4, "percentile": 94.6}}
    d.update(over)
    return d


def ev(i, typ, data):
    return {"schema": "mbench-event/1", "id": f"evt_{i:04d}", "type": typ, "created_at": "2026-12-14T15:49:00Z", "site": "https://bench.test", "data": data}


class Base(unittest.IsolatedAsyncioTestCase):
    gate_on = True

    async def make(self, site=None, site_cfg=None, tweak=None, edit=None):
        """tweak(rest) changes the fake live server and edit(cfg) the config, both before GUILD_CREATE."""
        cfg = copy.deepcopy(BASE_CFG)
        cfg["rules_gate"]["rules_gate"] = self.gate_on
        if site_cfg:
            cfg["site"].update(site_cfg)
        if edit:
            edit(cfg)
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.rest = FakeRest(cfg)
        if tweak:
            tweak(self.rest)
        self.clock = [1_700_000_000.0]

        async def nosleep(_):
            pass
        self.bot = mb.Medusa(cfg, GID, self.rest, sleep=nosleep, state_file=str(Path(self.tmp.name) / "bot_state.json"),
                             now=lambda: self.clock[0], site=site)
        await self.bot.on_dispatch("READY", {"user": {"id": "BOT"}})
        await self.bot.on_dispatch("GUILD_CREATE", {"id": GID, "member_count": 2})
        return self.bot

    async def say(self, content, uid="77", cid="c1", roles=(), dm=False, mid="m1"):
        d = {"id": mid, "channel_id": cid, "member": {"roles": list(roles), "nick": "Tester | 4070"}, "author": {"id": uid, "username": "tester"}, "content": content}
        if not dm:
            d["guild_id"] = GID
        else:
            d.pop("member")                                                   # DMs carry no guild member
        await self.bot.on_dispatch("MESSAGE_CREATE", d)
        out = self.rest.posts(cid)
        return out[-1]["content"] if out and "content" in out[-1] else None


class LiveFeatureTests(Base):
    """Core bot behavior (reaction roles, tickets, forums, local results and commands)."""

    async def test_setup(self):
        bot = await self.make()
        self.assertEqual(len(bot.watch_rr["M-roles"]), 9)
        self.assertEqual(bot.gate[2], "✅")
        self.assertEqual(set(bot.forums), {"bug_reports", "settings_by_spec", "help_forum"})
        self.assertEqual((bot.leaderboard_ch, bot.share_ch), ("ch-leaderboard", "ch-share-results"))
        self.assertIsNone(bot.site)                                         # [site] base_url = "" as shipped
        puts = [c for c in self.rest.calls if c[0] == "PUT" and "/reactions/" in c[1]]
        self.assertGreaterEqual(len(puts), 11)

    async def test_post_result_and_inbox(self):
        bot = await self.make()
        self.rest.calls.clear()
        entry = await bot.post_result({"gpu": "RTX 4070", "avg_fps": 88.5, "low_1pct": 61, "validity": "Valid", "user": "42"})
        self.assertEqual(entry["avg_fps"], 88.5)
        self.assertTrue(self.rest.posts("ch-share-results")[0]["embeds"])
        lb_post = self.rest.posts("ch-leaderboard")[0]
        self.assertEqual(lb_post["content"], "")
        self.assertIn("RTX 4070", lb_post["embeds"][0]["description"])
        ren = [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/ch-Results: 0"]
        self.assertTrue(ren and ren[-1][2]["name"].endswith("Results: 1"))
        await bot.post_result({"gpu": "Bad GPU", "avg_fps": 999, "validity": "Invalid"})
        self.assertNotIn("Bad GPU", bot._leaderboard_text())
        (bot.inbox_dir / "a.json").write_text(json.dumps({"gpu": "RTX 5060", "avg_fps": 55}), encoding="utf-8")
        await bot.process_inbox()
        self.assertTrue((bot.inbox_dir / "done" / "a.json").exists())
        (bot.inbox_dir / "bad.json").write_text("{not json", encoding="utf-8")
        await bot.process_inbox()
        self.assertTrue((bot.inbox_dir / "failed" / "bad.json").exists())

    async def test_local_embed_matches_site_embed(self):
        bot = await self.make()
        self.rest.calls.clear()
        await bot.post_result({"gpu": "RTX 4070", "avg_fps": 88.5, "low_1pct": 61, "resolution": "2560x1440", "preset": "series-x",
                               "framegen": "off", "validity": "Valid", "user": "42"})
        local = self.rest.posts("ch-share-results")[0]["embeds"][0]
        site = bot.result_embed(accepted("a" * 26))
        names = ["Score", "Avg / 1% low", "Preset · resolution · FG", "Pack", "Standing", "Validity"]
        self.assertEqual([f["name"] for f in local["fields"]], names)
        self.assertEqual([f["name"] for f in site["fields"]], names)
        self.assertEqual(local["color"], 0xFF7A45); self.assertEqual(site["color"], 0xFF7A45)
        self.assertEqual(local["footer"], {"text": "Medusa Bench · self-reported, unverified"})
        self.assertEqual(local["footer"], site["footer"])
        self.assertEqual(local["title"], "RTX 4070 — 88.5 score · 88.5 fps")
        lf = {f["name"]: f["value"] for f in local["fields"]}
        self.assertEqual(lf["Score"], "88.5 (60 fps = 100)")
        self.assertEqual(lf["Avg / 1% low"], "88.5 / 61.0 fps")
        self.assertEqual(lf["Preset · resolution · FG"], "series-x · 2560x1440 · FG off")
        self.assertEqual(lf["Pack"], "- · -")
        self.assertEqual(lf["Standing"], "not ranked")
        self.assertEqual(lf["Validity"], "Valid · self-reported")
        await bot.post_result({"gpu": "RX 9070 XT", "score": 212.4, "avg_fps": 127.4, "low_1pct": 95, "resolution": "2560x1440",
                               "preset": "series-x", "framegen": "on", "validity": "Invalid", "rank": False})
        local2 = self.rest.posts("ch-share-results")[-1]["embeds"][0]
        self.assertEqual(local2["title"], "RX 9070 XT — 212.4 score · 127.4 fps")
        self.assertEqual([f["name"] for f in local2["fields"]], names)
        lf2 = {f["name"]: f["value"] for f in local2["fields"]}
        self.assertEqual(lf2["Avg / 1% low"], "127.4 / 95.0 fps")
        self.assertIn("FG on", lf2["Preset · resolution · FG"])
        self.assertEqual(lf2["Validity"], "Not valid · self-reported")

    async def test_local_embed_validity_labels(self):
        bot = await self.make()
        cases = [
            ({}, "Not stated · self-reported"),
            ({"validity": ""}, "Not stated · self-reported"),
            ({"validity": "not stated"}, "Not stated · self-reported"),
            ({"validity": "Not stated"}, "Not stated · self-reported"),
            ({"validity": {}}, "Not stated · self-reported"),
            ({"validity": "Valid"}, "Valid · self-reported"),
            ({"validity": "Invalid"}, "Not valid · self-reported"),
            ({"validity": {"valid": True}}, "Valid · self-reported"),
            ({"validity": {"valid": False}}, "Not valid · self-reported"),
        ]
        for i, (extra, expected) in enumerate(cases):
            self.rest.calls.clear()
            await bot.post_result({"gpu": f"GPU {i}", "avg_fps": 60.0 + i, **extra})
            embed = self.rest.posts("ch-share-results")[0]["embeds"][0]
            value = next(f["value"] for f in embed["fields"] if f["name"] == "Validity")
            self.assertEqual(value, expected, extra)

    async def test_normalise_and_embed_local_and_site_shapes(self):
        bot = await self.make()
        local = await bot.post_result({"gpu": "RTX 4070", "avg_fps": 88.5, "low_1pct": 61.0,
                                       "resolution": "2560x1440", "preset": "series-x", "framegen": "off", "validity": "Valid"})
        self.assertEqual((local["avg_fps"], local["score"], local["low_1pct"]), (88.5, 88.5, 61.0))
        le = self.rest.posts("ch-share-results")[-1]["embeds"][0]
        lf = {f["name"]: f["value"] for f in le["fields"]}
        self.assertEqual(le["title"], "RTX 4070 — 88.5 score · 88.5 fps")
        self.assertEqual(lf["Avg / 1% low"], "88.5 / 61.0 fps")
        site_shaped = {"gpu": "RTX 4070", "score": 147.5, "rendered_fps": 88.5, "low1_fps": 61.0,
                       "console": "series-x", "resolution": "2560x1440", "frame_gen_on": False,
                       "validity": {"valid": True}, "verification": "self-reported"}
        entry = await bot.post_result(site_shaped)
        self.assertEqual((entry["avg_fps"], entry["score"], entry["low_1pct"]), (88.5, 147.5, 61.0))
        self.assertEqual(entry["validity"], "valid")
        se = self.rest.posts("ch-share-results")[-1]["embeds"][0]
        sf = {f["name"]: f["value"] for f in se["fields"]}
        self.assertEqual(se["title"], "RTX 4070 — 147.5 score · 88.5 fps")
        self.assertEqual(sf["Score"], "147.5 (60 fps = 100)")
        self.assertEqual(sf["Avg / 1% low"], "88.5 / 61.0 fps")
        self.assertIn("series-x · 2560x1440 · FG off", sf["Preset · resolution · FG"])
        self.assertEqual(sf["Validity"], "Valid · self-reported")
        for key in ("low_1pct", "1pct_low", "low1pct", "low1_fps"):
            self.assertEqual(bot._normalise_result({"gpu": "G", "avg_fps": 60, key: 42})["low_1pct"], 42.0, key)

    async def test_ticket_privacy_and_staff_ping(self):
        bot = await self.make()
        self.rest.calls.clear()
        self.assertEqual(await bot.open_ticket("111"), "new-ticket-1")
        create = [c for c in self.rest.calls if c[0] == "POST" and c[1] == f"/guilds/{GID}/channels"][0]
        ow = {o["id"]: o for o in create[2]["permission_overwrites"]}
        self.assertTrue(int(ow["RMember"]["deny"]) >> 10 & 1, "Member must be denied VIEW_CHANNEL on ticket channels")
        self.assertTrue(int(ow[GID]["deny"]) >> 10 & 1)
        msg = self.rest.posts("new-ticket-1")[0]["content"]
        self.assertIn("<@&RMaintainer>", msg)
        self.assertIn("<@111>", msg)
        await bot.open_ticket("111")                                          # duplicate -> DM notice
        self.assertIn("you already have an open ticket", self.rest.posts("dm-111")[-1]["content"])

    async def test_bug_report_flow(self):
        bot = await self.make()
        tid = "9001"
        th = {"id": tid, "type": 11, "guild_id": GID, "parent_id": "ch-bug-reports", "owner_id": "77", "name": "Crash", "applied_tags": [],
              "thread_metadata": {"create_timestamp": "2026-12-14T20:00:00Z"}}
        self.rest.threads[tid] = th
        self.rest.first_messages[tid] = {"content": "- Medusa Bench version:\n- GPU: RTX 4070", "attachments": []}
        await bot.on_thread_create(th)
        needs = bot.forums["bug_reports"]["tags"]["needs info"]
        self.assertIn(needs, self.rest.threads[tid]["applied_tags"])
        self.assertIn(tid, bot.watch)
        self.rest.first_messages[tid] = {"content": "- Medusa Bench version: 0.1.0", "attachments": [{"filename": "bug-bundle-0.1.0.zip"}]}
        await bot.recheck_bug_thread({"channel_id": tid, "author": {"id": "77"}})
        self.assertNotIn(tid, bot.watch)
        self.assertNotIn(needs, self.rest.threads[tid]["applied_tags"])
        # sweep closes an expired watch
        bot.watch["9400"] = {"kind": "bug_reports", "parent": "ch-bug-reports", "due": bot.now() - 5, "tag": needs, "days": 7}
        self.rest.threads["9400"] = {"id": "9400", "applied_tags": [needs]}
        await bot.forum_sweep()
        patch = [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/9400"][-1]
        self.assertTrue(patch[2]["archived"] and patch[2]["locked"])

    async def test_settings_autotag_solved_and_tag(self):
        bot = await self.make()
        tid = "9100"
        th = {"id": tid, "type": 11, "guild_id": GID, "parent_id": "ch-settings-by-spec", "owner_id": "77",
              "name": "RTX 4070 | 5600 | 32GB | 1080p", "applied_tags": [], "thread_metadata": {"create_timestamp": "2026-12-14T20:00:00Z"}}
        self.rest.threads[tid] = th
        self.rest.first_messages[tid] = {"content": "RTX 4070 12GB VRAM, 75 fps, frame gen off"}
        await bot.on_thread_create(th)
        tags = bot.forums["settings_by_spec"]["tags"]
        got = set(self.rest.threads[tid]["applied_tags"])
        for want in ("nvidia", "10-12 gb", "60 fps+", "frame gen"):
            self.assertIn(tags[want], got)
        hid = "9200"
        self.rest.threads[hid] = {"id": hid, "type": 11, "guild_id": GID, "parent_id": "ch-help-forum", "owner_id": "77", "applied_tags": []}
        bot.cache_thread(self.rest.threads[hid])
        await self.say("!solved", cid=hid)
        self.assertIn(bot.forums["help_forum"]["tags"]["solved"], self.rest.threads[hid]["applied_tags"])
        n = len(self.rest.calls)
        await self.say("!tag AMD", cid=tid)                                    # not staff: ignored
        self.assertFalse([c for c in self.rest.calls[n:] if c[0] == "PATCH"])
        await self.say("!tag AMD", cid=tid, uid="88", roles=["RModerator"])
        self.assertIn(tags["amd"], self.rest.threads[tid]["applied_tags"])
        self.assertIn("Unknown tag", await self.say("!tag Nope", cid=tid, uid="88", roles=["RModerator"]))
        self.assertIn("removed", await self.say("!untag AMD", cid=tid, uid="88", roles=["RModerator"]))
        self.assertNotIn(tags["amd"], self.rest.threads[tid]["applied_tags"])
        n = len(self.rest.calls)
        await self.say("!untag AMD", cid=tid)                                  # not staff: ignored
        self.assertFalse([c for c in self.rest.calls[n:] if c[0] == "PATCH"])

    async def test_local_commands_without_site(self):
        bot = await self.make()
        await bot.post_result({"gpu": "RTX 4070", "avg_fps": 88.5, "validity": "Valid"})
        await bot.post_result({"gpu": "RX 9070 XT", "avg_fps": 120.0, "validity": "Valid"})
        before = len(self.rest.posts("c1"))
        msg = await self.say("!leaderboard")
        self.assertLess(msg.find("RX 9070 XT"), msg.find("RTX 4070"))
        self.assertIn("not configured", " ".join(p["content"] for p in self.rest.posts("c1")[before:]))
        self.assertIn("RX 9070 XT", await self.say("!mb lb"))
        self.assertIn("RTX 4070", await self.say("!mb gpu rtx"))
        before = len(self.rest.posts("c1"))
        await self.say("!mb top 3")
        self.assertIn("not configured", " ".join(p["content"] for p in self.rest.posts("c1")[before:]))
        stats = await self.say("!stats")
        self.assertIn("Results: 2", stats); self.assertIn("Members: 2", stats)
        self.assertIn("not configured", stats)
        help_ = await self.say("!mb help")
        self.assertIn("!mb leaderboard", help_); self.assertIn("!ticket", help_)
        self.assertIn("needs 1 runs", help_); self.assertNotIn("needs 20 runs", help_)
        self.assertIn("not configured", help_)
        self.assertIn("!mb leaderboard", await self.say("!commands"))
        self.assertIn("!mb leaderboard", await self.say("!mb"))
        for cmd in ("!mb result " + "a" * 26, "!mb packs", "!mb link", "!mb me"):
            self.assertIn("not configured", await self.say(cmd), cmd)
        dm_claim = await self.say(f"!mb claim {'a' * 26} secret-token", uid="55", cid="dm-55", dm=True)
        self.assertIn("not configured", dm_claim); self.assertNotIn("secret-token", dm_claim)
        v = await self.say(f"!mb verify {'a' * 26} validated", uid="88", roles=["RModerator"])
        self.assertIn("not configured", v)
        self.assertIn("Thanks", await self.say(f"!mb flag {'a' * 26} bad"))


class GateOffTests(Base):
    gate_on = False

    async def test_gate_off(self):
        bot = await self.make()
        self.assertIsNone(bot.gate)
        await bot.on_dispatch("MESSAGE_REACTION_ADD", {"guild_id": GID, "message_id": "M-rules", "user_id": "U1", "channel_id": "ch-rules", "emoji": {"name": "✅"}})
        self.assertFalse(any("RMember" in c[1] for c in self.rest.calls if c[0] == "PUT"))


class SiteBridgeTests(Base):
    async def site_bot(self, **cfg):
        self.site = FakeSite()
        return await self.make(site=self.site, site_cfg={"base_url": "https://bench.test", **cfg})

    async def test_poll_consumes_events_posts_and_cleans_up(self):
        bot = await self.site_bot(backfill=True)
        uid, uid2 = "a" * 26, "b" * 26
        self.site.events = [ev(1, "result.accepted", accepted(uid, flags=["SCORE_MAD_OUTLIER"])),
                            ev(2, "result.accepted", accepted("p" * 26, personal=True, standing=None)),
                            ev(3, "result.accepted", accepted(uid2, standing={"enough": True, "rank": 1, "n": 30, "percentile": 100.0})),
                            ev(4, "leaderboard.updated", {"group_key": "c2|k"})]
        self.assertEqual(await bot.poll_site_once(), 4)
        posts = self.rest.posts("ch-share-results")
        self.assertEqual(len(posts), 2)                                       # personal run skipped
        e = posts[0]["embeds"][0]
        self.assertEqual(e["title"], "RTX 4070 — 147.5 score · 88.5 fps")
        self.assertEqual(e["color"], 0xFF7A45)
        self.assertEqual(e["footer"], {"text": "Medusa Bench · self-reported, unverified"})
        self.assertEqual([x["name"] for x in e["fields"]],
                         ["Score", "Avg / 1% low", "Preset · resolution · FG", "Pack", "Standing", "Validity"])
        f = {x["name"]: x["value"] for x in e["fields"]}
        self.assertEqual(f["Standing"], "#4 of 74 (top 6%)")
        self.assertEqual(f["Avg / 1% low"], "88.5 / 61.0 fps")
        self.assertIn("8f3ab", f["Pack"]); self.assertIn("series-x · 2560x1440 · FG off", f["Preset · resolution · FG"])
        self.assertIn("flagged for review", f["Validity"]); self.assertIn("self-reported", f["Validity"])
        self.assertEqual(e["url"], f"https://bench.test/r/{uid}")
        self.assertIn("New #1", posts[1]["embeds"][0]["description"])
        ann = bot.state["announcements"]
        self.assertEqual(set(ann), {uid, uid2})
        self.assertEqual(ann[uid]["channel_id"], "ch-share-results")
        self.assertTrue(any(c[0] == "PUT" and f"/messages/{ann[uid]['message_id']}/reactions/" in c[1] for c in self.rest.calls))  # ⚠ reaction
        self.assertEqual(bot.state["events_since"], "evt_0004")
        saved = json.loads(Path(bot.state_file).read_text(encoding="utf-8"))
        self.assertEqual(saved["events_since"], "evt_0004"); self.assertIn(uid, saved["announcements"])
        # leaderboard.updated -> debounced refresh of the #leaderboard message from site rows
        self.assertTrue(await bot.flush_leaderboard())
        lb_post = self.rest.posts("ch-leaderboard")[-1]
        self.assertEqual(lb_post["content"], "")
        e = lb_post["embeds"][0]
        self.assertEqual(e["title"], "Medusa Bench Leaderboard")
        self.assertEqual(e["color"], mb.EMBED_COLOR)
        self.assertEqual(e["footer"], {"text": mb.LEADERBOARD_FOOTER})
        self.assertIn("v02 (8f3abbbb) · series-x · 2560x1440 · Frame gen OFF", e["description"])
        self.assertIn("https://bench.test/leaderboard.html?group_key=", e["url"])
        names = [f["name"] for f in e["fields"]]
        self.assertIn("🥇 RX 9070 XT", names)
        values = " ".join(f["value"] for f in e["fields"])
        self.assertIn("212.4", values); self.assertIn("127.4", values)
        self.assertIn("Arc B580 (9 of 20 runs)", values)
        self.assertTrue(any("group_key=c2%7Ck" in c[1] for c in self.site.calls if c[1].startswith("/api/v1/leaderboard")))
        bot.lb_dirty = {"group_key": "c2|k"}
        self.assertFalse(await bot.flush_leaderboard())                       # debounced: < 60 s
        self.clock[0] += 61
        self.assertTrue(await bot.flush_leaderboard())
        # replay of the same events is idempotent; deleted removes the post; second poll continues after the cursor
        self.site.events.append(ev(5, "result.deleted", {"upload_id": uid, "by": "owner"}))
        self.site.events.append(ev(6, "verification.updated", {"upload_id": uid2, "tier": "staff-reviewed", "by": "Mod", "note": "ok"}))
        self.site.events.append(ev(7, "result.flagged", {"upload_id": uid2, "flags": ["SCORE_MAD_OUTLIER"], "reason": "outlier"}))
        self.site.events.append(ev(8, "result.claimed", {"upload_id": uid2, "display": "Tester", "profile_id": "p1", "via": "link"}))
        mid = ann[uid]["message_id"]
        self.assertEqual(await bot.poll_site_once(), 4)
        self.assertIn(("DELETE", f"/channels/ch-share-results/messages/{mid}", None), self.rest.calls)
        self.assertNotIn(uid, bot.state["announcements"])
        self.assertEqual(bot.state["announcements"][uid2]["tier"], "staff-reviewed")
        edit = [c for c in self.rest.calls if c[0] == "PATCH" and c[1].endswith(f"/messages/{ann[uid2]['message_id']}")]
        self.assertIn("staff-reviewed", json.dumps(edit[-1][2]))
        modlog = " ".join(p["content"] for p in self.rest.posts("ch-mod-log"))
        self.assertIn("staff-reviewed", modlog); self.assertIn("Site flagged result", modlog)
        self.assertIn("linked to profile **Tester**", modlog)
        bot.state["events_since"] = "evt_0001"; bot.state["seen_events"] = [f"evt_{i:04d}" for i in range(1, 9)]
        n = len(self.rest.posts("ch-share-results"))
        await bot.poll_site_once()
        self.assertEqual(len(self.rest.posts("ch-share-results")), n)         # dedupe by event id

    async def test_leaderboard_edits_existing_embed_message(self):
        bot = await self.site_bot()
        self.rest.msgs["ch-leaderboard"] = [{"id": "LB1", "content": "", "embeds": [{"title": "Medusa Bench Leaderboard"}]}]
        bot.lb_dirty = {"group_key": "c2|k"}
        bot.lb_last = -1e9
        self.assertTrue(await bot.flush_leaderboard())
        self.assertFalse(self.rest.posts("ch-leaderboard"))                    # no duplicate post
        patch = [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/ch-leaderboard/messages/LB1"]
        self.assertTrue(patch and patch[-1][2]["embeds"][0]["title"] == "Medusa Bench Leaderboard")
        self.assertEqual(patch[-1][2]["content"], "")

    async def test_first_start_skips_history_and_survives_errors(self):
        bot = await self.site_bot()
        self.site.events = [ev(1, "result.accepted", accepted("a" * 26))]
        self.assertEqual(await bot.poll_site_once(), 0)                       # no backfill: cursor -> head
        self.assertEqual(bot.state["events_since"], "evt_0001")
        self.assertFalse(self.rest.posts("ch-share-results"))
        # a failing handler blocks the cursor (retried next poll), then is skipped after 5 failures
        self.site.events.append(ev(2, "result.accepted", accepted("c" * 26)))
        self.site.events.append(ev(3, "result.accepted", accepted("d" * 26)))
        orig = bot.on_result_accepted
        async def boom(d):
            if d["upload_id"] == "c" * 26:
                raise RuntimeError("discord hiccup")
            await orig(d)
        bot.on_result_accepted = boom
        for _ in range(4):
            await bot.poll_site_once()
            self.assertEqual(bot.state["events_since"], "evt_0001")
        await bot.poll_site_once()
        self.assertEqual(bot.state["events_since"], "evt_0003")
        self.assertIn("d" * 26, bot.state["announcements"])
        # site down: the loop logs and backs off, never raises
        self.site.down = True
        with self.assertRaises(mb.SiteError):
            await bot.poll_site_once()
        sleeps = []
        async def rec(s):
            sleeps.append(s)
            if len(sleeps) > 3:
                raise asyncio.CancelledError
        bot.sleep = rec
        with self.assertRaises(asyncio.CancelledError):
            await bot.site_loop()
        self.assertEqual(sleeps[:3], [30, 60, 120])

    async def test_results_counter_from_site_stats(self):
        bot = await self.site_bot()
        await bot.stats_tick()
        ren = [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/ch-Results: 0"]
        self.assertTrue(ren[-1][2]["name"].endswith("Results: 9"))
        self.site.down = True
        self.clock[0] += mb.COUNTER_MIN_GAP                                   # one rename per counter per 10 min
        await bot.post_result({"gpu": "X", "avg_fps": 1})                     # local fallback when unreachable
        ren = [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/ch-Results: 0"]
        self.assertTrue(ren[-1][2]["name"].endswith("Results: 1"))

    async def test_site_commands(self):
        await self.site_bot()
        lb = await self.say("!mb leaderboard v02 rtx 4070 series-x fg off")
        self.assertIn("RX 9070 XT", lb); self.assertIn("not enough runs yet: arc b580 (9 of 20 runs)", lb.lower())
        self.assertIn("https://bench.test/leaderboard.html?group_key=", lb)
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse([c[1] for c in self.site.calls if c[1].startswith("/api/v1/leaderboard")][-1]).query))
        self.assertEqual((q["pack_id"], q["preset"], q["frame_gen"], q["gpu"]), ("v02", "series-x", "0", "rtx 4070"))
        self.assertIn("RX 9070 XT", await self.say("!mb lb"))
        top = await self.say("!mb top 5")
        self.assertIn("231.5", top); self.assertIn("⚠", top)
        self.assertIn("https://bench.test/r/" + "a" * 26, top)
        self.assertIn("#2 of 5", await self.say("!mb gpu rtx 4070"))
        self.assertIn("No validated results", await self.say("!mb gpu nope"))
        res = await self.say("!mb result " + "a" * 26)
        self.assertIn("#4 of 74 (top 6%)", res); self.assertIn("validated", res)
        self.assertIn("https://bench.test/r/" + "a" * 26, res)
        self.assertIn("Results: 9 validated", await self.say("!stats"))
        self.assertIn("v02 0.2.0", await self.say("!mb packs"))
        self.assertIn("https://bench.test/packs.html", await self.say("!mb packs"))
        self.assertIn("No results linked", await self.say("!mb me"))
        self.site.down = True
        self.assertIn("unreachable", await self.say("!mb result " + "a" * 26))
        await self.say("!mb leaderboard")
        last2 = " ".join(p["content"] for p in self.rest.posts("c1")[-2:])
        self.assertIn("unreachable", last2); self.assertIn("local list", last2)     # then the local fallback

    async def test_help_site_link_and_dynamic_min_n(self):
        await self.site_bot(min_n=7)
        reply = await self.say("!mb help")
        self.assertIn("needs 7 runs", reply); self.assertNotIn("needs 20 runs", reply)
        self.assertIn("https://bench.test/", reply)
        for cmd in ("!mb link", "!mb claim", "!mb me", "!mb flag", "!mb verify", "!ticket", "!close", "!solved", "!tag"):
            self.assertIn(cmd, reply)

    async def test_site_down_handling(self):
        await self.site_bot()
        self.site.down = True
        for cmd, expect_local in (("!mb leaderboard", "No validated results yet."), ("!mb top", "No validated results yet."),
                                  ("!mb gpu rtx", "No validated results")):
            before = len(self.rest.posts("c1"))
            await self.say(cmd)
            sent = " ".join(p["content"] for p in self.rest.posts("c1")[before:])
            self.assertIn("unreachable", sent, cmd)
            self.assertIn(expect_local, sent, cmd)
        self.assertIn("unreachable", await self.say("!mb result " + "a" * 26))
        self.assertIn("unreachable", await self.say("!mb packs"))
        self.assertIn("unreachable", await self.say("!mb me"))
        self.assertIn("unreachable", await self.say("!mb link", uid="55"))
        st = await self.say("!mb stats")
        self.assertIn("bot cache", st); self.assertIn("unreachable", st)
        reply = await self.say(f"!mb claim {'a' * 26} goodtoken", uid="55", cid="dm-55", dm=True, mid="m-dm2")
        self.assertIn("unreachable", reply); self.assertNotIn("goodtoken", reply)
        self.assertIn("Thanks", await self.say(f"!mb flag {'a' * 26} bad"))
        v = await self.say(f"!mb verify {'a' * 26} validated", uid="88", roles=["RModerator"])
        self.assertIn("unreachable", v)

    async def test_me_lists_linked_results(self):
        await self.site_bot()
        self.site.profile = {"profile": {"display": "Tester 4070"}, "results": [{}, {}],
                             "best_per_group": [{"score": 147.5, "gpu": "RTX 4070", "preset": "series-x", "resolution": "2560x1440",
                                                 "upload_id": "a" * 26}]}
        msg = await self.say("!mb me", uid="55")
        self.assertIn("Tester 4070", msg); self.assertIn("2 linked result(s)", msg)
        self.assertIn("147.5", msg); self.assertIn("https://bench.test/r/" + "a" * 26, msg)
        self.assertTrue(any(c[1].startswith("/api/v1/bot/profile") and "provider_user_id=55" in c[1] and c[2] for c in self.site.calls))

    async def test_link_sends_dm_only(self):
        await self.site_bot()
        reply = await self.say("!mb link", uid="55")
        self.assertIn("sent you a DM", reply)
        self.assertNotIn("code=", reply)
        self.assertIn("link?code=", self.rest.posts("dm-55")[-1]["content"])
        self.assertEqual(self.site.posted[-1], ("/api/v1/bot/link", {"provider": "fluxer", "provider_user_id": "55", "display": "Tester 4070"}))

    async def test_link_dm_failure_and_dm_invocation(self):
        await self.site_bot()
        self.rest.fail_dm = True
        reply = await self.say("!mb link", uid="55")
        self.assertIn("could not DM", reply)
        self.assertNotIn("link?code=", reply)
        self.assertNotIn("link?code=", " ".join(p["content"] for p in self.rest.posts("c1")))
        self.rest.fail_dm = False
        reply = await self.say("!mb link", uid="55", cid="dm-55", dm=True)
        self.assertTrue(reply.startswith("Open this link within 10 minutes"))
        self.assertIn("link?code=", reply)
        self.assertIn("Do not share it", reply)
        self.assertNotIn("link?code=", " ".join(p["content"] for p in self.rest.posts("c1")))

    async def test_claim_dm_only_and_message_deleted(self):
        await self.site_bot()
        rid = "k" * 26
        reply = await self.say(f"!mb claim {rid} goodtoken", uid="55", cid="c1", mid="m-public")
        self.assertIn("DM me", reply)
        self.assertIn(("DELETE", "/channels/c1/messages/m-public", None), self.rest.calls)
        self.assertFalse([p for p in self.site.posted if p[0] == "/api/v1/claims"])
        self.assertNotIn("goodtoken", reply)
        reply = await self.say(f"!mb claim {rid} goodtoken", uid="55", cid="dm-55", dm=True, mid="m-dm")
        self.assertIn("linked to your profile", reply)
        self.assertNotIn("goodtoken", reply)
        self.assertIn(("DELETE", "/channels/dm-55/messages/m-dm", None), self.rest.calls)
        path, body = [p for p in self.site.posted if p[0] == "/api/v1/claims"][-1]
        self.assertEqual(body, {"upload_id": rid, "delete_token": "goodtoken", "provider": "fluxer", "provider_user_id": "55", "display": "tester"})
        self.assertTrue([c for c in self.site.calls if c[1] == "/api/v1/claims" and c[2]])     # authenticated
        self.assertTrue(any("claimed by <@55>" in p["content"] for p in self.rest.posts("ch-mod-log")))
        bad = await self.say(f"!mb claim {rid} wrongtoken", uid="55", cid="dm-55", dm=True)
        self.assertIn("do not match", bad); self.assertNotIn("wrongtoken", bad)
        self.assertNotIn("goodtoken", " ".join(p.get("content", "") for c, p in [(c[1], c[2]) for c in self.rest.calls if c[2]] if isinstance(p, dict)))

    async def test_claim_errors_and_validation(self):
        await self.site_bot()
        rid = "k" * 26
        reply = await self.say(f"!mb claim {rid} taken", uid="55", cid="dm-55", dm=True)
        self.assertIn("already claimed", reply); self.assertNotIn("taken", reply)
        reply = await self.say(f"!mb claim bad {rid} secret", uid="55", cid="dm-55", dm=True)
        self.assertIn("Usage", reply); self.assertNotIn("secret", reply)
        n = len([p for p in self.site.posted if p[0] == "/api/v1/claims"])
        reply = await self.say(f"!mb claim {rid} goodtoken", uid="55", cid="c1", mid="m-pub2")
        self.assertIn("DM me", reply); self.assertNotIn("goodtoken", reply)
        self.assertIn(("DELETE", "/channels/c1/messages/m-pub2", None), self.rest.calls)
        self.assertEqual(len([p for p in self.site.posted if p[0] == "/api/v1/claims"]), n)

    async def test_verify_staff_only_and_flag_cooldown(self):
        bot = await self.site_bot()
        rid = "v" * 26
        n = len(self.site.posted)
        await self.say(f"!mb verify {rid} staff-reviewed looks right", uid="77")
        self.assertEqual(len(self.site.posted), n)                            # not staff: silently ignored
        reply = await self.say(f"!mb verify {rid} staff-reviewed looks right", uid="88", roles=["RModerator"])
        self.assertIn("staff-reviewed", reply)
        self.assertEqual(self.site.posted[-1][1], {"upload_id": rid, "tier": "staff-reviewed", "by": "Tester 4070", "note": "looks right"})
        self.assertIn("Usage", await self.say(f"!mb verify {rid} gold", uid="88", roles=["RModerator"]))
        self.assertIn("No result with that id", await self.say(f"!mb verify {'z' * 26} validated", uid="88", roles=["RModerator"]))
        self.assertIn("Usage", await self.say("!mb flag not-an-id", uid="77"))
        self.assertIn("Thanks", await self.say(f"!mb flag {rid} too fast"))
        self.assertIn(f"`{rid}` flagged by <@77>: too fast", self.rest.posts("ch-mod-log")[-1]["content"])
        self.assertIn("every 5 minutes", await self.say(f"!mb flag {rid} again"))
        self.clock[0] += 301
        self.assertIn("Thanks", await self.say(f"!mb flag {rid} again"))
        del bot


class SiteClientTests(unittest.TestCase):
    def test_headers_errors_and_no_token_leak(self):
        seen = []

        class Resp:
            def __init__(self, body): self.body = body
            def read(self): return self.body
            def __enter__(self): return self
            def __exit__(self, *a): return False

        def opener(req, timeout):
            seen.append(req)
            if req.full_url.endswith("/fail"):
                import io
                import urllib.error
                raise urllib.error.HTTPError(req.full_url, 401, "no", {}, io.BytesIO(b'{"error":"unauthorized"}'))
            if req.full_url.endswith("/off"):
                import io
                import urllib.error
                raise urllib.error.HTTPError(req.full_url, 503, "off", {}, io.BytesIO(b'{"error":"bot_api_disabled"}'))
            if req.full_url.endswith("/down"):
                import urllib.error
                raise urllib.error.URLError("refused")
            return Resp(b'{"ok":true}')

        c = mb.SiteClient("https://bench.test/", "SECRET-TOKEN", opener=opener)
        self.assertEqual(c.request("GET", "/api/v1/bot/events", auth=True), {"ok": True})
        self.assertEqual(seen[-1].get_header("Authorization"), "Bot SECRET-TOKEN")
        c.request("GET", "/api/v1/stats")
        self.assertIsNone(seen[-1].get_header("Authorization"))               # public routes send no token
        with self.assertRaises(mb.SiteError) as e:
            c.request("GET", "/fail", auth=True)
        self.assertEqual((e.exception.status, e.exception.code), (401, "unauthorized"))
        self.assertNotIn("SECRET", str(e.exception))
        with self.assertRaises(mb.SiteError) as e:
            c.request("GET", "/off")
        self.assertEqual((e.exception.status, e.exception.code), (503, "bot_api_disabled"))
        self.assertIn("switched off", mb.Medusa._site_err(e.exception))
        with self.assertRaises(mb.SiteError) as e:
            c.request("GET", "/down")
        self.assertIsNone(e.exception.status)
        self.assertIn("unreachable", mb.Medusa._site_err(e.exception))
        with self.assertRaises(mb.SiteError) as e:
            mb.SiteClient("https://x", None).request("GET", "/a", auth=True)
        self.assertEqual(e.exception.code, "no_token")
        self.assertIn("no site token", mb.Medusa._site_err(e.exception))
        with self.assertRaises(mb.SiteError) as e:
            mb.SiteClient("", "t").request("GET", "/a")
        self.assertEqual(e.exception.code, "not_configured")
        self.assertIn("not configured", mb.Medusa._site_err(e.exception))

    def test_redact_many(self):
        import logging
        rec = logging.LogRecord("x", 20, "", 0, "a %s b %s", ("TOK1", "TOK2"), None)
        mb.Redact(["TOK1", "TOK2", ""]).filter(rec)
        self.assertEqual(rec.getMessage(), "a *** b ***")

    def test_parse_lb_args(self):
        q, n = mb.Medusa.parse_lb_args(["v02", "RTX", "4070", "fg", "on", "1440p", "amd", "7"])
        self.assertEqual(q, {"pack_id": "v02", "frame_gen": "1", "resolution": "1440p", "vendor": "amd", "gpu": "rtx 4070"})
        self.assertEqual(n, 7)

    def test_fg_on_and_embed_color(self):
        self.assertTrue(mb._fg_on(True)); self.assertTrue(mb._fg_on("on")); self.assertTrue(mb._fg_on("1"))
        self.assertFalse(mb._fg_on(False)); self.assertFalse(mb._fg_on("off")); self.assertFalse(mb._fg_on(None))
        self.assertEqual(mb.EMBED_COLOR, 0xFF7A45)


VIEW = 1 << ps.PERM_BITS["VIEW_CHANNEL"]


def hide_category(rest, name, how="deny"):
    """Live category hidden from @everyone: an explicit VIEW deny, or no overwrite while @everyone lacks VIEW."""
    cat = next(c for c in rest.channels if c["type"] == 4 and c["name"].endswith(name))
    if how == "deny":
        cat["permission_overwrites"] = [{"id": GID, "type": 0, "allow": "0", "deny": str(VIEW)}]
    else:
        cat["permission_overwrites"] = []
        next(r for r in rest.roles if r["id"] == GID)["permissions"] = "0"


class GateDriftTests(Base):
    """Finding 1: rules_gate = false in config, but the live permissions still hide member categories."""
    gate_on = False

    async def test_drift_keeps_granting_member(self):
        with self.assertLogs("medusa", level="INFO") as cm:
            bot = await self.make(tweak=lambda r: hide_category(r, "Community"))
        drift = [m for m in cm.output if m.startswith("WARNING:medusa:MB_GATE_DRIFT")]
        self.assertEqual(len(drift), 1)
        self.assertIn("Community", drift[0]); self.assertIn("sync", drift[0]); self.assertIn("rules_gate = true", drift[0])
        self.assertTrue(bot.gate_drift)
        self.assertEqual(bot.gate[1:], ("M-rules", "✅", "RMember"))        # exactly as with the gate on
        self.assertTrue(any(c[0] == "PUT" and c[1].startswith("/channels/ch-rules/messages/M-rules/reactions/") for c in self.rest.calls))
        await bot.on_dispatch("MESSAGE_REACTION_ADD", {"guild_id": GID, "message_id": "M-rules", "user_id": "U1", "channel_id": "ch-rules", "emoji": {"name": "✅"}})
        self.assertIn(("PUT", f"/guilds/{GID}/members/U1/roles/RMember", None), self.rest.calls)

    async def test_drift_from_everyone_base_permissions(self):
        bot = await self.make(tweak=lambda r: hide_category(r, "Results", how="base"))
        self.assertTrue(bot.gate_drift and bot.gate)

    async def test_no_drift_when_server_agrees_and_recheck_on_guild_create(self):
        def tweak(rest):
            for c in rest.channels:          # staff-only and role-gated categories are hidden by design: not drift
                if c["type"] == 4 and (c["name"].endswith("Staff") or c["name"].endswith("Archive")):
                    c["permission_overwrites"] = [{"id": GID, "type": 0, "allow": "0", "deny": str(VIEW)}]
                elif c["type"] == 4:
                    c["permission_overwrites"] = [{"id": GID, "type": 0, "allow": str(VIEW), "deny": "0"}]
        with self.assertLogs("medusa", level="INFO") as cm:
            bot = await self.make(tweak=tweak)
        self.assertIsNone(bot.gate); self.assertFalse(bot.gate_drift)
        self.assertTrue(any("MB_GATE_OFF" in m for m in cm.output))
        hide_category(self.rest, "Support")                                 # server changes, bot reconnects
        await bot.on_dispatch("GUILD_CREATE", {"id": GID})
        self.assertTrue(bot.gate_drift and bot.gate)
        for c in self.rest.channels:
            c.pop("permission_overwrites", None)
        await bot.on_dispatch("GUILD_CREATE", {"id": GID})                  # after sync: gate off again
        self.assertIsNone(bot.gate)

    async def test_drift_without_member_role_does_not_crash(self):
        def tweak(rest):
            hide_category(rest, "Community")
            rest.roles = [r for r in rest.roles if r["name"] != "Member"]
        with self.assertLogs("medusa", level="WARNING") as cm:
            bot = await self.make(tweak=tweak)
        self.assertIsNone(bot.gate); self.assertTrue(bot.ready_done)
        self.assertTrue(any("MB_GATE_BROKEN" in m for m in cm.output))


class MissingThingsTests(Base):
    """Finding 7: fewer roles/channels on the live server than in server.toml."""

    async def test_missing_roles_and_channels_are_skipped_and_logged_once(self):
        def tweak(rest):
            rest.roles = [r for r in rest.roles if r["name"] not in ("NVIDIA", "VODKA", "Helper")]
            rest.channels = [c for c in rest.channels if c["id"] not in ("ch-share-results", "ch-mod-log")]
        with self.assertLogs("medusa", level="WARNING") as cm:
            bot = await self.make(tweak=tweak)
            await bot.on_dispatch("GUILD_CREATE", {"id": GID})              # second setup: no repeat lines
        self.assertTrue(bot.ready_done)
        out = "\n".join(cm.output)
        for name in ("NVIDIA", "VODKA", "Helper"):
            self.assertEqual(out.count(f"MB_ROLE_MISSING role {name} "), 1, name)
        self.assertEqual(out.count("MB_CHANNEL_MISSING channel #share-results"), 1)
        self.assertEqual(len(bot.watch_rr["M-roles"]), 7)
        self.assertNotIn(None, bot.watch_rr["M-roles"].values())
        seeded = [urllib.parse.unquote(c[1].split("/reactions/")[1].split("/")[0]) for c in self.rest.calls
                  if c[0] == "PUT" and c[1].startswith("/channels/ch-roles/messages/M-roles/reactions/")]
        self.assertNotIn("🟩", seeded); self.assertNotIn("🍸", seeded); self.assertIn("🟥", seeded)
        n = len(self.rest.calls)
        await bot.on_dispatch("MESSAGE_REACTION_ADD", {"guild_id": GID, "message_id": "M-roles", "user_id": "U1", "channel_id": "ch-roles", "emoji": {"name": "🟩"}})
        self.assertEqual(len(self.rest.calls), n)                           # no role call for a missing role
        self.assertEqual(await bot.open_ticket("111"), "new-ticket-1")      # tickets still work without Helper
        await bot.post_result({"gpu": "RTX 4070", "avg_fps": 60})          # no #share-results: no crash

    async def test_unreadable_channel_does_not_stop_setup(self):
        def tweak(rest):
            orig = rest.request
            def request(method, path, body=None):
                if method == "GET" and path.startswith("/channels/ch-roles/messages"):
                    raise RuntimeError("GET -> 403: missing access")
                return orig(method, path, body)
            rest.request = request
        bot = await self.make(tweak=tweak)
        self.assertTrue(bot.ready_done)
        self.assertEqual(bot.watch_rr, {})
        self.assertEqual(bot.ticket_msg, "M-ticket")


class PlaceholderBotTests(Base):
    """Finding 2 (bot side): config text with an unfilled <LINK> placeholder is never posted."""

    async def test_welcome_and_ticket_text_with_placeholders(self):
        def edit(cfg):
            cfg["bot"]["welcome_on_join"] = True
            cfg["bot"]["welcome_text"] = "Welcome {mention}! Downloads: <RELEASES_URL>"
            cfg["tickets"]["template"] = "Hi {mention}, see <SITE_URL>. {staff}"
        with self.assertLogs("medusa", level="WARNING") as cm:
            bot = await self.make(edit=edit)
        self.assertEqual(sum("MB_PLACEHOLDER" in m for m in cm.output), 2)
        await bot.on_dispatch("GUILD_MEMBER_ADD", {"guild_id": GID, "user": {"id": "U9"}})
        self.assertFalse(self.rest.posts("ch-welcome"))
        tid = await bot.open_ticket("111")
        msg = self.rest.posts(tid)[0]["content"]
        self.assertNotIn("<SITE_URL>", msg); self.assertIn("<@111>", msg); self.assertIn("<@&RMaintainer>", msg)

    async def test_filled_welcome_is_posted(self):
        def edit(cfg):
            cfg["bot"]["welcome_on_join"] = True
        bot = await self.make(edit=edit)
        await bot.on_dispatch("GUILD_MEMBER_ADD", {"guild_id": GID, "user": {"id": "U9"}})
        self.assertIn("<@U9>", self.rest.posts("ch-welcome")[0]["content"])


class CounterTests(Base):
    """Finding 4: counter renames coalesced, at most one per channel per 10 minutes, only when the text changed."""

    async def test_join_burst_renames_once_per_window(self):
        bot = await self.make()
        renames = lambda: [c for c in self.rest.calls if c[0] == "PATCH" and c[1] == "/channels/ch-Members: 0"]
        self.assertEqual(len(renames()), 1)                                 # setup: Members: 2
        gets = len([c for c in self.rest.calls if c[1] == f"/guilds/{GID}"])
        for i in range(50):
            await bot.on_dispatch("GUILD_MEMBER_ADD", {"guild_id": GID, "user": {"id": f"U{i}"}})
        await bot.on_dispatch("GUILD_MEMBER_REMOVE", {"guild_id": GID, "user": {"id": "U0"}})
        self.assertEqual(len(renames()), 1)                                 # nothing inside the 10-minute window
        self.assertEqual(len([c for c in self.rest.calls if c[1] == f"/guilds/{GID}"]), gets)   # and no REST per join
        orig = self.rest.request
        self.rest.request = lambda m, p, b=None: {"id": GID, "member_count": 51} if (m, p) == ("GET", f"/guilds/{GID}") else orig(m, p, b)
        sleeps = []

        async def tick(s):                                                  # stats_loop: one wake-up per minute
            sleeps.append(s)
            self.clock[0] += s
            if len(sleeps) > 12:
                raise asyncio.CancelledError
        bot.sleep = tick
        with self.assertRaises(asyncio.CancelledError):
            await bot.stats_loop()
        self.assertEqual(set(sleeps), {60})
        self.assertEqual(len(renames()), 2)                                 # one more, with the final number
        self.assertTrue(renames()[-1][2]["name"].endswith("Members: 51"))
        self.assertEqual(self.clock[0] - 1_700_000_000.0, 13 * 60)
        self.clock[0] += mb.COUNTER_MIN_GAP
        await bot.stats_tick()
        self.assertEqual(len(renames()), 2)                                 # unchanged text: no rename


class MentionTests(Base):
    """Finding 8: site strings cannot ping anyone."""

    async def test_site_strings_are_defanged(self):
        self.site = FakeSite()
        bot = await self.make(site=self.site, site_cfg={"base_url": "https://bench.test", "backfill": True})
        evil = "@everyone RTX <@&123> @here <@!42>"
        self.site.events = [ev(1, "result.accepted", accepted("a" * 26, gpu=evil, preset="@HERE")),
                            ev(2, "result.claimed", {"upload_id": "a" * 26, "display": "x", "profile_id": "<@1>", "via": "@everyone"})]
        await bot.poll_site_once()
        self.site.lb["rows"][0]["gpu"] = evil
        top = await self.say("!mb leaderboard")
        sent = json.dumps([c[2] for c in self.rest.calls if c[2]], ensure_ascii=False)
        for bad in ("@everyone", "@here", "@HERE", "<@&", "<@!", "<@1>"):
            self.assertNotIn(bad, sent, bad)
        self.assertIn("@\u200beveryone RTX <@\u200b&123>", sent)
        self.assertIn("RTX", top)
        e = await bot.post_result({"gpu": "@everyone GPU", "avg_fps": 60, "notes": "<@&5>", "user": "<@&7>"})
        self.assertNotIn("<@&7>", json.dumps(self.rest.posts("ch-share-results")[-1], ensure_ascii=False))
        self.assertEqual(e["user"], "")
        self.assertEqual(mb.defang({"a": ["@everyone", 3, None]}), {"a": ["@\u200beveryone", 3, None]})


class FakeWsY:
    """Gateway socket that yields to the loop on every recv, like a real one."""
    def __init__(self, script):
        self.script, self.sent = script, []

    async def send(self, m):
        self.sent.append(json.loads(m))

    async def recv(self):
        await asyncio.sleep(0)
        if not self.script:
            raise mb.GatewayClosed(4004)
        return json.dumps(self.script.pop(0))

    async def close(self, code=1000):
        pass


class DispatcherTests(unittest.IsolatedAsyncioTestCase):
    """Finding 5: handlers run off the read loop, ordered per channel, bounded backlog."""

    def msg(self, ch, n):
        return ("MESSAGE_CREATE", {"channel_id": ch, "n": n})

    async def test_read_loop_never_waits_on_a_slow_handler(self):
        release, seen = asyncio.Event(), []

        async def handler(t, d):
            seen.append((t, d.get("channel_id"), d.get("n")))
            if d.get("channel_id") == "slow":
                await release.wait()                                       # e.g. REST sleeping on a 429
        disp = mb.Dispatcher(handler)
        ws = FakeWsY([{"op": 10, "d": {"heartbeat_interval": 100000}}, {"op": 0, "t": "READY", "s": 1, "d": {"session_id": "S"}},
                      {"op": 0, "t": "MESSAGE_CREATE", "s": 2, "d": {"channel_id": "slow", "n": 1}},
                      {"op": 0, "t": "MESSAGE_CREATE", "s": 3, "d": {"channel_id": "slow", "n": 2}},
                      {"op": 11}, {"op": 1},
                      {"op": 0, "t": "MESSAGE_CREATE", "s": 4, "d": {"channel_id": "fast", "n": 3}}])

        async def connect(url):
            return ws
        gw = mb.Gateway("ws://x", "T", disp.submit, connect, sleep=lambda s: asyncio.sleep(0), max_sessions=1)
        await asyncio.wait_for(gw.run(), 2)                                 # whole session read while "slow" is stuck
        self.assertEqual(gw.seq, 4)
        self.assertIn({"op": 1, "d": 3}, ws.sent)                           # heartbeat request answered at once
        await asyncio.sleep(0.01)
        self.assertIn(("MESSAGE_CREATE", "fast", 3), seen)
        self.assertNotIn(("MESSAGE_CREATE", "slow", 2), seen)               # same channel waits its turn
        release.set()
        await disp.idle()
        self.assertEqual([x for x in seen if x[1] == "slow"], [("MESSAGE_CREATE", "slow", 1), ("MESSAGE_CREATE", "slow", 2)])

    async def test_order_per_channel_and_setup_first(self):
        seen = []
        gate = asyncio.Event()

        async def handler(t, d):
            if t == "GUILD_CREATE":
                await gate.wait()
            await asyncio.sleep(0)
            seen.append((t, d.get("channel_id"), d.get("n")))
        disp = mb.Dispatcher(handler)
        await disp.submit("GUILD_CREATE", {"id": GID})
        for i in range(5):
            await disp.submit(*self.msg("a", i))
            await disp.submit(*self.msg("b", i))
        await asyncio.sleep(0.01)
        self.assertEqual(seen, [])                                          # everything waits for setup
        gate.set()
        await disp.idle()
        self.assertEqual(seen[0][0], "GUILD_CREATE")
        for ch in ("a", "b"):
            self.assertEqual([n for _, c, n in seen if c == ch], list(range(5)))

    async def test_overflow_drops_counter_work_first(self):
        block = asyncio.Event()

        async def handler(t, d):
            await block.wait()
        value = lambda t, d: 0 if t == "GUILD_MEMBER_REMOVE" else 1
        disp = mb.Dispatcher(handler, value=value, wanted=lambda t: t != "TYPING_START", limit=3)
        await disp.submit("TYPING_START", {"channel_id": "a"})              # not handled by the bot: never queued
        self.assertEqual(disp.size, 0)
        await disp.submit("MESSAGE_CREATE", {"channel_id": "a", "n": 0})
        await asyncio.sleep(0)                                              # lane a now runs (and blocks) item 0
        await disp.submit("GUILD_MEMBER_REMOVE", {"guild_id": GID})
        await disp.submit("MESSAGE_CREATE", {"channel_id": "a", "n": 1})
        await disp.submit("MESSAGE_CREATE", {"channel_id": "a", "n": 2})
        self.assertEqual(disp.size, 3)
        with self.assertLogs("medusa", level="WARNING") as cm:
            await disp.submit("MESSAGE_CREATE", {"channel_id": "a", "n": 3})   # full: the counter event goes
            await disp.submit("MESSAGE_CREATE", {"channel_id": "a", "n": 4})   # full, nothing low-value left: new one goes
        self.assertEqual(disp.dropped, 2)
        self.assertIn("MB_QUEUE_DROP dropped GUILD_MEMBER_REMOVE", cm.output[0])
        self.assertIn("MB_QUEUE_DROP dropped MESSAGE_CREATE", cm.output[1])
        self.assertEqual([d["n"] for _, d in disp.lanes["ch:a"]], [1, 2, 3])
        block.set()
        await disp.idle()
        self.assertEqual(disp.size, 0)

    async def test_handler_errors_are_logged_not_fatal(self):
        seen = []

        async def handler(t, d):
            if d.get("n") == 0:
                raise RuntimeError("boom")
            seen.append(d["n"])
        disp = mb.Dispatcher(handler)
        with self.assertLogs("medusa", level="ERROR"):
            for i in range(3):
                await disp.submit(*self.msg("a", i))
            await disp.idle()
        self.assertEqual(seen, [1, 2])


def gh_release(tag, body="", assets=(), prerelease=False, draft=False, name=None):
    return {"tag_name": tag, "name": name if name is not None else f"Medusa Bench {tag.lstrip('v')}", "body": body,
            "draft": draft, "prerelease": prerelease,
            "html_url": f"https://github.com/Medusa-Bench/medusa-bench/releases/tag/{tag}", "assets": list(assets)}


def gh_asset(name, size=13276402, sha="7c66" + "0" * 60):
    return {"name": name, "size": size, "digest": "sha256:" + sha,
            "browser_download_url": f"https://github.com/Medusa-Bench/medusa-bench/releases/download/v0.1.1/{name}"}


REL_BODY = """## Medusa Bench 0.1.1

### How to update from 0.1.0
1. Download `MedusaBench-0.1.1-windows.zip` and unzip it into a new folder.

### New
- **More tests in the launcher.**
- New explosions scene

### SHA-256
`%(sha)s`  MedusaBench-0.1.1-windows.zip (13,276,402 bytes)
""" % {"sha": "7c66" + "0" * 60}


class ReleaseEmbedTests(unittest.TestCase):
    def test_release_embed_from_github_release(self):
        rel = gh_release("v0.1.1", REL_BODY, [gh_asset("MedusaBench-0.1.1-windows.zip"), gh_asset("SHA256SUMS", 96)])
        e = mb.release_embed(rel)
        self.assertEqual(e["title"], "Medusa Bench 0.1.1")
        self.assertEqual(e["color"], mb.EMBED_COLOR)
        self.assertEqual(e["url"], "https://github.com/Medusa-Bench/medusa-bench/releases/tag/v0.1.1")
        self.assertEqual(e["footer"]["text"], "Medusa Bench · github.com/Medusa-Bench/medusa-bench")
        self.assertIn("**How to update from 0.1.0**", e["description"])
        self.assertIn("1. Download", e["description"])
        self.assertIn("**New**", e["description"])
        self.assertIn("• **More tests in the launcher.**", e["description"])
        self.assertNotIn("##", e["description"])              # no raw markdown headings
        self.assertNotIn("SHA-256", e["description"])         # hash section moved to its field
        self.assertNotIn("Medusa Bench 0.1.1", e["description"].split("\n")[0])   # title line dropped
        fields = {f["name"]: f["value"] for f in e["fields"]}
        self.assertEqual(list(fields), ["Download", "SHA-256", "Verify"])
        self.assertIn("[MedusaBench-0.1.1-windows.zip](", fields["Download"])
        self.assertIn("12.7 MB", fields["Download"])
        self.assertEqual(fields["SHA-256"], "`" + "7c66" + "0" * 60 + "`")
        self.assertIn("[SHA256SUMS](", fields["Verify"])
        self.assertIn("`Get-FileHash .\\MedusaBench-0.1.1-windows.zip -Algorithm SHA256`", fields["Verify"])

    def test_release_embed_prerelease_and_hash_fallback(self):
        body = "# Medusa Bench v0.1.0-rc5 (pre-release)\n\nFirst public build.\n\nSHA-256: `" + "a" * 64 + "`"
        e = mb.release_embed(gh_release("v0.1.0-rc5", body, prerelease=True))
        self.assertTrue(e["description"].startswith("**Pre-release build.**"))
        self.assertNotIn("SHA-256:", e["description"])
        self.assertEqual(e["fields"], [{"name": "SHA-256", "value": "`" + "a" * 64 + "`", "inline": False}])


class ReleaseTests(Base):
    def _patch_fetch(self, rels):
        old = mb.fetch_releases
        mb.fetch_releases = lambda repo=mb.RELEASES_REPO, opener=None: rels
        self.addCleanup(setattr, mb, "fetch_releases", old)

    async def test_first_check_seeds_history_and_posts_only_newest(self):
        bot = await self.make()
        rels = [gh_release("v0.1.1", REL_BODY, [gh_asset("MedusaBench-0.1.1-windows.zip"), gh_asset("SHA256SUMS", 96)]),
                gh_release("v0.1.0"), gh_release("v0.1.0-rc5", prerelease=True),
                gh_release("v0.1.2", draft=True)]
        self._patch_fetch(rels)
        self.assertEqual(await bot.release_check(), 1)
        posts = self.rest.posts("ch-releases")
        self.assertEqual(len(posts), 1)
        self.assertEqual(posts[0]["embeds"][0]["title"], "Medusa Bench 0.1.1")
        self.assertEqual(sorted(bot.state["announced_releases"]), ["v0.1.0", "v0.1.0-rc5", "v0.1.1"])   # draft not recorded
        self.assertEqual(await bot.release_check(), 0)                                     # nothing new -> nothing posted
        rels.insert(0, gh_release("v0.1.2"))
        rels.insert(0, gh_release("v0.1.3"))
        self.assertEqual(await bot.release_check(), 2)
        titles = [p["embeds"][0]["title"] for p in self.rest.posts("ch-releases")]
        self.assertEqual(titles[-2:], ["Medusa Bench 0.1.2", "Medusa Bench 0.1.3"])        # oldest first
        saved = json.loads((Path(self.tmp.name) / "bot_state.json").read_text(encoding="utf-8"))
        self.assertIn("v0.1.3", saved["announced_releases"])

    async def test_announcement_uses_the_webhook_when_present(self):
        bot = await self.make(tweak=lambda r: r.webhooks.extend(
            [{"id": "WH0", "type": 1, "name": "Other", "token": "x"},
             {"id": "WH1", "type": 1, "name": "MedusaBench Releases", "token": "tok"}]))
        sent = []
        bot.webhook_execute = lambda wh, payload: sent.append((wh, payload)) or {}
        self._patch_fetch([gh_release("v0.1.1", REL_BODY, [gh_asset("MedusaBench-0.1.1-windows.zip")])])
        self.assertEqual(await bot.release_check(), 1)
        self.assertEqual(self.rest.posts("ch-releases"), [])                               # not posted as the bot
        self.assertEqual(sent[0][0], {"id": "WH1", "token": "tok"})
        self.assertEqual(sent[0][1]["embeds"][0]["title"], "Medusa Bench 0.1.1")

    async def test_webhook_failure_falls_back_to_bot_message(self):
        bot = await self.make(tweak=lambda r: r.webhooks.append(
            {"id": "WH1", "type": 1, "name": "MedusaBench Releases", "token": "tok"}))

        def boom(wh, payload):
            raise RuntimeError("webhook -> 404")
        bot.webhook_execute = boom
        self._patch_fetch([gh_release("v0.1.1")])
        self.assertEqual(await bot.release_check(), 1)
        self.assertEqual(len(self.rest.posts("ch-releases")), 1)


class StartupTests(unittest.IsolatedAsyncioTestCase):
    """Finding 6: discovery retries forever with backoff capped at 60 s."""

    async def test_discover_retries_with_backoff(self):
        tries, sleeps = [], []

        def fetch(instance):
            tries.append(instance)
            if len(tries) < 9:
                raise OSError("network is unreachable")
            return ("https://api.test/v1", "wss://gw.test?v=1&encoding=json")

        async def rec(s):
            sleeps.append(s)
        with self.assertLogs("medusa", level="WARNING") as cm:
            got = await mb.discover_forever("chat.test", sleep=rec, fetch=fetch)
        self.assertEqual(got[0], "https://api.test/v1")
        self.assertEqual(sleeps, [2, 4, 8, 16, 32, 60, 60, 60])
        self.assertEqual(len(cm.output), 8)
        self.assertTrue(all("MB_DISCOVER_RETRY" in m for m in cm.output))


class DependencyTests(unittest.TestCase):
    """Finding 9: requirements are bounded, the installed websockets fits them and offers what real_connect uses."""

    def test_requirements_bounded_and_installed_version_fits(self):
        import re
        req = (BOT / "requirements.txt").read_text(encoding="utf-8")
        m = re.search(r"^websockets>=([\d.]+),<([\d.]+)\s*$", req, re.M)
        self.assertTrue(m, "websockets must have a lower and an upper bound")
        self.assertIn("Python 3.11", req)
        self.assertGreaterEqual(sys.version_info[:2], (3, 11))
        try:
            import websockets
        except ImportError:
            self.skipTest("websockets not installed: pip install -r community/bot/requirements.txt")
        ver = tuple(int(x) for x in re.findall(r"\d+", websockets.__version__)[:2])
        lo = tuple(int(x) for x in m.group(1).split(".")[:2])
        hi = tuple(int(x) for x in m.group(2).split(".")[:2])
        self.assertTrue(lo <= ver < hi, f"installed websockets {websockets.__version__} is outside {m.group(0)}")

    def test_real_connect_maps_close_codes(self):
        try:
            import websockets
            from websockets.frames import Close
        except ImportError:
            self.skipTest("websockets not installed")

        class Sock:
            async def recv(self):
                raise websockets.exceptions.ConnectionClosed(Close(4004, "auth"), None)

            async def send(self, m):
                pass

            async def close(self, code=1000):
                pass
        orig = websockets.connect

        async def fake_connect(url, **kw):
            self.assertEqual(kw.get("max_size", "unset"), None)
            return Sock()
        websockets.connect = fake_connect
        try:
            async def go():
                w = await mb.real_connect("wss://gw.test")
                with self.assertRaises(mb.GatewayClosed) as e:
                    await w.recv()
                return e.exception.code
            self.assertEqual(asyncio.run(go()), 4004)
        finally:
            websockets.connect = orig


if __name__ == "__main__":
    unittest.main(verbosity=1)
