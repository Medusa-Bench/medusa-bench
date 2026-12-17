#!/usr/bin/env python3
"""Medusa Bench community server: plan and apply (Fluxer bot API).

  python plan_server.py [plan] [--config server.toml]        print the plan (default, offline)
  python plan_server.py apply --dry-run  [--online]          print the API calls apply would make
  python plan_server.py apply --execute                      do it (asks you to type the server name)
  python plan_server.py sync [--dry-run|--execute]           diff live server vs server.toml (removes only `remove = true` items)
  python plan_server.py sync --post [--dry-run|--execute]    post missing messages / edit the bot's own messages that differ
                                                             (ids remembered in bot/posted_messages.json, see --post-state)

Messages that still contain a link placeholder such as <SITE_URL> are refused: the dry-run lists them and
--execute stops before sending anything. Channel topics with a placeholder are left unchanged (noted in the plan).

Apply needs: env FLUXER_BOT_TOKEN (set by you; never printed or stored), the
instance host (--instance or env FLUXER_INSTANCE, e.g. fluxer.com) and the guild id
(--guild-id or env FLUXER_GUILD_ID). Idempotent: creates what is missing (matched by
name), never edits or deletes existing things. Messages, pins, reactions and forum
guidelines are only written into channels created in this same run.

API shape taken from docs.fluxer.com (HTTP API: authentication, guild-channels, permissions,
forums, messages, webhooks). Not yet verified against a live server.
"""
import argparse
import json
import os
import re
import sys
import time

if sys.version_info < (3, 11):
    raise SystemExit("Medusa Bench community tools need Python 3.11 or newer (they use tomllib).")
import tomllib  # noqa: E402
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

PERM_BITS = {
    "CREATE_INSTANT_INVITE": 0, "KICK_MEMBERS": 1, "BAN_MEMBERS": 2, "ADMINISTRATOR": 3,
    "MANAGE_CHANNELS": 4, "MANAGE_GUILD": 5, "ADD_REACTIONS": 6, "VIEW_AUDIT_LOG": 7,
    "PRIORITY_SPEAKER": 8, "STREAM": 9, "VIEW_CHANNEL": 10, "SEND_MESSAGES": 11,
    "SEND_TTS_MESSAGES": 12, "MANAGE_MESSAGES": 13, "EMBED_LINKS": 14, "ATTACH_FILES": 15,
    "READ_MESSAGE_HISTORY": 16, "MENTION_EVERYONE": 17, "USE_EXTERNAL_EMOJIS": 18,
    "CONNECT": 20, "SPEAK": 21, "MUTE_MEMBERS": 22, "DEAFEN_MEMBERS": 23, "MOVE_MEMBERS": 24,
    "USE_VAD": 25, "CHANGE_NICKNAME": 26, "MANAGE_NICKNAMES": 27, "MANAGE_ROLES": 28,
    "MANAGE_WEBHOOKS": 29, "MANAGE_EXPRESSIONS": 30, "USE_EXTERNAL_STICKERS": 37,
    "MODERATE_MEMBERS": 40, "CREATE_EXPRESSIONS": 43, "PIN_MESSAGES": 51, "BYPASS_SLOWMODE": 52,
}
PLACEHOLDERS = ("<SITE_URL>", "<PUBLIC_REPO_URL>", "<RELEASES_URL>", "<CHANGELOG_URL>", "<FLUXER_INVITE_URL>")
PLACEHOLDER_RE = re.compile(r"<[A-Z][A-Z0-9_]+>")   # the five above, and any later `<UPPER_CASE>` link placeholder
CHANNEL_TYPES = {"text": 0, "voice": 2, "category": 4, "announcement": 5, "forum": 15, "media": 16}
MATRIX_COLS = [("V", "VIEW_CHANNEL"), ("S", "SEND_MESSAGES"), ("A", "ATTACH_FILES"),
               ("R", "ADD_REACTIONS"), ("M", "MANAGE_MESSAGES")]


def placeholders(text):
    """Unfilled link placeholders in a text (e.g. ['<SITE_URL>']), in order, without repeats."""
    return list(dict.fromkeys(PLACEHOLDER_RE.findall(text or "")))


def message_placeholders(cfg):
    """[(channel, message key, [placeholders])] for every configured message that still has an unfilled placeholder."""
    out = []
    for chname, key, text, _ in post_targets(cfg):
        found = placeholders(text)
        if found:
            out.append((chname, key, found))
    return out


def mask(names):
    m = 0
    for n in names:
        if n not in PERM_BITS:
            raise SystemExit(f"unknown permission name in server.toml: {n}")
        m |= 1 << PERM_BITS[n]
    return m


def color_int(c):
    return int(c.lstrip("#"), 16) if c else 0


