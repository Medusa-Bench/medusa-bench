import asyncio
import contextlib
import copy
import io
import json
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE)); sys.path.insert(0, str(HERE.parent))
import plan_server as ps  # noqa: E402
import medusa_bot as mb  # noqa: E402

sys.stdout.reconfigure(encoding="utf-8")
CFG_OFF = ps.load(HERE.parent / "server.toml")      # as shipped: rules_gate = false
CFG = ps.load(HERE.parent / "server.toml")
CFG["rules_gate"]["rules_gate"] = True               # most tests exercise the gate-on behaviour
G = "100"
LINKS = {"<SITE_URL>": "https://bench.example", "<PUBLIC_REPO_URL>": "https://git.example/mb", "<RELEASES_URL>": "https://git.example/mb/releases",
         "<CHANGELOG_URL>": "https://git.example/mb/changelog", "<FLUXER_INVITE_URL>": "https://chat.example/invite"}


def filled(cfg):
    """server.toml with every link placeholder filled (what the owner does at migration)."""
    raw = json.dumps(cfg, ensure_ascii=False)
    for k, v in LINKS.items():
        raw = raw.replace(k, v)
    return json.loads(raw)


def quiet(fn, *a, **k):
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = fn(*a, **k)
    return rc, buf.getvalue()


def live():
    roles = [{"id": "100", "name": "@everyone", "permissions": "0", "position": 0}]
    for i, r in enumerate(reversed(ps.active(CFG["roles"]))):
        if r["name"] not in ("@everyone", "Member"):
            roles.append({"id": f"r{i}", "name": r["name"], "permissions": str(ps.mask(r.get("permissions", []))),
                          "color": ps.color_int(r.get("color")), "hoist": bool(r.get("hoist")),
                          "mentionable": bool(r.get("mentionable")), "position": i + 1})
    chans = [{"id": "c0", "name": "📌・Start Here", "type": 4, "parent_id": None}]
    chans.append({"id": "c1", "name": "📜・rules", "type": 0, "parent_id": "c0", "topic": "old", "permission_overwrites": []})
    chans.append({"id": "c2", "name": "🧭・onboarding", "type": 0, "parent_id": "c0", "permission_overwrites": []})
    chans.append({"id": "c3", "name": "👥・Members: 57", "type": 2, "parent_id": None})
    return roles, chans


def find_chan(cfg, name):
    for cat in cfg["categories"]:
        for ch in cat["channels"]:
            if ch["name"] == name and not ch.get("remove"):
                return cat, ch
    raise KeyError(name)