def load(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def disp(cfg, item, force_plain=False):
    """Display name: emoji + '・' + name when enabled."""
    emoji = item.get("emoji")
    if emoji and cfg["server"].get("channel_emoji_prefix") and not force_plain:
        return f"{emoji}・{item['name']}"
    return item["name"]


def gate_on(cfg):
    """Master switch: [rules_gate] rules_gate = true. Default OFF."""
    return bool((cfg.get("rules_gate") or {}).get("rules_gate", False))


def gate_role(cfg):
    return cfg["server"].get("gate_role") if gate_on(cfg) else None


def role_gates(cat, ch=None):
    """Role names that see a role-gated category/channel (channel setting overrides category)."""
    raw = cat.get("role_gate") if ch is None else ch.get("role_gate", cat.get("role_gate"))
    if not raw:
        return []
    if isinstance(raw, str):
        return [raw]
    if isinstance(raw, (list, tuple)):
        if not all(isinstance(x, str) for x in raw):
            raise SystemExit(f"role_gate must be a role name or a list of names: {raw!r}")
        return list(raw)
    raise SystemExit(f"role_gate must be a role name or a list of names: {raw!r}")


def effective_access(cfg, cat, ch):
    """role -> profile name for a channel (category preset, channel preset, channel access, role_gate, rules gate)."""
    access = dict(cfg["presets"][cat["preset"]])
    if ch is not None:
        if ch.get("preset"):
            access = dict(cfg["presets"][ch["preset"]])
        access.update(ch.get("access", {}))
    gates = role_gates(cat, ch)
    for g in gates:
        if g not in access:                 # matching role gets what @everyone would have had
            access[g] = access.get("@everyone", "hidden")
    if gates:
        access["@everyone"] = "hidden"
    gate = gate_role(cfg)
    if gate and not cat.get("public") and "@everyone" in access and gate not in access:
        access[gate] = access["@everyone"]   # members get what @everyone would have had
        access["@everyone"] = "hidden"
    return access


def overwrite_for(cfg, profile_name):
    p = cfg["profiles"][profile_name]
    return mask(p.get("allow", [])), mask(p.get("deny", []))


def message_text(cfg, key):
    """Configured message text; `fold = [keys]` appends other messages' text."""
    m = cfg["messages"][key]
    return "\n\n".join([m["text"].strip()] + [cfg["messages"][k]["text"].strip() for k in m.get("fold", [])])


def template_text(cfg, key):
    return cfg["messages"][key]["template"].strip()


def active(items):
    """Entries not marked `remove = true`."""
    return [i for i in items if not i.get("remove")]


def validate(cfg):
    role_names = {r["name"] for r in cfg["roles"]}
    gate = cfg["server"].get("gate_role")
    if gate and gate not in role_names:
        raise SystemExit(f"server.gate_role {gate} is not a role")
    rg = cfg.get("rules_gate")
    if rg and rg["role"] not in role_names:
        raise SystemExit(f"rules_gate.role {rg['role']} is not a role")
    for r in cfg["roles"]:
        mask(r.get("permissions", []))
        if r.get("remove") and r["name"] in ("@everyone", "Owner", cfg["server"].get("gate_role")):
            raise SystemExit(f"role {r['name']} cannot be marked remove = true")
    for name, p in cfg["profiles"].items():
        mask(p.get("allow", [])); mask(p.get("deny", []))
    for pname, row in cfg["presets"].items():
        for role, prof in row.items():
            if role not in role_names or prof not in cfg["profiles"]:
                raise SystemExit(f"preset {pname}: bad role/profile {role}/{prof}")
    chans = set()
    for cat in cfg["categories"]:
        if cat["preset"] not in cfg["presets"]:
            raise SystemExit(f"category {cat['name']}: unknown preset")
        for g in role_gates(cat, None):
            if g not in role_names or g == "@everyone":
                raise SystemExit(f"category {cat['name']}: role_gate {g} is not a role")
        for ch in cat["channels"]:
            chans.add(ch["name"])
            if ch["type"] not in CHANNEL_TYPES:
                raise SystemExit(f"channel {ch['name']}: bad type")
            for g in role_gates(cat, ch):
                if g not in role_names or g == "@everyone":
                    raise SystemExit(f"channel {ch['name']}: role_gate {g} is not a role")
            if not ch.get("remove") and ch.get("pinned_message") and ch["pinned_message"] not in cfg["messages"]:
                raise SystemExit(f"channel {ch['name']}: pinned_message {ch['pinned_message']} is not a message")
            for role, prof in effective_access(cfg, cat, ch).items():
                if role not in role_names or prof not in cfg["profiles"]:
                    raise SystemExit(f"channel {ch['name']}: bad access {role}/{prof}")
    for grp in cfg["reaction_roles"]["groups"]:
        for e in grp["entries"]:
            if e["role"] not in role_names:
                raise SystemExit(f"reaction role {e['role']} is not a role")
    tk = cfg.get("tickets")
    if tk:
        for r in tk["staff_roles"]:
            if r not in role_names:
                raise SystemExit(f"tickets.staff_roles: {r} is not a role")
        for c in (tk["channel"], tk["log_channel"]):
            if c not in chans:
                raise SystemExit(f"tickets: unknown channel {c}")
    for k, m in cfg["messages"].items():
        if "channel" in m and m["channel"] not in chans:
            raise SystemExit(f"message {k}: unknown channel {m['channel']}")
        for f in m.get("fold", []):
            if f not in cfg["messages"]:
                raise SystemExit(f"message {k}: fold {f} is not a message")


def overwrite_pairs(cfg, cat, ch):
    """[(role name, allow, deny)] for a category (ch=None) or channel."""
    return [(role, *overwrite_for(cfg, prof)) for role, prof in effective_access(cfg, cat, ch).items()
            if not next((r for r in cfg["roles"] if r["name"] == role), {}).get("remove")]


def desired_topic(cfg, ch):
    if ch["type"] in ("forum", "media"):
        return (template_text(cfg, ch["guidelines_template"]) if ch.get("guidelines_template") else ch.get("purpose", ""))[:4096]
    if ch["type"] != "voice":
        return ch.get("purpose", "")[:1024]
    return None


def topic_note(cfg, ch, nm):
    """Printed note when a channel topic is not written because it still has a link placeholder."""
    found = placeholders(desired_topic(cfg, ch) or "")
    if found:
        print(f"  note: topic of {nm} not written: it still has {', '.join(found)} (fill the link in server.toml)")
    return bool(found)


def channel_create_body(cfg, ch, kind, name, parent_id, overwrites):
    body = {"type": kind, "name": name, "parent_id": parent_id, "permission_overwrites": overwrites}
    topic = desired_topic(cfg, ch)
    if topic is not None and not placeholders(topic):   # a topic with an unfilled link is left out (see topic_note)
        body["topic"] = topic
    if ch["type"] in ("forum", "media"):
        body["default_sort_order"] = 0
        if ch.get("tags"):
            mod = set(ch.get("moderated_tags", []))
            body["available_tags"] = [{"name": t[:50], "moderated": t in mod} for t in ch["tags"][:20]]
    if ch.get("slowmode_seconds"):
        body["rate_limit_per_user"] = ch["slowmode_seconds"]
    return body


def reaction_message(cfg):
    rr = cfg["reaction_roles"]
    lines = [rr["intro"]]
    if rr.get("note"):
        lines += ["", rr["note"]]
    lines.append("")
    for g in rr["groups"]:
        parts = []
        for e in g["entries"]:
            label = e["role"]
            blurb = (e.get("blurb") or "").strip()
            if blurb and blurb.lower() != e["role"].strip().lower():
                label += f" ({blurb})"
            parts.append(f"{e['emoji']} {label}")
        lines.append(f"{g['title']}: " + " · ".join(parts))
    return "\n".join(lines).strip()


# ------------------------------------------------------------------ plan
def cmd_plan(cfg):
    srv = cfg["server"]
    print(f"Server: {srv['name']}\n  {srv['description']}")
    for k in ("verification_level", "content_filter", "default_notifications", "mfa_for_staff", "nickname_convention"):
        if k in srv:
            print(f"  {k}: {srv[k]}")
    print("\nRoles (highest first):")
    for r in cfg["roles"]:
        flags = [f for f in ("hoist", "mentionable", "self_assignable", "remove") if r.get(f)]
        print(f"  {r['name']} {r.get('color', '')}" + (f" [{', '.join(flags)}]" if flags else ""))
        print(f"    permissions: {', '.join(r.get('permissions', [])) or '(none)'}  mask={mask(r.get('permissions', []))}")
        if r.get("note"):
            print(f"    note: {r['note']}")
    print("\nStructure:")
    n_ch = 0
    for cat in cfg["categories"]:
        cgates = role_gates(cat, None)
        print(f"[{disp(cfg, cat)}]  preset={cat['preset']}" + (f"  role_gate={','.join(cgates)}" if cgates else ""))
        for ch in cat["channels"]:
            n_ch += 1
            bits = [ch["type"]] + (["REMOVE"] if ch.get("remove") else [])
            if ch.get("slowmode_seconds"):
                bits.append(f"slowmode {ch['slowmode_seconds']}s")
            if ch.get("webhook"):
                bits.append(f"webhook '{ch['webhook']}'")
            if ch.get("preset"):
                bits.append(f"preset {ch['preset']}")
            gates = role_gates(cat, ch)
            if gates:
                bits.append("role_gate " + "+".join(gates))
            print(f"  {disp(cfg, ch)}  ({', '.join(bits)})")
            print(f"      {ch.get('purpose', '')}")
            if ch.get("tags"):
                print(f"      tags: {', '.join(ch['tags'])}")
    print("\nRole-gated visibility (hidden from @everyone; matching roles, staff and bot keep access):")
    any_gate = False
    for cat in active(cfg["categories"]):
        cg = role_gates(cat, None)
        if cg:
            any_gate = True
            print(f"  [{cat['name']}]: " + ", ".join(cg))
        for ch in active(cat["channels"]):
            if ch.get("role_gate") is not None:
                gg = role_gates(cat, ch)
                if gg:
                    any_gate = True
                    print(f"  #{ch['name']}: " + ", ".join(gg))
    if not any_gate:
        print("  (none)")
    print("\nPermission matrix (V view, S send, A attach, R react, M manage msgs; - none; Owner = admin, bypasses):")
    roles = [r["name"] for r in active(cfg["roles"]) if r["name"] != "Owner"]
    print("  " + "channel".ljust(30) + "".join(r[:11].ljust(12) for r in roles))
    for cat in cfg["categories"]:
        for ch in [None] + cat["channels"]:
            if ch is None:
                label = f"[{cat['name']}]"
            else:
                label = "  #" + ch["name"]
            acc = effective_access(cfg, cat, ch)
            row = ""
            for role in roles:
                prof = acc.get(role)
                if prof is None and role != "@everyone":
                    prof = acc.get(gate_role(cfg) or "@everyone") or acc.get("@everyone")  # inherits
                if prof is None:
                    cell = "."
                else:
                    allow, deny = overwrite_for(cfg, prof)
                    cell = ""
                    for letter, perm in MATRIX_COLS:
                        b = 1 << PERM_BITS[perm]
                        cell += letter if allow & b else ("-" if deny & b else "")
                    cell = cell or "."
                row += cell.ljust(12)
            print("  " + label[:30].ljust(30) + row)
    print("  (letters shown only where the channel overwrite allows; '-' = denied; '.' = no overwrite, role base perms apply)")
    print("\nReaction-role message (#" + cfg["reaction_roles"]["channel"] + "):")
    for ln in reaction_message(cfg).splitlines():
        print("  " + ln)
    print("\nMessages to post/pin: " + ", ".join(k for k, m in cfg["messages"].items() if "channel" in m))
    print("Forum guidelines templates: " + ", ".join(k for k, m in cfg["messages"].items() if "template" in m))
    raw = json.dumps(cfg, ensure_ascii=False)
    left = placeholders(raw)
    if left:
        print("Link placeholders to fill at migration: " + ", ".join(left))
    print("\nModeration / auto-mod notes:")
    for n in cfg["moderation"]["notes"]:
        print(f"  - {n}")
    print(f"\nTotals: {len(cfg['roles'])} roles, {len(cfg['categories'])} categories, {n_ch} channels")
    print("(plan only: nothing was created)")
    return 0


# ------------------------------------------------------------------ apply
class Api:
    def __init__(self, base, token, execute, online):
        self.base, self.token, self.execute, self.online = base, token, execute, online
        self.calls = 0

    def req(self, method, path, body=None, read_only=False):
        will_send = (self.execute and True) or (self.online and read_only)
        shown = f"{method} {path}" + (f"  {json.dumps(body, ensure_ascii=False)[:160]}" if body else "")
        if not will_send:
            print(f"  [dry-run] {shown}")
            return None
        self.calls += 1
        data = json.dumps(body).encode() if body is not None else None
        for attempt in range(5):
            r = urllib.request.Request(self.base + path, data=data, method=method)
            r.add_header("Authorization", f"Bot {self.token}")
            r.add_header("Content-Type", "application/json")
            r.add_header("User-Agent", "medusa-bench-community-setup")
            try:
                with urllib.request.urlopen(r, timeout=30) as resp:
                    raw = resp.read()
                    return json.loads(raw) if raw else {}
            except urllib.error.HTTPError as e:
                text = e.read().decode("utf-8", "replace").replace(self.token, "***")[:400]
                if e.code == 429:
                    try:
                        wait = float(json.loads(text).get("retry_after", 5))
                    except Exception:
                        wait = 5
                    time.sleep(wait + 0.5)
                    continue
                raise SystemExit(f"API error {e.code} on {method} {path}: {text}")
        raise SystemExit(f"gave up after rate limits on {method} {path}")


def discover_base(instance):
    url = f"https://{instance}/.well-known/fluxer"
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "medusa-bench-community-setup"}), timeout=30) as r:
        info = json.load(r)
    return info["endpoints"]["api_public"].rstrip("/") + "/v1"