class SyncTests(unittest.TestCase):
    def test_sync(self):
        roles, chans = live()
        _, out = quiet(ps.sync_ops, CFG, roles, chans, G)                  # placeholders: topic left as it is, with a note
        self.assertIn("topic of 📜・rules not written: it still has <RELEASES_URL>", out)
        held = next(o for o in ps.sync_ops(CFG, roles, chans, G) if o["label"].startswith("UPDATE channel 📜・rules"))
        self.assertNotIn("topic", held["label"])
        self.assertNotIn("<RELEASES_URL>", json.dumps(held["body"]({}), ensure_ascii=False))
        ops = ps.sync_ops(filled(CFG), roles, chans, G)
        labels = [o["label"] for o in ops]
        self.assertTrue(any(l == "CREATE role Member" for l in labels))
        self.assertIn("REMOVE channel 🧭・onboarding", labels)
        self.assertTrue(any(l.startswith("UPDATE channel 📜・rules") and "topic" in l for l in labels))
        self.assertTrue(any(l.startswith("UPDATE role @everyone") for l in labels))
        self.assertFalse(any("Members" in l and l.startswith("UPDATE channel") and "name" in l for l in labels))
        deletes = [o for o in ops if o["method"] == "DELETE"]
        self.assertEqual([o["path"] for o in deletes], ["/channels/c2"])   # nothing unmarked is deleted
        ids = {"role:Member": "NEWM"}
        upd = next(o for o in ops if o["label"].startswith("CREATE category") and "Community" in o["label"])
        body = upd["body"](ids)
        self.assertIn("NEWM", [x["id"] for x in body["permission_overwrites"]])
        self.assertTrue(ops == sorted(ops, key=lambda o: o["phase"]))

    def test_gate(self):
        acc = ps.effective_access(CFG, CFG["categories"][1], None)   # Community, gated
        self.assertEqual(acc["@everyone"], "hidden"); self.assertEqual(acc["Member"], "members")
        self.assertEqual(ps.effective_access(CFG, CFG["categories"][0], None)["@everyone"], "read_only")

    def test_gate_switch_default_off(self):
        self.assertFalse(CFG_OFF["rules_gate"]["rules_gate"])
        self.assertFalse(ps.gate_on(CFG_OFF)); self.assertTrue(ps.gate_on(CFG))
        for cat in CFG_OFF["categories"]:
            for ch in [None] + cat["channels"]:
                acc = ps.effective_access(CFG_OFF, cat, ch)
                self.assertNotIn("Member", acc)                       # no Member requirement anywhere
                if not ch or not (ch.get("preset") or ch.get("access")):
                    expected = "hidden" if ps.role_gates(cat, ch) else CFG_OFF["presets"][cat["preset"]].get("@everyone")
                    self.assertEqual(acc.get("@everyone"), expected)
        comm = CFG_OFF["categories"][1]
        self.assertNotEqual(ps.effective_access(CFG_OFF, comm, None)["@everyone"], "hidden")
        self.assertEqual(ps.effective_access(CFG, comm, None)["@everyone"], "hidden")

    def test_config_cleanup_and_placeholders(self):
        ps.validate(CFG_OFF)
        raw = (HERE.parent / "server.toml").read_text(encoding="utf-8")
        self.assertNotIn(".medusa", raw)
        for token in ("<SITE_URL>", "<PUBLIC_REPO_URL>", "<RELEASES_URL>", "<CHANGELOG_URL>", "<FLUXER_INVITE_URL>"):
            self.assertIn(token, raw)
        welcome = ps.message_text(CFG_OFF, "welcome")
        rules = ps.message_text(CFG_OFF, "rules")
        guides = ps.message_text(CFG_OFF, "guides_index")
        testing = ps.message_text(CFG_OFF, "testing_rule")
        help_line = ps.message_text(CFG_OFF, "help_line")
        rel_guide = ps.message_text(CFG_OFF, "release_guide")
        rel_tmpl = ps.message_text(CFG_OFF, "release_template")
        for token in ("<SITE_URL>", "<RELEASES_URL>", "<FLUXER_INVITE_URL>"):
            self.assertIn(token, welcome)
        self.assertIn(".lbshare", welcome)
        self.assertNotIn("Create Voice Channel", welcome)
        self.assertIn(".lbshare", rules); self.assertIn("<RELEASES_URL>", rules)
        self.assertIn(".lbshare", testing); self.assertIn("<RELEASES_URL>", testing)
        for token in ("<SITE_URL>", "<PUBLIC_REPO_URL>", "<RELEASES_URL>"):
            self.assertIn(token, guides)
        self.assertIn(".lbshare", guides)
        self.assertIn("How scoring works (summary)", guides)
        self.assertIn("Verify your download", guides)
        self.assertIn("<SITE_URL>", help_line); self.assertIn("<PUBLIC_REPO_URL>", help_line)
        self.assertIn("<RELEASES_URL>", rel_guide); self.assertIn("<CHANGELOG_URL>", rel_guide)
        self.assertIn("<RELEASES_URL>", rel_tmpl); self.assertIn("<CHANGELOG_URL>", rel_tmpl)
        self.assertNotIn("#file-hashes", rel_tmpl)
        _, rel = find_chan(CFG_OFF, "releases")
        self.assertEqual(rel["pinned_message"], "release_guide")
        self.assertEqual(CFG_OFF["messages"]["release_template"]["channel"], "release-prep")
        _, prep = find_chan(CFG_OFF, "release-prep")
        self.assertEqual(prep["pinned_message"], "release_template")
        _, voice = find_chan(CFG_OFF, "Create Voice Channel")
        self.assertIn("not built", voice["purpose"])
        targets = ps.post_targets(CFG_OFF)
        keys = {k for _, k, _, _ in targets}
        self.assertIn("release_guide", keys); self.assertIn("release_template", keys)
        self.assertNotIn("hashes_verify", keys)
        rr = ps.reaction_message(CFG_OFF)
        self.assertTrue(rr.startswith(CFG_OFF["reaction_roles"]["intro"]))
        self.assertIn("Your GPU: 🟩 NVIDIA · 🟥 AMD · 🟦 Intel", rr)
        self.assertIn("Your launcher: 🏙️ LarpCity · 🍸 VODKA", rr)
        self.assertIn("support channels appear", rr)

    def test_post_ops_edits_existing_reaction_roles(self):
        chans = [{"id": "cr", "name": "🎭・roles", "type": 0, "parent_id": "c0"}]
        old = {"id": "m-old", "author": {"id": "BOT"}, "content": CFG_OFF["reaction_roles"]["intro"] + "\n\n**Pings**\nold", "pinned": True}
        ops, _ = ps.post_ops(CFG_OFF, chans, "BOT", lambda c: [old] if c == "cr" else [], G)
        labels = [o["label"] for o in ops]
        self.assertIn("EDIT #roles: reaction_roles (text differs)", labels)
        self.assertFalse(any(x.startswith("POST #roles") for x in labels))
        edit = next(o for o in ops if o["label"].startswith("EDIT #roles"))
        self.assertIn(CFG_OFF["reaction_roles"]["note"], edit["body"]["content"])

    def test_role_gated_visibility(self):
        pairs = [("nvidia", "NVIDIA"), ("amd", "AMD"), ("intel", "Intel"), ("larpcity", "LarpCity"), ("vodka", "VODKA")]
        essential = ["welcome", "rules", "roles", "announcements", "releases", "general", "help", "leaderboard", "share-results"]
        for name, role in pairs:
            cat, ch = find_chan(CFG_OFF, name)
            for cfg, gate_on in ((CFG_OFF, False), (CFG, True)):
                acc = ps.effective_access(cfg, cat, ch)
                self.assertEqual(acc["@everyone"], "hidden", name)
                self.assertEqual(acc[role], "members_files", (name, gate_on))
                self.assertEqual(acc["Moderator"], "staff")
                self.assertEqual(acc["Maintainer"], "staff")
                self.assertEqual(acc["Medusa Bot"], "bot")
                if gate_on:
                    self.assertEqual(acc["Member"], "hidden")
                else:
                    self.assertNotIn("Member", acc)
        for name in essential:
            cat, ch = find_chan(CFG_OFF, name)
            self.assertNotEqual(ps.effective_access(CFG_OFF, cat, ch).get("@everyone"), "hidden", name)
        for name in ("welcome", "rules", "roles", "announcements", "releases"):
            cat, ch = find_chan(CFG, name)
            self.assertNotEqual(ps.effective_access(CFG, cat, ch).get("@everyone"), "hidden", name)
        arch = next(c for c in CFG_OFF["categories"] if c["name"] == "Archive")
        a_off = ps.effective_access(CFG_OFF, arch, None)
        self.assertEqual(a_off["@everyone"], "hidden")
        self.assertEqual(a_off["Moderator"], "read_only"); self.assertEqual(a_off["Maintainer"], "read_only")
        self.assertEqual(ps.effective_access(CFG, arch, None)["Member"], "hidden")

    def test_role_gated_sync_overwrites(self):
        roles, chans = live()
        ids_by_name = {r["name"]: r["id"] for r in roles}
        nid, mod, botr = ids_by_name["NVIDIA"], ids_by_name["Moderator"], ids_by_name["Medusa Bot"]
        every = str(ps.mask(["VIEW_CHANNEL", "SEND_MESSAGES", "READ_MESSAGE_HISTORY", "ADD_REACTIONS", "EMBED_LINKS", "ATTACH_FILES"]))
        chans.append({"id": "cs", "name": "🛠️・Support", "type": 4, "parent_id": None,
                      "permission_overwrites": [{"id": G, "type": 0, "allow": every, "deny": "0"},
                                                {"id": mod, "type": 0, "allow": str(ps.mask(["VIEW_CHANNEL"])), "deny": "0"}]})
        chans.append({"id": "cn", "name": "🟩・nvidia", "type": 0, "parent_id": "cs",
                      "permission_overwrites": [{"id": G, "type": 0, "allow": every, "deny": "0"},
                                                {"id": nid, "type": 0, "allow": every, "deny": "0"}]})
        chans.append({"id": "ca", "name": "🗃️・Archive", "type": 4, "parent_id": None,
                      "permission_overwrites": [{"id": G, "type": 0, "allow": str(ps.mask(["VIEW_CHANNEL", "READ_MESSAGE_HISTORY"])), "deny": "0"}]})
        ops = ps.sync_ops(CFG, roles, chans, G)
        ids = {"role:Member": "NEWM"}
        upd = next(o for o in ops if o["label"].startswith("UPDATE channel 🟩・nvidia"))
        ow = {o["id"]: o for o in upd["body"](ids)["permission_overwrites"]}
        self.assertTrue(int(ow[G]["deny"]) & (1 << 10))              # @everyone VIEW denied
        self.assertFalse(int(ow[G]["allow"]) & (1 << 10))
        self.assertTrue(int(ow[nid]["allow"]) & (1 << 10))
        self.assertTrue(int(ow[nid]["allow"]) & (1 << 15))           # attach from members_files
        self.assertFalse(int(ow[nid]["deny"]) & (1 << 10))
        self.assertTrue(int(ow[mod]["allow"]) & (1 << 10))
        self.assertTrue(int(ow[botr]["allow"]) & (1 << 10))
        self.assertTrue(int(ow["NEWM"]["deny"]) & (1 << 10))         # gate-on Member stays denied
        aupd = next(o for o in ops if o["label"].startswith("UPDATE category 🗃️・Archive"))
        aow = {o["id"]: o for o in aupd["body"](ids)["permission_overwrites"]}
        self.assertTrue(int(aow[G]["deny"]) & (1 << 10))
        self.assertEqual(int(aow[mod]["allow"]), ps.mask(["VIEW_CHANNEL", "READ_MESSAGE_HISTORY"]))
        self.assertEqual(int(aow[mod]["deny"]), ps.mask(["SEND_MESSAGES", "ADD_REACTIONS", "ATTACH_FILES"]))
        chans2 = [c for c in chans if c["id"] != "cn"]
        ops2 = ps.sync_ops(CFG, roles, chans2, G)
        create = next(o for o in ops2 if o["label"] == "CREATE channel 🟩・nvidia")
        cow = {o["id"]: o for o in create["body"](ids)["permission_overwrites"]}
        self.assertTrue(int(cow[G]["deny"]) & (1 << 10))
        self.assertTrue(int(cow[nid]["allow"]) & (1 << 10))
        self.assertTrue(int(cow["NEWM"]["deny"]) & (1 << 10))
        # gate off: same role gate, no Member overwrite
        ops_off = ps.sync_ops(CFG_OFF, roles, chans, G)
        upd_off = next(o for o in ops_off if o["label"].startswith("UPDATE channel 🟩・nvidia"))
        ow_off = {o["id"]: o for o in upd_off["body"](ids)["permission_overwrites"]}
        self.assertTrue(int(ow_off[G]["deny"]) & (1 << 10))
        self.assertTrue(int(ow_off[nid]["allow"]) & (1 << 10))
        self.assertNotIn("NEWM", ow_off)

    def test_sync_warns_stale_member_view_allow(self):
        roles, chans = live()
        roles = roles + [{"id": "rMember", "name": "Member", "permissions": "0", "position": 0}]
        every = str(ps.mask(["VIEW_CHANNEL", "SEND_MESSAGES", "READ_MESSAGE_HISTORY", "ADD_REACTIONS", "EMBED_LINKS", "ATTACH_FILES"]))
        view = str(ps.mask(["VIEW_CHANNEL"]))
        chans.append({"id": "cs", "name": "🛠️・Support", "type": 4, "parent_id": None,
                      "permission_overwrites": [{"id": G, "type": 0, "allow": every, "deny": "0"}]})
        chans.append({"id": "cn", "name": "🟩・nvidia", "type": 0, "parent_id": "cs",
                      "permission_overwrites": [{"id": G, "type": 0, "allow": every, "deny": "0"},
                                                {"id": "rMember", "type": 0, "allow": view, "deny": "0"}]})
        class A:
            def req(self, *a, **k): raise AssertionError("must not call")
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            self.assertEqual(ps.run_sync(CFG_OFF, A(), roles, chans, G, False, False), 0)
        out = buf.getvalue()
        self.assertIn("warning: live role-gated channel 🟩・nvidia has a stale Member VIEW allow overwrite", out)
        self.assertIn("dry-run", out)
        deny_chans = copy.deepcopy(chans)
        deny_ow = next(o for o in deny_chans[-1]["permission_overwrites"] if o["id"] == "rMember")
        deny_ow["allow"], deny_ow["deny"] = "0", view
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            ps.run_sync(CFG_OFF, A(), roles, deny_chans, G, False, False)
        self.assertNotIn("stale Member VIEW allow", buf.getvalue())
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            ps.run_sync(CFG, A(), roles, chans, G, False, False)
        self.assertNotIn("stale Member VIEW allow", buf.getvalue())

    def test_post_ops_release_pins(self):
        chans = [{"id": "c-rel", "name": "🚀・releases", "type": 5, "parent_id": "c0"},
                 {"id": "c-prep", "name": "🧰・release-prep", "type": 0, "parent_id": "c0"}]
        ops, notes = ps.post_ops(CFG_OFF, chans, "BOT", lambda c: [], G)
        labels = [o["label"] for o in ops]
        self.assertIn("POST #releases: release_guide + pin", labels)
        self.assertIn("POST #release-prep: release_template + pin", labels)
        self.assertFalse(any("file-hashes" in x or "hashes_verify" in x for x in labels))
        self.assertTrue(any("not on the server yet" in n for n in notes))

    def test_role_gate_validation_and_plan(self):
        cfg = copy.deepcopy(CFG_OFF)
        _, ch = find_chan(cfg, "nvidia")
        ch["role_gate"] = "NoSuchRole"
        with self.assertRaises(SystemExit):
            ps.validate(cfg)
        cfg2 = copy.deepcopy(CFG_OFF)
        _, ch2 = find_chan(cfg2, "nvidia")
        ch2["role_gate"] = "@everyone"
        with self.assertRaises(SystemExit):
            ps.validate(cfg2)
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            ps.cmd_plan(CFG_OFF)
        out = buf.getvalue()
        self.assertIn("Role-gated visibility", out)
        self.assertIn("#nvidia: NVIDIA", out)
        self.assertIn("[Archive]: Moderator, Maintainer", out)
        self.assertIn("Link placeholders to fill at migration:", out)
        self.assertIn("<SITE_URL>", out)
        class A:
            def req(self, *a, **k): raise AssertionError("must not call")
        roles, chans = live()
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            self.assertEqual(ps.run_sync(CFG, A(), roles, chans, G, False, False), 0)
        self.assertIn("dry-run", buf.getvalue())

    def test_post_ops(self):
        roles, chans = live()
        chans += [{"id": "cw", "name": "👋・welcome", "type": 0, "parent_id": "c0"},
                  {"id": "cg", "name": "📚・guides", "type": 0, "parent_id": "c0"},
                  {"id": "cr", "name": "🎭・roles", "type": 0, "parent_id": "c0"}]
        rules_txt = ps.message_text(CFG, "rules")
        guides_txt = ps.message_text(CFG, "guides_index")
        self.assertIn("How scoring works", guides_txt)                 # how_scoring folded into #guides
        msgs = {"c1": [{"id": "m1", "author": {"id": "BOT"}, "content": rules_txt, "pinned": True}],
                "cg": [{"id": "m2", "author": {"id": "BOT"}, "content": guides_txt.replace("Getting started", "Old"), "pinned": True},
                       {"id": "m9", "author": {"id": "HUMAN"}, "content": guides_txt}],
                "cw": [{"id": "m3", "author": {"id": "HUMAN"}, "content": ps.message_text(CFG, "welcome")}]}
        ops, notes = ps.post_ops(CFG, chans, "BOT", lambda c: msgs.get(c, []), G)
        labels = [o["label"] for o in ops]
        self.assertFalse(any("#rules" in l for l in labels))           # identical -> untouched
        self.assertIn("EDIT #guides: guides_index (text differs)", labels)
        edit = next(o for o in ops if o["label"].startswith("EDIT #guides"))
        self.assertEqual((edit["method"], edit["path"]), ("PATCH", "/channels/cg/messages/m2"))
        self.assertIn("POST #welcome: welcome + pin", labels)          # human's copy is not ours: post our own
        self.assertIn("POST #roles: reaction_roles + pin", labels)
        self.assertTrue(any("not on the server yet" in n for n in notes))   # channels missing from live are skipped
        self.assertTrue(all(o["method"] in ("POST", "PATCH", "PUT") for o in ops))
        pin = next(o for o in ops if o["method"] == "PUT" and "welcome" in o["label"])
        self.assertEqual(pin["path"]({"msg:welcome": "NEW"}), "/channels/cw/pins/NEW")

    def test_post_execute_needs_name(self):
        roles, chans = live()
        class A:
            def req(self, *a, **k): raise AssertionError("must not call")
        import builtins
        old = builtins.input; builtins.input = lambda *_: "wrong"
        try:
            with self.assertRaises(SystemExit) as e:
                quiet(ps.run_post, filled(CFG), A(), chans, "BOT", lambda c: [], G, False, True)
            self.assertIn("did not match", str(e.exception))
        finally:
            builtins.input = old
        self.assertEqual(ps.run_post(CFG, A(), chans, "BOT", lambda c: [], G, False, False), 0)   # dry-run: no calls

    def test_execute_needs_name(self):
        roles, chans = live()
        class A:
            def req(self, *a, **k): raise AssertionError("must not call")
        import builtins
        old = builtins.input; builtins.input = lambda *_: "wrong"
        try:
            with self.assertRaises(SystemExit):
                ps.run_sync(CFG, A(), roles, chans, G, False, True)
        finally:
            builtins.input = old
        self.assertEqual(ps.run_sync(CFG, A(), roles, chans, G, False, False), 0)


class FakeRest:
    def __init__(self):
        self.calls = []
        self.msgs = {}
    def request(self, m, path, body=None):
        self.calls.append((m, path, body))
        if path.endswith("/roles") and m == "GET":
            return [{"id": "R" + r["name"], "name": r["name"]} for r in CFG["roles"]]
        if path.endswith("/channels") and m == "GET":
            return [{"id": "ch-" + c["name"], "name": c["name"], "parent_id": "cat"} for k in CFG["categories"] for c in k["channels"]]
        if "/messages?limit" in path:
            cid = path.split("/")[2]
            return self.msgs.get(cid, [])
        if m == "POST" and path.endswith("/channels"):
            return {"id": "T" + str(len(self.calls))}
        return {}


def run(c):
    return asyncio.run(c)


def make_bot(tmp=None):
    rest = FakeRest()
    async def nosleep(_): pass
    rest.msgs["ch-rules"] = [{"id": "M1", "content": CFG["messages"]["rules"]["text"].strip()}]
    rest.msgs["ch-roles"] = [{"id": "M2", "content": CFG["reaction_roles"]["intro"]}]
    rest.msgs["ch-open-a-ticket"] = [{"id": "M3", "content": CFG["messages"]["ticket"]["text"].strip()}]
    t = [1000.0]
    bot = mb.Medusa(CFG, G, rest, sleep=nosleep, state_file=tmp, now=lambda: t[0])
    bot.clock = t
    run(bot.on_dispatch("READY", {"user": {"id": "BOT"}}))
    run(bot.on_dispatch("GUILD_CREATE", {"id": G, "member_count": 10}))
    return bot, rest