def cmd_apply(cfg, args):
    execute = args.execute
    token = os.environ.get("FLUXER_BOT_TOKEN", "")
    instance = args.instance or os.environ.get("FLUXER_INSTANCE", "")
    guild = args.guild_id or os.environ.get("FLUXER_GUILD_ID", "")
    online = execute or args.online
    if online and not token:
        raise SystemExit("FLUXER_BOT_TOKEN is not set in this shell (see community/README.md).")
    if online and (not instance or not guild):
        raise SystemExit("Need --instance/FLUXER_INSTANCE and --guild-id/FLUXER_GUILD_ID.")
    blocked = [(f"#{c} ({k})", f) for c, k, f in message_placeholders(cfg)]
    if blocked:
        refuse_placeholders(blocked, execute)
    if execute:
        typed = input(f"This will create roles/channels in guild {guild}. Type the server name ({cfg['server']['name']}) to continue: ")
        if typed.strip() != cfg["server"]["name"]:
            raise SystemExit("Name did not match; nothing done.")
    base = discover_base(instance) if online else "https://<instance-api>/v1"
    api = Api(base, token, execute, online)
    guild = guild or "<guild_id>"
    plain = args.plain_channel_names
    pace = 6.5 if execute else 0  # create-channel limit is 10/min

    print("== state ==")
    ex_roles = api.req("GET", f"/guilds/{guild}/roles", read_only=True) or []
    ex_chans = api.req("GET", f"/guilds/{guild}/channels", read_only=True) or []
    role_ids = {r["name"]: r["id"] for r in ex_roles}
    role_ids["@everyone"] = guild  # the @everyone role id equals the guild id
    created = {"roles": 0, "channels": 0, "messages": 0}

    print("== roles ==")
    for r in active(cfg["roles"]):
        if r["name"] in role_ids:
            if r["name"] != "@everyone":
                print(f"  exists: {r['name']}")
            continue
        body = {"name": r["name"], "color": color_int(r.get("color")), "permissions": str(mask(r.get("permissions", [])))}
        res = api.req("POST", f"/guilds/{guild}/roles", body)
        rid = res["id"] if res else f"<id:{r['name']}>"
        role_ids[r["name"]] = rid
        created["roles"] += 1
        patch = {k: True for k in ("hoist", "mentionable") if r.get(k)}
        if patch:
            api.req("PATCH", f"/guilds/{guild}/roles/{rid}", patch)
    print("  note: @everyone's base permissions and role ORDER are not changed: set them in the client (Server settings > Roles).")

    def find(name, parent, kind):
        for c in ex_chans:
            names = {name, disp_cache.get(name, name)}
            if c.get("name") in names and (c.get("parent_id") or None) == parent and (c.get("type") == kind):
                return c
        return None

    disp_cache = {}

    def overwrites(cat, ch):
        out = []
        for role, prof in effective_access(cfg, cat, ch).items():
            allow, deny = overwrite_for(cfg, prof)
            out.append({"id": role_ids[role], "type": 0, "allow": str(allow), "deny": str(deny)})
        return out

    new_channels = {}  # channel name -> id (only channels created this run)
    print("== categories and channels ==")
    for cat in active(cfg["categories"]):
        cname = disp(cfg, cat, plain)
        c = find(cname, None, 4) or find(cat["name"], None, 4)
        if c:
            cid = c["id"]
            print(f"  exists: category {cname}")
        else:
            res = api.req("POST", f"/guilds/{guild}/channels", {"type": 4, "name": cname, "permission_overwrites": overwrites(cat, None)})
            cid = res["id"] if res else f"<id:{cname}>"
            created["channels"] += 1
            time.sleep(pace)
        for ch in active(cat["channels"]):
            kind = CHANNEL_TYPES[ch["type"]]
            nm = disp(cfg, ch, plain)
            disp_cache[ch["name"]] = nm
            if find(nm, cid, kind) or find(ch["name"], cid, kind):
                print(f"  exists: {nm}")
                continue
            topic_note(cfg, ch, nm)
            body = channel_create_body(cfg, ch, kind, nm, cid, overwrites(cat, ch))
            res = api.req("POST", f"/guilds/{guild}/channels", body)
            new_channels[ch["name"]] = res["id"] if res else f"<id:{ch['name']}>"
            created["channels"] += 1
            time.sleep(pace)

    print("== messages (only into channels created in this run) ==")
    def post(chname, text, pin=False, reactions=()):
        cid = new_channels.get(chname)
        if not cid:
            print(f"  skip #{chname}: channel already existed (post/pin by hand if needed)")
            return
        res = api.req("POST", f"/channels/{cid}/messages", {"content": text})
        mid = res["id"] if res else "<message_id>"
        created["messages"] += 1
        if pin:
            api.req("PUT", f"/channels/{cid}/pins/{mid}")
        for emoji in reactions:
            api.req("PUT", f"/channels/{cid}/messages/{mid}/reactions/{urllib.parse.quote(emoji)}/@me")
            time.sleep(0.5 if execute else 0)

    pinned = {ch["pinned_message"]: ch["name"] for cat in active(cfg["categories"]) for ch in active(cat["channels"]) if ch.get("pinned_message")}
    for key, chname in pinned.items():
        m = cfg["messages"][key]
        post(chname, message_text(cfg, key), pin=True)
    rr = cfg["reaction_roles"]
    post(rr["channel"], reaction_message(cfg), pin=True,
         reactions=[e["emoji"] for g in rr["groups"] for e in g["entries"]])

    print("== not done by this script ==")
    print("  - Webhook for #releases: create it in the client (Channel settings > Webhooks); keep the URL secret.")
    print("  - Reaction roles only seed the reactions; the bot grants and removes roles from reactions when it runs.")
    print("  - Join-to-create voice rooms need the bot's voice handler (not built); Live Stats counters are renamed by the bot when it runs.")
    print("  - Auto-mod rules (spoiler/leak links, exe attachments) are manual or bot-handler; see [moderation].")
    print(f"\nSummary: {created['roles']} roles, {created['channels']} channels, {created['messages']} messages "
          + ("created." if execute else "would be created (dry-run)."))
    return 0