class BotTests(unittest.TestCase):
    def test_roles_gate_and_counter(self):
        bot, rest = make_bot()
        r = lambda t, mid, emoji, uid="U1": run(bot.on_dispatch(t, {"guild_id": G, "message_id": mid, "user_id": uid, "channel_id": "x", "emoji": {"name": emoji}}))
        r("MESSAGE_REACTION_ADD", "M1", "✅")
        self.assertIn(("PUT", f"/guilds/{G}/members/U1/roles/RMember", None), rest.calls)
        r("MESSAGE_REACTION_ADD", "M2", "🏙️")
        self.assertIn(("PUT", f"/guilds/{G}/members/U1/roles/RLarpCity", None), rest.calls)
        r("MESSAGE_REACTION_REMOVE", "M2", "🏙️")
        self.assertIn(("DELETE", f"/guilds/{G}/members/U1/roles/RLarpCity", None), rest.calls)
        n = len(rest.calls); r("MESSAGE_REACTION_ADD", "M2", "🏙️", uid="BOT"); self.assertEqual(n, len(rest.calls))
        run(bot.on_dispatch("GUILD_MEMBER_ADD", {"guild_id": G, "user": {"id": "U9"}}))
        run(bot.stats_tick())
        self.assertEqual([c for c in rest.calls if c[0] == "PATCH"][-1][2], {"name": "📈・Results: 0"})   # within 10 min of setup
        bot.clock[0] += mb.COUNTER_MIN_GAP
        run(bot.stats_tick())
        p = [c for c in rest.calls if c[0] == "PATCH"]
        self.assertEqual(p[-1][2], {"name": "👥・Members: 11"})
        run(bot.stats_tick()); self.assertEqual(len([c for c in rest.calls if c[0] == "PATCH"]), len(p))

    def test_gate_off_does_not_grant(self):
        rest = FakeRest()
        async def nosleep(_): pass
        rest.msgs["ch-rules"] = [{"id": "M1", "content": CFG_OFF["messages"]["rules"]["text"].strip()}]
        bot = mb.Medusa(CFG_OFF, G, rest, sleep=nosleep)
        run(bot.on_dispatch("READY", {"user": {"id": "BOT"}}))
        run(bot.on_dispatch("GUILD_CREATE", {"id": G, "member_count": 10}))
        run(bot.on_dispatch("MESSAGE_REACTION_ADD", {"guild_id": G, "message_id": "M1", "user_id": "U1", "channel_id": "x", "emoji": {"name": "✅"}}))
        self.assertFalse(any("RMember" in c[1] for c in rest.calls))

    def test_tickets(self):
        bot, rest = make_bot()
        ev = lambda: run(bot.on_dispatch("MESSAGE_REACTION_ADD", {"guild_id": G, "message_id": "M3", "user_id": "U5", "channel_id": "ch-open-a-ticket", "emoji": {"name": "🎫"}}))
        ev()
        creates = [c for c in rest.calls if c[0] == "POST" and c[1] == f"/guilds/{G}/channels"]
        self.assertEqual(len(creates), 1)
        ow = {o["id"]: o for o in creates[0][2]["permission_overwrites"]}
        self.assertEqual(int(ow[G]["deny"]) & (1 << 10), 1 << 10)       # hidden from @everyone
        self.assertIn("U5", ow); self.assertIn("RModerator", ow); self.assertIn("RHelper", ow); self.assertIn("ROwner", ow)
        self.assertNotIn("RTester", ow)
        ev(); bot.clock[0] += 1000; ev()                                   # duplicate + after cooldown: still one open ticket
        self.assertIn(("POST", "/users/@me/channels", {"recipient_id": "U5"}), rest.calls)   # duplicate notice goes by DM
        self.assertEqual(len([c for c in rest.calls if c[0] == "POST" and c[1] == f"/guilds/{G}/channels"]), 1)
        tid = next(iter(bot.tickets))
        run(bot.on_dispatch("MESSAGE_CREATE", {"guild_id": G, "channel_id": tid, "content": "!close", "author": {"id": "U7"}, "member": {"roles": []}}))
        self.assertFalse(bot.tickets[tid]["closed_at"])                    # stranger cannot close
        run(bot.on_dispatch("MESSAGE_CREATE", {"guild_id": G, "channel_id": tid, "content": "!close", "author": {"id": "U5"}}))
        self.assertTrue(bot.tickets[tid]["closed_at"])
        run(bot.ticket_sweep()); self.assertIn(tid, bot.tickets)
        bot.clock[0] += 24 * 3600 + 1
        run(bot.ticket_sweep())
        self.assertNotIn(tid, bot.tickets); self.assertIn(("DELETE", f"/channels/{tid}", None), rest.calls)
        self.assertTrue(any(c[0] == "POST" and "ch-mod-log" in c[1] for c in rest.calls))  # logged to #mod-log
        run(bot.on_dispatch("MESSAGE_CREATE", {"guild_id": G, "channel_id": "g", "content": "!ticket", "author": {"id": "U5"}}))
        self.assertEqual(len(bot.tickets), 1)                              # !ticket works after earlier ticket closed


class FakeWs:
    def __init__(self, script): self.script, self.sent, self.closed = script, [], False
    async def send(self, m): self.sent.append(json.loads(m))
    async def recv(self):
        if not self.script: raise mb.GatewayClosed(1006)
        x = self.script.pop(0)
        if isinstance(x, Exception): raise x
        return json.dumps(x)
    async def close(self, code=1000): self.closed = True


class GatewayTests(unittest.TestCase):
    def test_identify_resume_fatal(self):
        got = []
        async def on(t, d): got.append(t)
        w1 = FakeWs([{"op": 10, "d": {"heartbeat_interval": 100000}}, {"op": 0, "t": "READY", "s": 1, "d": {"session_id": "S"}},
                     {"op": 0, "t": "X", "s": 2, "d": {}}])
        w2 = FakeWs([{"op": 10, "d": {"heartbeat_interval": 100000}}, {"op": 0, "t": "RESUMED", "s": 3, "d": {}}, mb.GatewayClosed(4004)])
        socks = [w1, w2]
        async def connect(url): return socks.pop(0)
        async def nosleep(_): pass
        gw = mb.Gateway("ws://x", "SECRET", on, connect, sleep=nosleep)
        code = run(gw.run())
        self.assertEqual(code, 4004)
        self.assertEqual(w1.sent[0]["op"], 2); self.assertEqual(w1.sent[0]["d"]["token"], "SECRET")
        self.assertEqual(w2.sent[0], {"op": 6, "d": {"token": "SECRET", "session_id": "S", "seq": 2}})
        self.assertEqual(got, ["READY", "X", "RESUMED"])

    def test_invalid_session_reidentifies(self):
        async def on(t, d): pass
        w = FakeWs([{"op": 10, "d": {"heartbeat_interval": 100000}}, {"op": 9, "d": False}])
        async def connect(url): return w
        async def nosleep(_): pass
        gw = mb.Gateway("ws://x", "T", on, connect, sleep=nosleep, max_sessions=1)
        run(gw.run())
        self.assertEqual([m["op"] for m in w.sent], [2, 2])

    def test_token_redaction(self):
        import logging
        rec = logging.LogRecord("x", 20, "", 0, "tok SECRET here", (), None)
        mb.Redact("SECRET").filter(rec)
        self.assertNotIn("SECRET", rec.getMessage())