# ------------------------------------------------------------------ sync
def _res(x, ids):
    return x(ids) if callable(x) else x


def _name_match(live_name, item, cfg, plain):
    cands = {item["name"], disp(cfg, item, plain), disp(cfg, item, True)}
    if item.get("was"):
        cands.add(item["was"])
    if live_name in cands:
        return True
    if ":" in item["name"]:   # live counter channels are renamed by the bot: match on the part before ':'
        base = item["name"].split(":")[0]
        return live_name.split(":")[0] in {base, f"{item.get('emoji', '')}\u30fb{base}"}
    return False


def sync_ops(cfg, live_roles, live_chans, guild, plain=False):
    """Pure: compare config with live state and return ordered operations.
    op = {phase, label, method, path (str|callable), body (dict|callable|None), store (key|None)}"""
    ops = []

    def add(phase, label, method, path, body=None, store=None):
        ops.append(dict(phase=phase, label=label, method=method, path=path, body=body, store=store))

    live_role = {r["name"]: r for r in live_roles}
    live_role_ids = {n: r["id"] for n, r in live_role.items()}
    live_role_ids["@everyone"] = guild
    gate_off = not gate_on(cfg)
    member_role = (cfg.get("rules_gate") or {}).get("role") or cfg["server"].get("gate_role") or "Member"
    member_id = live_role_ids.get(member_role)

    def stale_member_view(pairs, live):
        if not gate_off or not member_id or any(role == member_role for role, _, _ in pairs):
            return False
        view = 1 << PERM_BITS["VIEW_CHANNEL"]
        for o in (live or {}).get("permission_overwrites", []) or []:
            if str(o.get("id")) == str(member_id):
                allow, deny = int(o.get("allow") or 0), int(o.get("deny") or 0)
                if allow & view and not deny & view:
                    return True
        return False

    def rid(name, ids):
        return ids.get("role:" + name) or live_role_ids.get(name) or f"<id:{name}>"

    for r in cfg["roles"]:
        n = r["name"]
        if r.get("remove"):
            if n in live_role and n != "@everyone":
                add(9, f"REMOVE role {n}", "DELETE", f"/guilds/{guild}/roles/{live_role[n]['id']}")
            continue
        want = {"permissions": str(mask(r.get("permissions", [])))}
        if n != "@everyone":
            if r.get("color"):
                want["color"] = color_int(r["color"])
            want["hoist"] = bool(r.get("hoist"))
            want["mentionable"] = bool(r.get("mentionable"))
        if n not in live_role and n != "@everyone":
            body = {"name": n, "color": color_int(r.get("color")), "permissions": want["permissions"]}
            add(1, f"CREATE role {n}", "POST", f"/guilds/{guild}/roles", body, store="role:" + n)
            patch = {k: True for k in ("hoist", "mentionable") if r.get(k)}
            if patch:
                add(1, f"  set {', '.join(patch)} on new role {n}", "PATCH", lambda ids, n=n: f"/guilds/{guild}/roles/{rid(n, ids)}", patch)
            continue
        cur = live_role.get(n, {"permissions": "0"})
        diff = {k: v for k, v in want.items()
                if (str(cur.get(k, "0")) != v if k == "permissions" else cur.get(k) != v and not (k == "color" and cur.get(k) is None))}
        if diff:
            add(2, f"UPDATE role {n}: " + ", ".join(diff), "PATCH", f"/guilds/{guild}/roles/{live_role_ids[n]}", diff)

    order = [r["name"] for r in cfg["roles"] if not r.get("remove") and r["name"] != "@everyone"]
    live_order = sorted([n for n in order if n in live_role], key=lambda n: -int(live_role[n].get("position", 0)))
    if live_order != [n for n in order if n in live_role] or any(n not in live_role for n in order):
        add(10, "REORDER roles to server.toml order (top = highest; endpoint unverified, failure is non-fatal)", "PATCH",
            f"/guilds/{guild}/roles",
            lambda ids: [{"id": rid(n, ids), "position": len(order) - i} for i, n in enumerate(order)])
        ops[-1]["optional"] = True

    def find(item, kind, parent, any_parent=True):
        same = anyp = None
        for c in live_chans:
            if c.get("type") == kind and _name_match(c.get("name", ""), item, cfg, plain):
                if (c.get("parent_id") or None) == parent:
                    same = same or c
                anyp = anyp or c
        return same or (anyp if any_parent else None)

    def overwrites_for(pairs, ids, live):
        want_ids, out = set(), []
        for role, allow, deny in pairs:
            i = rid(role, ids)
            want_ids.add(i)
            out.append({"id": i, "type": 0, "allow": str(allow), "deny": str(deny)})
        for o in (live or {}).get("permission_overwrites", []) or []:
            if o["id"] not in want_ids:
                out.append({"id": o["id"], "type": o.get("type", 0), "allow": str(o.get("allow", 0)), "deny": str(o.get("deny", 0))})
        return out

    def ow_diff(pairs, live):
        have = {o["id"]: (int(o.get("allow", 0)), int(o.get("deny", 0))) for o in live.get("permission_overwrites", []) or []}
        return [role for role, allow, deny in pairs if have.get(live_role_ids.get(role)) != (allow, deny)]

    for cat in cfg["categories"]:
        cname = disp(cfg, cat, plain)
        lc = find(cat, 4, None)
        if cat.get("remove"):
            if lc:
                add(8, f"REMOVE category {cname}", "DELETE", f"/channels/{lc['id']}")
            for ch in cat["channels"]:
                lch = find(ch, CHANNEL_TYPES[ch["type"]], lc["id"] if lc else None) if lc else None
                if lch and not ch.get("remove"):
                    print(f"  warning: category {cname} is marked remove but channel {ch['name']} is not; it will be left uncategorised")
            for ch in cat["channels"]:
                if ch.get("remove") and lc:
                    lch = find(ch, CHANNEL_TYPES[ch["type"]], lc["id"])
                    if lch:
                        add(7, f"REMOVE channel {disp(cfg, ch, plain)}", "DELETE", f"/channels/{lch['id']}")
            continue
        pairs = overwrite_pairs(cfg, cat, None)
        if lc:
            cid = lc["id"]
            if role_gates(cat, None) and stale_member_view(pairs, lc):
                print(f"  warning: live role-gated category {cname} has a stale Member VIEW allow overwrite while rules_gate is off; sync keeps existing overwrites, remove the Member overwrite in the client if Members should not see it")
            bad = ow_diff(pairs, lc)
            if bad:
                add(4, f"UPDATE category {cname}: overwrites for {', '.join(bad)}", "PATCH", f"/channels/{cid}",
                    lambda ids, pairs=pairs, lc=lc: {"permission_overwrites": overwrites_for(pairs, ids, lc)})
        else:
            cid = None
            add(3, f"CREATE category {cname}", "POST", f"/guilds/{guild}/channels",
                lambda ids, pairs=pairs, n=cname: {"type": 4, "name": n, "permission_overwrites": overwrites_for(pairs, ids, None)},
                store="cat:" + cat["name"])
        for ch in cat["channels"]:
            kind = CHANNEL_TYPES[ch["type"]]
            nm = disp(cfg, ch, plain)
            lch = find(ch, kind, cid) if cid else None
            if ch.get("remove"):
                if lch:
                    add(7, f"REMOVE channel {nm}", "DELETE", f"/channels/{lch['id']}")
                continue
            cpairs = overwrite_pairs(cfg, cat, ch)
            parent = lambda ids, cat=cat, cid=cid: ids.get("cat:" + cat["name"]) or cid or f"<id:{cat['name']}>"
            if not lch:
                topic_note(cfg, ch, nm)
                add(5, f"CREATE channel {nm}", "POST", f"/guilds/{guild}/channels",
                    lambda ids, ch=ch, kind=kind, nm=nm, cpairs=cpairs, parent=parent: channel_create_body(
                        cfg, ch, kind, nm, parent(ids), overwrites_for(cpairs, ids, None)))
                continue
            if role_gates(cat, ch) and stale_member_view(cpairs, lch):
                print(f"  warning: live role-gated channel {nm} has a stale Member VIEW allow overwrite while rules_gate is off; sync keeps existing overwrites, remove the Member overwrite in the client if Members should not see it")
            diff, why = {}, []
            if lch["name"] != nm and ":" not in ch["name"] and ch.get("was") and lch["name"] == ch["was"]:
                diff["name"] = nm; why.append("name")
            if (lch.get("parent_id") or None) != cid:
                diff["parent_id"] = cid; why.append("category")
            topic = desired_topic(cfg, ch)
            if topic is not None and (lch.get("topic") or "") != topic and topic_note(cfg, ch, nm):
                topic = None
            if topic is not None and (lch.get("topic") or "") != topic:
                diff["topic"] = topic; why.append("topic")
            if (lch.get("rate_limit_per_user") or 0) != (ch.get("slowmode_seconds") or 0) and ch["type"] != "voice":
                diff["rate_limit_per_user"] = ch.get("slowmode_seconds") or 0; why.append("slowmode")
            bad = ow_diff(cpairs, lch)
            if bad:
                why.append("overwrites for " + ", ".join(bad))
            if diff or bad:
                add(6, f"UPDATE channel {nm}: " + "; ".join(why), "PATCH", f"/channels/{lch['id']}",
                    lambda ids, diff=diff, bad=bad, cpairs=cpairs, lch=lch: {
                        **diff, **({"permission_overwrites": overwrites_for(cpairs, ids, lch)} if bad else {})})
    ops.sort(key=lambda o: o["phase"])   # stable: config order kept inside a phase
    return ops