class FakeApi:
    """Records calls; POST returns a new id. Never touches the network."""
    def __init__(self):
        self.calls = []

    def req(self, method, path, body=None, read_only=False):
        self.calls.append((method, path, body))
        return {"id": f"NEW{len(self.calls)}"} if method == "POST" else {}


class NoApi:
    def req(self, *a, **k):
        raise AssertionError("must not call the API")


def post_chans():
    return [{"id": "cr", "name": "📜・rules", "type": 0, "parent_id": "c0"},
            {"id": "cw", "name": "👋・welcome", "type": 0, "parent_id": "c0"},
            {"id": "cg", "name": "📚・guides", "type": 0, "parent_id": "c0"}]


class PlaceholderGuardTests(unittest.TestCase):
    """Finding 2: no message with an unfilled link placeholder is ever posted or edited."""

    def setUp(self):
        import builtins
        self.builtins, self.old_input = builtins, builtins.input
        builtins.input = lambda *_: (_ for _ in ()).throw(AssertionError("must refuse before asking for the name"))
        self.addCleanup(setattr, builtins, "input", self.old_input)

    def test_placeholders_found(self):
        self.assertEqual(ps.placeholders("a <SITE_URL>/x <SITE_URL> <RELEASES_URL> <@123> <#4> <hash from the post>"),
                         ["<SITE_URL>", "<RELEASES_URL>"])
        rows = {(c, k): f for c, k, f in ps.message_placeholders(CFG_OFF)}
        self.assertEqual(rows[("welcome", "welcome")], ["<SITE_URL>", "<RELEASES_URL>", "<FLUXER_INVITE_URL>"])
        self.assertNotIn(("roles", "reaction_roles"), rows)
        self.assertEqual(ps.message_placeholders(filled(CFG_OFF)), [])

    def test_post_dry_run_lists_and_execute_refuses(self):
        rc, out = quiet(ps.run_post, CFG_OFF, NoApi(), post_chans(), "BOT", lambda c: [], G, False, False)
        self.assertEqual(rc, 0)
        self.assertIn("REFUSED: unfilled link placeholders", out)
        self.assertIn("POST #welcome: welcome + pin: <SITE_URL>, <RELEASES_URL>, <FLUXER_INVITE_URL>", out)
        self.assertIn("POST #rules: rules + pin: <RELEASES_URL>", out)
        self.assertIn("--execute will refuse", out)
        api = FakeApi()
        with self.assertRaises(SystemExit) as e:
            quiet(ps.run_post, CFG_OFF, api, post_chans(), "BOT", lambda c: [], G, False, True)
        self.assertIn("nothing was posted", str(e.exception))
        self.assertEqual(api.calls, [])
        old = {"id": "m1", "author": {"id": "BOT"}, "content": ps.message_text(filled(CFG_OFF), "rules"), "pinned": True}
        with self.assertRaises(SystemExit):                                   # an edit back to placeholders is refused too
            quiet(ps.run_post, CFG_OFF, api, post_chans(), "BOT", lambda c: [old] if c == "cr" else [], G, False, True)
        self.assertEqual(api.calls, [])

    def test_filled_config_posts(self):
        self.builtins.input = lambda *_: "Medusa Bench"
        api = FakeApi()
        old_sleep = ps.time.sleep; ps.time.sleep = lambda s: None
        try:
            rc, out = quiet(ps.run_post, filled(CFG_OFF), api, post_chans(), "BOT", lambda c: [], G, False, True)
        finally:
            ps.time.sleep = old_sleep
        self.assertEqual(rc, 0)
        self.assertNotIn("REFUSED", out)
        posted = [b["content"] for m, p, b in api.calls if m == "POST"]
        self.assertEqual(len(posted), 3)
        self.assertFalse(any(ps.placeholders(t) for t in posted))

    def test_apply_refuses_before_any_call(self):
        import argparse
        import os
        args = argparse.Namespace(execute=True, online=False, instance="chat.test", guild_id="1", plain_channel_names=False)
        old_disc, old_env = ps.discover_base, os.environ.get("FLUXER_BOT_TOKEN")
        ps.discover_base = lambda *_: (_ for _ in ()).throw(AssertionError("no network"))
        os.environ["FLUXER_BOT_TOKEN"] = "test-not-a-token"
        try:
            with self.assertRaises(SystemExit) as e:
                quiet(ps.cmd_apply, CFG_OFF, args)
            self.assertIn("refused", str(e.exception))
            args.execute = False
            rc, out = quiet(ps.cmd_apply, CFG_OFF, args)                     # offline dry-run: listed, then the plan
            self.assertEqual(rc, 0)
            self.assertIn("#welcome (welcome): <SITE_URL>", out)
            self.assertNotIn("<RELEASES_URL>", "".join(l for l in out.splitlines() if '"topic"' in l))
        finally:
            ps.discover_base = old_disc
            if old_env is None:
                os.environ.pop("FLUXER_BOT_TOKEN", None)
            else:
                os.environ["FLUXER_BOT_TOKEN"] = old_env

    def test_create_body_leaves_out_placeholder_topic(self):
        _, rules = find_chan(CFG_OFF, "rules")
        self.assertNotIn("topic", ps.channel_create_body(CFG_OFF, rules, 0, "rules", "p", []))
        cfg = filled(CFG_OFF)
        _, rules2 = find_chan(cfg, "rules")
        self.assertIn("https://git.example/mb/releases", ps.channel_create_body(cfg, rules2, 0, "rules", "p", [])["topic"])