def cmd_sync(cfg, args):
    token = os.environ.get("FLUXER_BOT_TOKEN", "")
    instance = args.instance or os.environ.get("FLUXER_INSTANCE", "")
    guild = args.guild_id or os.environ.get("FLUXER_GUILD_ID", "")
    if not (token and instance and guild):
        raise SystemExit("Need env FLUXER_BOT_TOKEN, FLUXER_INSTANCE (or --instance) and FLUXER_GUILD_ID (or --guild-id).")
    api = Api(discover_base(instance), token, args.execute, True)
    print("== reading live server (GET only) ==")
    live_roles = api.req("GET", f"/guilds/{guild}/roles", read_only=True) or []
    live_chans = api.req("GET", f"/guilds/{guild}/channels", read_only=True) or []
    return run_sync(cfg, api, live_roles, live_chans, guild, args.plain_channel_names, args.execute)


def post_targets(cfg):
    """[(channel name, key, text, pin)] for every configured message: pinned_message per channel + the reaction-role message."""
    out = []
    for cat in active(cfg["categories"]):
        for ch in active(cat["channels"]):
            if ch.get("pinned_message") and ch["type"] in ("text", "announcement"):
                out.append((ch["name"], ch["pinned_message"], message_text(cfg, ch["pinned_message"]), True))
    out.append((cfg["reaction_roles"]["channel"], "reaction_roles", reaction_message(cfg), True))
    return out