class PostMatchTests(unittest.TestCase):
    """Finding 3: own messages are matched by a stored id first, then by first line; the dry-run says post new vs edit."""

    def setUp(self):
        import builtins
        import tempfile
        self.cfg = filled(CFG_OFF)
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.state = Path(self.tmp.name) / "posted_messages.json"
        old_input, old_sleep = builtins.input, ps.time.sleep
        builtins.input, ps.time.sleep = (lambda *_: "Medusa Bench"), (lambda s: None)
        self.addCleanup(setattr, builtins, "input", old_input)
        self.addCleanup(setattr, ps.time, "sleep", old_sleep)

    def test_review_lines(self):
        rules = {"id": "m1", "author": {"id": "BOT"}, "content": ps.message_text(self.cfg, "rules"), "pinned": True}
        guides = {"id": "m2", "author": {"id": "BOT"}, "content": ps.message_text(self.cfg, "guides_index") + " old", "pinned": True}
        other = {"id": "m3", "author": {"id": "BOT"}, "content": "**Welcome!** older wording"}
        msgs = {"cr": [rules], "cg": [guides], "cw": [other]}
        _, out = quiet(ps.run_post, self.cfg, NoApi(), post_chans(), "BOT", lambda c: msgs.get(c, []), G, False, False)
        self.assertIn("#rules (rules): in step (message m1, matched by first line)", out)
        self.assertIn("#guides (guides_index): would edit message m2 (matched by first line)", out)
        self.assertIn("#welcome (welcome): would post new + pin (the bot already has 1 other message(s) in this channel", out)

    def test_stored_id_prevents_duplicate_after_first_line_change(self):
        api = FakeApi()
        rc, _ = quiet(ps.run_post, self.cfg, api, post_chans(), "BOT", lambda c: [], G, False, True, state_path=self.state)
        self.assertEqual(rc, 0)
        saved = json.loads(self.state.read_text(encoding="utf-8"))["messages"]
        self.assertEqual(set(saved), {"rules", "welcome", "guides_index"})
        wid = saved["welcome"]["message_id"]
        self.assertTrue(wid.startswith("NEW"))
        # someone edits the first line of server.toml's welcome text, live message is the old text
        cfg2 = copy.deepcopy(self.cfg)
        cfg2["messages"]["welcome"]["text"] = "**Welcome to the Medusa Bench server.**\n\nNew wording."
        live_msgs = {"cw": [{"id": wid, "author": {"id": "BOT"}, "content": ps.message_text(self.cfg, "welcome"), "pinned": True}],
                     "cr": [{"id": saved["rules"]["message_id"], "author": {"id": "BOT"}, "content": ps.message_text(self.cfg, "rules"), "pinned": True}],
                     "cg": [{"id": saved["guides_index"]["message_id"], "author": {"id": "BOT"}, "content": ps.message_text(self.cfg, "guides_index"), "pinned": True}]}
        _, out = quiet(ps.run_post, cfg2, NoApi(), post_chans(), "BOT", lambda c: live_msgs.get(c, []), G, False, False, state_path=self.state)
        self.assertIn(f"#welcome (welcome): would edit message {wid} (matched by stored id)", out)
        self.assertNotIn("POST #welcome", out)
        # without the state file the old first-line match would post a second copy
        _, out = quiet(ps.run_post, cfg2, NoApi(), post_chans(), "BOT", lambda c: live_msgs.get(c, []), G, False, False)
        self.assertIn("#welcome (welcome): would post new", out)

    def test_stored_id_beyond_last_100_messages(self):
        self.state.write_text(json.dumps({"messages": {"rules": {"channel_id": "cr", "message_id": "old1"}}}), encoding="utf-8")
        cfg2 = copy.deepcopy(self.cfg)
        cfg2["messages"]["rules"]["text"] = "**Server rules**\n\n1. Be kind."
        one = lambda c, m: {"id": m, "author": {"id": "BOT"}, "content": "**Rules**\nold", "pinned": True} if (c, m) == ("cr", "old1") else None
        ops, notes = ps.post_ops(cfg2, post_chans(), "BOT", lambda c: [], G, known=ps.load_post_state(self.state), fetch_one=one)
        self.assertIn(("PATCH", "/channels/cr/messages/old1"), [(o["method"], o["path"]) for o in ops])
        self.assertIn("  #rules (rules): would edit message old1 (matched by stored id)", notes)
        self.assertEqual(ps.load_post_state(Path(self.tmp.name) / "missing.json"), {})


if __name__ == "__main__":
    unittest.main()