def load_post_state(path):
    """{message key: {"channel_id", "message_id"}} from the post-state file (missing or unreadable -> {})."""
    if not path:
        return {}
    try:
        raw = json.loads(Path(path).read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    except Exception as e:
        print(f"  warning: could not read {path} ({type(e).__name__}); matching messages by first line only")
        return {}
    msgs = raw.get("messages") if isinstance(raw, dict) else None
    return {k: v for k, v in (msgs or {}).items() if isinstance(v, dict) and v.get("message_id")}


def save_post_state(path, known):
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(p.name + ".tmp")
    tmp.write_text(json.dumps({"messages": known}, indent=1, sort_keys=True), encoding="utf-8")
    tmp.replace(p)


def post_ops(cfg, live_chans, bot_id, fetch, guild, plain=False, known=None, matched=None, fetch_one=None):
    """Pure (fetch(channel_id) -> messages, fetch_one(channel_id, message_id) -> message|None, both read-only): compare
    configured messages with the bot's own messages.
    A message is 'ours' when its author is the bot and either its id is the one stored for this key in `known` (the
    post-state file written by earlier `--execute` runs) or, failing that, its first line equals the configured first line.
    Missing -> POST (+pin); text differs -> PATCH; not pinned -> pin. Every message gets a review line in `notes`
    ("would post new" / "would edit" / "in step"). Matched messages are recorded in `matched` (key -> ids)."""
    ops, notes = [], []
    known = known or {}
    matched = {} if matched is None else matched
    items = {ch["name"]: ch for cat in active(cfg["categories"]) for ch in active(cat["channels"])}
    for chname, key, text, pin in post_targets(cfg):
        item = items[chname]
        lch = next((c for c in live_chans if c.get("type") == CHANNEL_TYPES[item["type"]] and _name_match(c.get("name", ""), item, cfg, plain)), None)
        if not lch:
            notes.append(f"  skip #{chname} ({key}): channel not on the server yet (run sync --execute first)")
            continue
        cid = lch["id"]
        first = text.splitlines()[0].strip()
        own = [m for m in fetch(cid) or [] if (m.get("author") or {}).get("id") == bot_id]
        mine, how = None, None
        k = known.get(key) or {}
        if k.get("message_id") and str(k.get("channel_id")) == str(cid):
            mine = next((m for m in own if str(m.get("id")) == str(k["message_id"])), None)
            if mine is None and fetch_one:
                m = fetch_one(cid, k["message_id"])
                mine = m if m and (m.get("author") or {}).get("id") == bot_id else None
            how = "stored id"
        if mine is None:
            mine = next((m for m in own if (m.get("content") or "").strip().splitlines()[:1] == [first]), None)
            how = "first line"
        if mine is None:
            others = f" (the bot already has {len(own)} other message(s) in this channel: check it is not a duplicate)" if own else ""
            notes.append(f"  #{chname} ({key}): would post new" + (" + pin" if pin else "") + others)
            ops.append(dict(phase=1, label=f"POST #{chname}: {key}" + (" + pin" if pin else ""), method="POST",
                            path=f"/channels/{cid}/messages", body={"content": text}, store=f"msg:{key}", channel_id=cid))
            if pin:
                ops.append(dict(phase=2, label=f"  pin #{chname}: {key}", method="PUT",
                                path=lambda ids, cid=cid, key=key: f"/channels/{cid}/pins/{ids.get('msg:' + key, '<message_id>')}", body=None, store=None))
            continue
        matched[key] = {"channel_id": str(cid), "message_id": str(mine["id"])}
        if (mine.get("content") or "").strip() != text:
            notes.append(f"  #{chname} ({key}): would edit message {mine['id']} (matched by {how})")
            ops.append(dict(phase=1, label=f"EDIT #{chname}: {key} (text differs)", method="PATCH",
                            path=f"/channels/{cid}/messages/{mine['id']}", body={"content": text}, store=None))
        else:
            notes.append(f"  #{chname} ({key}): in step (message {mine['id']}, matched by {how})")
        if pin and mine.get("pinned") is False:
            ops.append(dict(phase=2, label=f"  pin #{chname}: {key}", method="PUT", path=f"/channels/{cid}/pins/{mine['id']}", body=None, store=None))
    return ops, notes


def cmd_post(cfg, args):
    token = os.environ.get("FLUXER_BOT_TOKEN", "")
    instance = args.instance or os.environ.get("FLUXER_INSTANCE", "")
    guild = args.guild_id or os.environ.get("FLUXER_GUILD_ID", "")
    if not (token and instance and guild):
        raise SystemExit("Need env FLUXER_BOT_TOKEN, FLUXER_INSTANCE (or --instance) and FLUXER_GUILD_ID (or --guild-id).")
    api = Api(discover_base(instance), token, args.execute, True)
    print("== reading live server and channel messages (GET only) ==")
    live_chans = api.req("GET", f"/guilds/{guild}/channels", read_only=True) or []
    me = api.req("GET", "/users/@me", read_only=True) or {}
    if not me.get("id"):
        raise SystemExit("could not read the bot's own user id (GET /users/@me); not posting anything.")
    fetch = lambda cid: api.req("GET", f"/channels/{cid}/messages?limit=100", read_only=True)

    def fetch_one(cid, mid):
        try:
            return api.req("GET", f"/channels/{cid}/messages/{mid}", read_only=True)
        except SystemExit:   # deleted or not readable: fall back to the first-line match
            return None
    return run_post(cfg, api, live_chans, me["id"], fetch, guild, args.plain_channel_names, args.execute,
                    state_path=args.post_state, fetch_one=fetch_one)


def run_post(cfg, api, live_chans, bot_id, fetch, guild, plain, execute, state_path=None, fetch_one=None):
    known = load_post_state(state_path)
    matched = {}
    ops, notes = post_ops(cfg, live_chans, bot_id, fetch, guild, plain, known=known, matched=matched, fetch_one=fetch_one)
    print("== messages ==")
    for n in notes:
        print(n)
    ids = {}
    try:
        if not ops:
            print("Messages are in step: nothing to post.")
            return 0
        return run_ops(cfg, api, ops, execute, ids=ids)
    finally:
        if execute and state_path:   # remember every message we matched or posted, even after a failed call
            new = {o["store"][4:]: {"channel_id": str(o["channel_id"]), "message_id": str(ids[o["store"]])}
                   for o in ops if (o.get("store") or "").startswith("msg:") and ids.get(o["store"])}
            if matched or new:
                save_post_state(state_path, {**known, **matched, **new})


def run_sync(cfg, api, live_roles, live_chans, guild, plain, execute):
    ops = sync_ops(cfg, live_roles, live_chans, guild, plain)
    return run_ops(cfg, api, ops, execute)


def refuse_placeholders(rows, execute):
    """rows = [(what, [placeholders])]. Lists them; with --execute stops before anything is sent (non-zero exit)."""
    print("\n== REFUSED: unfilled link placeholders ==")
    for what, found in rows:
        print(f"  {what}: {', '.join(found)}")
    print("Fill these links in server.toml (list at the top of that file), then run again.")
    if execute:
        raise SystemExit("refused: messages still contain link placeholders; nothing was posted or changed.")
    print("(dry-run: --execute will refuse until they are filled.)")


def placeholder_rows(ops):
    rows = []
    for o in ops:
        try:
            body = _res(o["body"], {})
        except Exception:
            body = None
        found = placeholders(json.dumps(body, ensure_ascii=False)) if body is not None else []
        if found:
            rows.append((o["label"].strip(), found))
    return rows


def run_ops(cfg, api, ops, execute, ids=None):
    if not ops:
        print("In sync: nothing to do.")
        return 0
    removes = [o for o in ops if o["method"] == "DELETE"]
    print(f"\n== plan: {len(ops)} change(s), {len(removes)} removal(s) ==")
    for o in ops:
        print(("  ! " if o["method"] == "DELETE" else "  - ") + o["label"])
    blocked = placeholder_rows(ops)
    if blocked:
        refuse_placeholders(blocked, execute)
    if not execute:
        print("\n(dry-run: nothing changed. Re-run with --execute to apply.)")
        return 0
    if removes:
        print("\nREMOVALS are permanent (channel messages are lost).")
    typed = input(f"Type the server name ({cfg['server']['name']}) to apply {len(ops)} change(s): ")
    if typed.strip() != cfg["server"]["name"]:
        raise SystemExit("Name did not match; nothing done.")
    ids = {} if ids is None else ids
    for o in ops:
        try:
            res = api.req(o["method"], _res(o["path"], ids), _res(o["body"], ids))
        except SystemExit as e:
            if not o.get("optional"):
                raise
            print(f"  skipped (optional): {o['label']}: {e}\n  -> set this in the client (Server settings > Roles).")
            continue
        if o["store"] and res:
            ids[o["store"]] = res["id"]
        print("  done: " + o["label"])
        time.sleep(6.5 if o["method"] == "POST" and str(_res(o["path"], ids)).endswith("/channels") else 0.3)
    print(f"Applied {len(ops)} change(s).")
    return 0


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--config", default=str(Path(__file__).with_name("server.toml")))
    sub = ap.add_subparsers(dest="cmd")
    sub.add_parser("plan")
    a = sub.add_parser("apply")
    g = a.add_mutually_exclusive_group(required=True)
    g.add_argument("--dry-run", action="store_true")
    g.add_argument("--execute", action="store_true")
    a.add_argument("--online", action="store_true", help="dry-run only: also READ current roles/channels (GET) to show what exists")
    a.add_argument("--instance", help="Fluxer host, e.g. fluxer.com (or env FLUXER_INSTANCE)")
    a.add_argument("--guild-id", help="server id (or env FLUXER_GUILD_ID)")
    a.add_argument("--plain-channel-names", action="store_true", help="no emoji prefix on channel names")
    sy = sub.add_parser("sync", help="diff live server vs server.toml; dry-run by default")
    sg = sy.add_mutually_exclusive_group()
    sg.add_argument("--dry-run", action="store_true", help="(default) print the plan only")
    sg.add_argument("--execute", action="store_true", help="apply; asks you to type the server name")
    sy.add_argument("--post", action="store_true", help="instead of structure: post missing configured messages and edit the bot's own messages whose text differs (dry-run by default)")
    sy.add_argument("--instance"); sy.add_argument("--guild-id")
    sy.add_argument("--plain-channel-names", action="store_true")
    sy.add_argument("--post-state", default=str(Path(__file__).resolve().parent / "bot" / "posted_messages.json"),
                    help="with --post: file that remembers which live message belongs to which configured message (kept between runs)")
    args = ap.parse_args()
    cfg = load(args.config)
    validate(cfg)
    if args.cmd == "sync":
        return cmd_post(cfg, args) if args.post else cmd_sync(cfg, args)
    if args.cmd == "apply":
        return cmd_apply(cfg, args)
    return cmd_plan(cfg)


if __name__ == "__main__":
    sys.exit(main())
