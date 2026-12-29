"""Anti-raid, anti-nuke, and full guild snapshot backup/restore for the Retrora Discord bot.

Zero external dependencies beyond discord.py (already installed) and the Python standard library.
Backups are stored under `<bot_dir>/backups/` with mode 0600 (never overwritten during active lockdown/nuke).
"""

from __future__ import annotations

import asyncio
import json
import os
import re
import time
from collections import defaultdict, deque
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

import discord
from discord import app_commands

BACKUP_SCHEMA = "retrora-discord-backup-v1"
SAFE_SNAPSHOT_RE = re.compile(r"^[A-Za-z0-9._-]+\.json$")

DEFAULT_CONFIG: dict[str, Any] = {
    "enabled": True,
    "lockdown": False,
    "saved_verification_level": None,
    "whitelist": [],
    "raid_join_count": 6,
    "raid_join_window_sec": 10,
    "raid_timeout_minutes": 60,
    "nuke_action": "ban",  # "ban" or "strip"
    "thresholds": {
        "channel_delete": [2, 15],
        "channel_create": [4, 10],
        "role_delete": [2, 15],
        "role_create": [4, 10],
        "member_ban": [3, 15],
        "member_kick": [3, 15],
        "webhook_create": [3, 15],
    },
    "max_backups": 30,
    "log_channel_id": None,
}

DANGEROUS_PERMS = (
    "administrator",
    "ban_members",
    "kick_members",
    "manage_channels",
    "manage_guild",
    "manage_roles",
    "manage_webhooks",
    "mention_everyone",
)


def _now_ts() -> str:
    return datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%SZ")


def _write_private_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(payload, f, indent=2, ensure_ascii=False)
    try:
        os.chmod(tmp, 0o600)
    except OSError:
        pass
    os.replace(tmp, path)
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass


def load_config(path: Path) -> dict[str, Any]:
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    if path.is_file():
        try:
            saved = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(saved, dict):
                for k, v in saved.items():
                    if k == "thresholds" and isinstance(v, dict):
                        cfg["thresholds"].update(v)
                    else:
                        cfg[k] = v
        except (OSError, ValueError):
            pass
    return cfg


def save_config(path: Path, cfg: dict[str, Any]) -> None:
    _write_private_json(path, cfg)


def serialize_overwrite(target_id: int, target_type: int, allow: int, deny: int) -> dict[str, Any]:
    return {"id": str(target_id), "type": target_type, "allow": str(allow), "deny": str(deny)}


def build_guild_snapshot_from_objects(
    guild: discord.Guild,
    bans: list[dict[str, Any]] | None = None,
    saved_at: str | None = None,
) -> dict[str, Any]:
    ts = saved_at or _now_ts()
    roles = []
    for r in sorted(guild.roles, key=lambda x: x.position):
        roles.append({
            "id": str(r.id),
            "name": r.name,
            "color": r.color.value,
            "hoist": r.hoist,
            "mentionable": r.mentionable,
            "permissions": str(r.permissions.value),
            "position": r.position,
            "managed": r.managed,
            "unicode_emoji": r.unicode_emoji,
        })
    channels = []
    for ch in sorted(guild.channels, key=lambda c: (getattr(c, "position", 0), c.id)):
        overwrites = []
        for target, ow in ch.overwrites.items():
            allow, deny = ow.pair()
            t_type = 0 if isinstance(target, discord.Role) else 1
            overwrites.append(serialize_overwrite(target.id, t_type, allow.value, deny.value))
        entry: dict[str, Any] = {
            "id": str(ch.id),
            "name": ch.name,
            "type": ch.type.value,
            "position": getattr(ch, "position", 0),
            "parent_id": str(ch.category_id) if getattr(ch, "category_id", None) else None,
            "permission_overwrites": overwrites,
        }
        if isinstance(ch, discord.TextChannel):
            entry.update({
                "topic": ch.topic,
                "nsfw": ch.nsfw,
                "rate_limit_per_user": ch.slowmode_delay,
            })
        elif isinstance(ch, discord.VoiceChannel):
            entry.update({
                "bitrate": ch.bitrate,
                "user_limit": ch.user_limit,
                "nsfw": ch.nsfw,
                "rate_limit_per_user": ch.slowmode_delay,
            })
        elif isinstance(ch, discord.StageChannel):
            entry.update({
                "topic": ch.topic,
                "bitrate": ch.bitrate,
                "user_limit": ch.user_limit,
                "nsfw": ch.nsfw,
            })
        elif isinstance(ch, discord.ForumChannel):
            entry.update({
                "topic": ch.topic,
                "nsfw": ch.nsfw,
                "rate_limit_per_user": ch.slowmode_delay,
            })
        channels.append(entry)
    return {
        "schema": BACKUP_SCHEMA,
        "saved_at": ts,
        "guild": {
            "id": str(guild.id),
            "name": guild.name,
            "verification_level": guild.verification_level.value,
            "default_message_notifications": guild.default_notifications.value,
            "explicit_content_filter": guild.explicit_content_filter.value,
            "afk_timeout": guild.afk_timeout,
            "owner_id": str(guild.owner_id) if guild.owner_id else None,
        },
        "roles": roles,
        "channels": channels,
        "emojis": [{"id": str(e.id), "name": e.name, "animated": e.animated} for e in guild.emojis],
        "stickers": [{"id": str(s.id), "name": s.name} for s in guild.stickers],
        "bans": bans or [],
    }


def list_snapshots(backup_dir: Path, guild_id: int) -> list[Path]:
    if not backup_dir.is_dir():
        return []
    prefix = f"guild-{guild_id}-"
    files = [
        p for p in backup_dir.iterdir()
        if p.is_file() and p.name.startswith(prefix) and p.name.endswith(".json") and SAFE_SNAPSHOT_RE.match(p.name)
    ]
    files.sort(key=lambda p: p.name, reverse=True)
    return files


def prune_snapshots(backup_dir: Path, guild_id: int, max_backups: int) -> None:
    if max_backups < 1:
        return
    for old in list_snapshots(backup_dir, guild_id)[max_backups:]:
        try:
            old.unlink()
        except OSError:
            pass


def resolve_snapshot(backup_dir: Path, guild_id: int, snapshot: str) -> Path | None:
    token = (snapshot or "latest").strip()
    if token.lower() == "latest":
        latest = backup_dir / f"latest-{guild_id}.json"
        if latest.is_file():
            return latest
        snaps = list_snapshots(backup_dir, guild_id)
        return snaps[0] if snaps else None
    if not SAFE_SNAPSHOT_RE.match(token) or ".." in token or "/" in token or "\\" in token:
        return None
    candidate = backup_dir / token
    return candidate if candidate.is_file() and candidate.resolve().parent == backup_dir.resolve() else None


class SlidingCounter:
    """Thread-safe-in-event-loop sliding window counter per key."""

    def __init__(self) -> None:
        self._hits: dict[tuple[str, int], deque[float]] = defaultdict(deque)

    def record(self, kind: str, actor_id: int, window_sec: float, now: float | None = None) -> int:
        ts = time.monotonic() if now is None else now
        cutoff = ts - max(0.5, window_sec)
        q = self._hits[(kind, actor_id)]
        while q and q[0] < cutoff:
            q.popleft()
        q.append(ts)
        return len(q)

    def clear_actor(self, actor_id: int) -> None:
        for k in [k for k in self._hits if k[1] == actor_id]:
            del self._hits[k]


class RaidJoinTracker:
    """Detects sudden bursts of member joins."""

    def __init__(self) -> None:
        self._joins: deque[tuple[float, int]] = deque()

    def record(self, member_id: int, window_sec: float, now: float | None = None) -> list[int]:
        ts = time.monotonic() if now is None else now
        cutoff = ts - max(1.0, window_sec)
        while self._joins and self._joins[0][0] < cutoff:
            self._joins.popleft()
        self._joins.append((ts, member_id))
        return [mid for _, mid in self._joins]

    def reset(self) -> None:
        self._joins.clear()


def is_immune(guild: discord.Guild, user_id: int, bot_id: int | None, cfg: dict[str, Any]) -> bool:
    if user_id == guild.owner_id:
        return True
    if bot_id is not None and user_id == bot_id:
        return True
    wl = {int(x) for x in cfg.get("whitelist", []) if str(x).isdigit()}
    return user_id in wl


def remap_overwrites(
    raw_overwrites: list[dict[str, Any]],
    guild: discord.Guild,
    role_map: dict[int, discord.Role],
) -> dict[discord.Role | discord.Member, discord.PermissionOverwrite]:
    result: dict[discord.Role | discord.Member, discord.PermissionOverwrite] = {}
    for ow in raw_overwrites or []:
        try:
            oid = int(ow["id"])
            t_type = int(ow.get("type", 0))
            allow = discord.Permissions(int(ow.get("allow", "0")))
            deny = discord.Permissions(int(ow.get("deny", "0")))
        except (KeyError, ValueError, TypeError):
            continue
        target: discord.Role | discord.Member | None
        if t_type == 0:
            target = role_map.get(oid) or guild.get_role(oid)
        else:
            target = guild.get_member(oid)
        if target is not None:
            result[target] = discord.PermissionOverwrite.from_pair(allow, deny)
    return result


class AntiRaidGuard:
    """Attaches anti-raid, anti-nuke, and backup/restore protection to RetroraBot."""

    def __init__(self, bot: discord.Client, guild_id: int, base_dir: Path) -> None:
        self.bot = bot
        self.guild_id = guild_id
        self.config_path = base_dir / "antiraid_config.json"
        self.backup_dir = base_dir / "backups"
        self.backup_dir.mkdir(parents=True, exist_ok=True)
        self.cfg = load_config(self.config_path)
        self.counter = SlidingCounter()
        self.joins = RaidJoinTracker()
        self.restore_lock = asyncio.Lock()
        self.alert_cooldown: dict[str, float] = {}
        self.nuke_detected = False

    def save_cfg(self) -> None:
        save_config(self.config_path, self.cfg)

    def enabled(self) -> bool:
        return bool(self.cfg.get("enabled", True))

    def _can_alert(self, key: str, cooldown_sec: float = 20.0) -> bool:
        now = time.monotonic()
        last = self.alert_cooldown.get(key, 0.0)
        if now - last < cooldown_sec:
            return False
        self.alert_cooldown[key] = now
        return True

    async def alert(self, guild: discord.Guild, title: str, message: str, color: int = 0xE74C3C) -> None:
        embed = discord.Embed(title=title, description=message, colour=color, timestamp=discord.utils.utcnow())
        embed.set_footer(text="Retrora Anti-Raid / Anti-Nuke")
        # Always try to DM the server owner.
        if guild.owner_id:
            try:
                owner = guild.owner or await self.bot.fetch_user(guild.owner_id)
                await owner.send(embed=embed)
            except (discord.HTTPException, discord.Forbidden):
                pass
        # Also post in configured log channel or a mod/security/staff channel.
        chan: discord.abc.GuildChannel | None = None
        log_id = self.cfg.get("log_channel_id")
        if log_id:
            chan = guild.get_channel(int(log_id))
        if chan is None:
            for c in guild.text_channels:
                if any(k in c.name.lower() for k in ("mod-log", "security", "audit", "admin", "staff", "invite-log")):
                    chan = c
                    break
        if isinstance(chan, discord.TextChannel):
            try:
                await chan.send(embed=embed, allowed_mentions=discord.AllowedMentions.none())
            except discord.HTTPException:
                pass

    async def create_backup(self, guild: discord.Guild, tag: str = "", force: bool = False) -> tuple[Path, dict[str, Any]]:
        if not force and (self.cfg.get("lockdown") or self.nuke_detected):
            raise RuntimeError("Refusing to overwrite clean backup during active lockdown/nuke.")
        bans_list: list[dict[str, Any]] = []
        try:
            async for entry in guild.bans(limit=1000):
                bans_list.append({
                    "user": {"id": str(entry.user.id), "username": entry.user.name},
                    "reason": entry.reason,
                })
        except (discord.Forbidden, discord.HTTPException):
            pass
        snapshot = build_guild_snapshot_from_objects(guild, bans=bans_list)
        ts = snapshot["saved_at"]
        suffix = f"-{re.sub(r'[^A-Za-z0-9_-]', '', tag)}" if tag else ""
        path = self.backup_dir / f"guild-{guild.id}-{ts}{suffix}.json"
        _write_private_json(path, snapshot)
        if not tag.startswith("pre-restore"):
            _write_private_json(self.backup_dir / f"latest-{guild.id}.json", snapshot)
        prune_snapshots(self.backup_dir, guild.id, int(self.cfg.get("max_backups", 30)))
        return path, snapshot

    async def set_lockdown(self, guild: discord.Guild, active: bool, reason: str) -> None:
        if active and not self.cfg.get("lockdown"):
            self.cfg["saved_verification_level"] = guild.verification_level.value
            self.cfg["lockdown"] = True
            self.save_cfg()
            try:
                await guild.edit(verification_level=discord.VerificationLevel.highest, reason=f"Retrora lockdown: {reason}")
            except discord.HTTPException:
                pass
            try:
                await guild.edit(invites_disabled_until=discord.utils.utcnow() + timedelta(hours=24), reason=f"Retrora lockdown: {reason}")
            except (discord.HTTPException, TypeError):
                pass
        elif not active and self.cfg.get("lockdown"):
            saved_vl = self.cfg.get("saved_verification_level")
            self.cfg["lockdown"] = False
            self.nuke_detected = False
            self.cfg["saved_verification_level"] = None
            self.save_cfg()
            try:
                vl = discord.VerificationLevel(saved_vl) if saved_vl is not None else discord.VerificationLevel.medium
                await guild.edit(verification_level=vl, invites_disabled_until=None, reason=f"Retrora unlock: {reason}")
            except (discord.HTTPException, ValueError, TypeError):
                pass

    async def handle_member_join(self, member: discord.Member) -> bool:
        """Returns True if the member was caught in an active raid and quarantined/timed out."""
        if member.guild.id != self.guild_id or not self.enabled() or member.bot:
            return False
        guild = member.guild
        count = int(self.cfg.get("raid_join_count", 6))
        window = float(self.cfg.get("raid_join_window_sec", 10))
        timeout_min = int(self.cfg.get("raid_timeout_minutes", 60))
        recent_ids = self.joins.record(member.id, window)
        if len(recent_ids) >= count or self.cfg.get("lockdown"):
            if not self.cfg.get("lockdown"):
                await self.set_lockdown(guild, True, f"Raid burst: {len(recent_ids)} joins in {int(window)}s")
                if self._can_alert("raid"):
                    await self.alert(
                        guild,
                        "RAID DETECTED — Server Locked Down",
                        f"Detected **{len(recent_ids)} joins in {int(window)}s**.\n"
                        f"- Verification set to **HIGHEST** & invites paused (24h).\n"
                        f"- Burst accounts are being timed out for **{timeout_min}m**.\n"
                        f"- Run `/antiraid lockdown active:false` when safe.",
                    )
            for mid in set(recent_ids):
                m = guild.get_member(mid)
                if m is None or is_immune(guild, m.id, self.bot.user.id if self.bot.user else None, self.cfg):
                    continue
                if m.is_timed_out():
                    continue
                try:
                    await m.timeout(timedelta(minutes=timeout_min), reason="Retrora anti-raid burst protection")
                except (discord.Forbidden, discord.HTTPException):
                    pass
            return True
        return False

    async def _find_actor(self, guild: discord.Guild, action: discord.AuditLogAction, target_id: int | None = None) -> int | None:
        try:
            async for entry in guild.audit_logs(limit=6, action=action):
                age = (discord.utils.utcnow() - entry.created_at).total_seconds()
                if age > 20:
                    continue
                if target_id is not None and entry.target is not None:
                    if getattr(entry.target, "id", None) != target_id:
                        continue
                return entry.user.id if entry.user else None
        except (discord.Forbidden, discord.HTTPException):
            return None
        return None

    async def _punish_nuker(self, guild: discord.Guild, actor_id: int, kind: str, hits: int, limit: int, window: int) -> None:
        self.nuke_detected = True
        self.counter.clear_actor(actor_id)
        action_taken = "alerted (unable to punish)"
        mode = self.cfg.get("nuke_action", "ban")
        member = guild.get_member(actor_id)
        if mode == "strip" and member is not None:
            stripped = []
            keep = []
            for r in member.roles:
                if r.is_default() or r.managed:
                    keep.append(r)
                elif any(getattr(r.permissions, p, False) for p in DANGEROUS_PERMS):
                    stripped.append(r.name)
                else:
                    keep.append(r)
            try:
                await member.edit(roles=keep, reason=f"Retrora anti-nuke: {kind} ({hits}/{limit} in {window}s)")
                action_taken = f"stripped dangerous roles: {', '.join(stripped) or 'none'}"
            except (discord.Forbidden, discord.HTTPException) as e:
                action_taken = f"strip failed ({e}); attempting ban"
                try:
                    await guild.ban(discord.Object(id=actor_id), reason=f"Retrora anti-nuke: {kind} ({hits}/{limit} in {window}s)", delete_message_seconds=0)
                    action_taken = "BANNED"
                except (discord.Forbidden, discord.HTTPException):
                    pass
        else:
            try:
                await guild.ban(discord.Object(id=actor_id), reason=f"Retrora anti-nuke: {kind} ({hits}/{limit} in {window}s)", delete_message_seconds=0)
                action_taken = "BANNED"
            except (discord.Forbidden, discord.HTTPException) as e:
                action_taken = f"ban failed ({e})"
        await self.set_lockdown(guild, True, f"Anti-nuke triggered by {actor_id} ({kind})")
        if self._can_alert(f"nuke:{actor_id}:{kind}"):
            await self.alert(
                guild,
                "ANTI-NUKE TRIGGERED — Offender Stopped",
                f"**Offender:** <@{actor_id}> (`{actor_id}`)\n"
                f"**Trigger:** `{kind}` ({hits} actions in {window}s, limit {limit})\n"
                f"**Action:** {action_taken}\n"
                f"**Clean Backup:** protected (auto-backup paused)\n"
                f"**Reverse Damage:** `/backup restore snapshot:latest`",
            )

    async def handle_audit_event(self, guild: discord.Guild, kind: str, audit_action: discord.AuditLogAction, target_id: int | None = None) -> None:
        if guild.id != self.guild_id or not self.enabled() or self.restore_lock.locked():
            return
        actor_id = await self._find_actor(guild, audit_action, target_id)
        if actor_id is None:
            return
        bot_id = self.bot.user.id if self.bot.user else None
        if is_immune(guild, actor_id, bot_id, self.cfg):
            return
        limit, window = self.cfg.get("thresholds", {}).get(kind, [3, 15])
        hits = self.counter.record(kind, actor_id, float(window))
        if hits >= int(limit):
            await self._punish_nuker(guild, actor_id, kind, hits, int(limit), int(window))

    async def restore_snapshot(self, guild: discord.Guild, snapshot_path: Path, delete_extra: bool = False) -> dict[str, Any]:
        async with self.restore_lock:
            data = json.loads(snapshot_path.read_text(encoding="utf-8"))
            if data.get("schema") != BACKUP_SCHEMA:
                raise ValueError("Unsupported backup schema.")
            # Save a safety snapshot of current state first (never overwrites `latest`).
            pre_path, _ = await self.create_backup(guild, tag="pre-restore", force=True)
            report: dict[str, Any] = {
                "pre_backup": pre_path.name,
                "source": snapshot_path.name,
                "roles_created": 0,
                "categories_created": 0,
                "channels_created": 0,
                "overwrites_restored": 0,
                "extra_deleted": 0,
                "errors": [],
            }

            # 1. Restore roles & build old_id -> Role mapping.
            role_map: dict[int, discord.Role] = {}
            by_name: dict[str, list[discord.Role]] = defaultdict(list)
            for existing in guild.roles:
                by_name[existing.name.lower()].append(existing)
            saved_guild_id = int(data.get("guild", {}).get("id", guild.id))
            for rdata in sorted(data.get("roles", []), key=lambda x: int(x.get("position", 0))):
                old_id = int(rdata["id"])
                name = rdata.get("name", "restored-role")
                if old_id == saved_guild_id or name == "@everyone":
                    role_map[old_id] = guild.default_role
                    try:
                        await guild.default_role.edit(
                            permissions=discord.Permissions(int(rdata.get("permissions", "0"))),
                            reason="Retrora backup restore (@everyone)",
                        )
                    except (discord.Forbidden, discord.HTTPException) as e:
                        report["errors"].append(f"@everyone: {e}")
                    continue
                if rdata.get("managed"):
                    found = guild.get_role(old_id)
                    if found:
                        role_map[old_id] = found
                    continue
                existing = guild.get_role(old_id)
                if existing is None and by_name.get(name.lower()):
                    existing = by_name[name.lower()][0]
                if existing is not None:
                    role_map[old_id] = existing
                    continue
                try:
                    created = await guild.create_role(
                        name=name,
                        permissions=discord.Permissions(int(rdata.get("permissions", "0"))),
                        colour=discord.Colour(int(rdata.get("color", 0))),
                        hoist=bool(rdata.get("hoist", False)),
                        mentionable=bool(rdata.get("mentionable", False)),
                        reason=f"Retrora backup restore ({snapshot_path.name})",
                    )
                    role_map[old_id] = created
                    by_name[name.lower()].append(created)
                    report["roles_created"] += 1
                except (discord.Forbidden, discord.HTTPException) as e:
                    report["errors"].append(f"role {name}: {e}")

            # 2. Restore categories first, building old_cat_id -> CategoryChannel map.
            cat_map: dict[int, discord.CategoryChannel] = {}
            existing_cats_by_name = {c.name.lower(): c for c in guild.categories}
            saved_channel_ids = {int(c["id"]) for c in data.get("channels", [])}
            for cdata in sorted((c for c in data.get("channels", []) if int(c.get("type", 0)) == 4), key=lambda x: int(x.get("position", 0))):
                old_id = int(cdata["id"])
                name = cdata.get("name", "category")
                existing = guild.get_channel(old_id)
                if not isinstance(existing, discord.CategoryChannel):
                    existing = existing_cats_by_name.get(name.lower())
                if isinstance(existing, discord.CategoryChannel):
                    cat_map[old_id] = existing
                    continue
                ows = remap_overwrites(cdata.get("permission_overwrites", []), guild, role_map)
                try:
                    created = await guild.create_category(
                        name=name,
                        overwrites=ows,
                        position=int(cdata.get("position", 0)),
                        reason=f"Retrora backup restore ({snapshot_path.name})",
                    )
                    cat_map[old_id] = created
                    existing_cats_by_name[name.lower()] = created
                    saved_channel_ids.add(created.id)
                    report["categories_created"] += 1
                    report["overwrites_restored"] += len(ows)
                except (discord.Forbidden, discord.HTTPException) as e:
                    report["errors"].append(f"category {name}: {e}")

            # 3. Restore non-category channels.
            existing_by_key: dict[tuple[str, int, int | None], discord.abc.GuildChannel] = {}
            for ch in guild.channels:
                if not isinstance(ch, discord.CategoryChannel):
                    existing_by_key[(ch.name.lower(), ch.type.value, ch.category_id)] = ch
            for cdata in sorted((c for c in data.get("channels", []) if int(c.get("type", 0)) != 4), key=lambda x: int(x.get("position", 0))):
                old_id = int(cdata["id"])
                ctype = int(cdata.get("type", 0))
                name = cdata.get("name", "channel")
                parent_old = int(cdata["parent_id"]) if cdata.get("parent_id") else None
                category = cat_map.get(parent_old) if parent_old else None
                existing = guild.get_channel(old_id)
                if existing is None:
                    existing = existing_by_key.get((name.lower(), ctype, category.id if category else None))
                if existing is not None:
                    saved_channel_ids.add(existing.id)
                    continue
                ows = remap_overwrites(cdata.get("permission_overwrites", []), guild, role_map)
                reason = f"Retrora backup restore ({snapshot_path.name})"
                try:
                    created_ch: discord.abc.GuildChannel | None = None
                    if ctype in (0, 5):  # text / announcement
                        created_ch = await guild.create_text_channel(
                            name=name,
                            category=category,
                            topic=cdata.get("topic"),
                            slowmode_delay=int(cdata.get("rate_limit_per_user", 0) or 0),
                            nsfw=bool(cdata.get("nsfw", False)),
                            overwrites=ows,
                            position=int(cdata.get("position", 0)),
                            news=(ctype == 5),
                            reason=reason,
                        )
                    elif ctype == 2:  # voice
                        created_ch = await guild.create_voice_channel(
                            name=name,
                            category=category,
                            bitrate=min(int(cdata.get("bitrate", 64000) or 64000), int(guild.bitrate_limit)),
                            user_limit=int(cdata.get("user_limit", 0) or 0),
                            overwrites=ows,
                            position=int(cdata.get("position", 0)),
                            reason=reason,
                        )
                    elif ctype == 13:  # stage
                        created_ch = await guild.create_stage_channel(
                            name=name,
                            category=category,
                            topic=cdata.get("topic"),
                            overwrites=ows,
                            position=int(cdata.get("position", 0)),
                            reason=reason,
                        )
                    elif ctype == 15:  # forum
                        created_ch = await guild.create_forum(
                            name=name,
                            category=category,
                            topic=cdata.get("topic"),
                            slowmode_delay=int(cdata.get("rate_limit_per_user", 0) or 0),
                            nsfw=bool(cdata.get("nsfw", False)),
                            overwrites=ows,
                            position=int(cdata.get("position", 0)),
                            reason=reason,
                        )
                    if created_ch is not None:
                        saved_channel_ids.add(created_ch.id)
                        report["channels_created"] += 1
                        report["overwrites_restored"] += len(ows)
                except (discord.Forbidden, discord.HTTPException) as e:
                    report["errors"].append(f"channel {name}: {e}")

            # 4. Optionally delete extra/spam channels created after the backup.
            if delete_extra:
                for ch in list(guild.channels):
                    if ch.id not in saved_channel_ids:
                        try:
                            await ch.delete(reason=f"Retrora backup restore cleanup ({snapshot_path.name})")
                            report["extra_deleted"] += 1
                        except (discord.Forbidden, discord.HTTPException) as e:
                            report["errors"].append(f"delete {ch.name}: {e}")

            return report


def install_commands(tree: app_commands.CommandTree, guard: AntiRaidGuard, guild_id: int) -> None:
    guild_obj = discord.Object(id=guild_id)

    def is_owner_or_admin(interaction: discord.Interaction) -> bool:
        if interaction.guild is None:
            return False
        if interaction.user.id == interaction.guild.owner_id:
            return True
        if isinstance(interaction.user, discord.Member) and interaction.user.guild_permissions.administrator:
            return True
        return False

    def is_owner(interaction: discord.Interaction) -> bool:
        return interaction.guild is not None and interaction.user.id == interaction.guild.owner_id

    antiraid_group = app_commands.Group(name="antiraid", description="Anti-raid and anti-nuke protection settings", guild_only=True)

    @antiraid_group.command(name="status", description="Show anti-raid, anti-nuke, and latest backup status")
    async def ar_status(interaction: discord.Interaction) -> None:
        if not is_owner_or_admin(interaction):
            await interaction.response.send_message("Only admins or the server owner can view anti-raid status.", ephemeral=True)
            return
        snaps = list_snapshots(guard.backup_dir, guild_id)
        latest = snaps[0].name if snaps else "none"
        th = guard.cfg.get("thresholds", {})
        await interaction.response.send_message(
            f"**Anti-Raid / Anti-Nuke:** `{'ON' if guard.enabled() else 'OFF'}`\n"
            f"**Lockdown:** `{'ACTIVE' if guard.cfg.get('lockdown') else 'off'}`\n"
            f"**Join Burst:** `{guard.cfg.get('raid_join_count')} joins / {guard.cfg.get('raid_join_window_sec')}s` (timeout `{guard.cfg.get('raid_timeout_minutes')}m`)\n"
            f"**Nuke Action:** `{guard.cfg.get('nuke_action')}` | ChDel `{th.get('channel_delete')}` | RoleDel `{th.get('role_delete')}` | Ban `{th.get('member_ban')}` | Kick `{th.get('member_kick')}`\n"
            f"**Whitelisted IDs:** `{len(guard.cfg.get('whitelist', []))}`\n"
            f"**Saved Backups:** `{len(snaps)}` (latest: `{latest}`)",
            ephemeral=True,
        )

    @antiraid_group.command(name="toggle", description="Owner only: enable or disable anti-raid and anti-nuke")
    @app_commands.describe(enabled="Turn protection on (true) or off (false)")
    async def ar_toggle(interaction: discord.Interaction, enabled: bool) -> None:
        if not is_owner(interaction):
            await interaction.response.send_message("Only the server owner can toggle anti-raid.", ephemeral=True)
            return
        guard.cfg["enabled"] = enabled
        guard.save_cfg()
        await interaction.response.send_message(f"Anti-raid & anti-nuke is now **{'ENABLED' if enabled else 'DISABLED'}**.", ephemeral=True)

    @antiraid_group.command(name="lockdown", description="Manually enable or clear server lockdown")
    @app_commands.describe(active="True to lock down (highest verification + pause invites), false to unlock")
    async def ar_lockdown(interaction: discord.Interaction, active: bool) -> None:
        if not is_owner_or_admin(interaction) or interaction.guild is None:
            await interaction.response.send_message("Only admins or the server owner can control lockdown.", ephemeral=True)
            return
        await interaction.response.defer(ephemeral=True)
        await guard.set_lockdown(interaction.guild, active, f"Manual by {interaction.user}")
        await interaction.edit_original_response(content=f"Server lockdown is now **{'ACTIVE' if active else 'CLEARED'}**.")

    @antiraid_group.command(name="whitelist", description="Owner only: manage accounts exempt from anti-nuke")
    @app_commands.describe(action="add, remove, or list", user="User or bot to add/remove")
    @app_commands.choices(action=[
        app_commands.Choice(name="add", value="add"),
        app_commands.Choice(name="remove", value="remove"),
        app_commands.Choice(name="list", value="list"),
    ])
    async def ar_whitelist(interaction: discord.Interaction, action: app_commands.Choice[str], user: discord.User | None = None) -> None:
        if not is_owner(interaction):
            await interaction.response.send_message("Only the server owner can manage the anti-nuke whitelist.", ephemeral=True)
            return
        wl = [int(x) for x in guard.cfg.get("whitelist", []) if str(x).isdigit()]
        if action.value == "list":
            text = ", ".join(f"<@{uid}> (`{uid}`)" for uid in wl) if wl else "None (only server owner and bot are immune)."
            await interaction.response.send_message(f"**Anti-Nuke Whitelist:** {text}", ephemeral=True)
            return
        if user is None:
            await interaction.response.send_message("Pick a user to add or remove.", ephemeral=True)
            return
        if action.value == "add":
            if user.id not in wl:
                wl.append(user.id)
            guard.cfg["whitelist"] = wl
            guard.save_cfg()
            await interaction.response.send_message(f"Added {user.mention} to the anti-nuke whitelist.", ephemeral=True)
        else:
            wl = [uid for uid in wl if uid != user.id]
            guard.cfg["whitelist"] = wl
            guard.save_cfg()
            await interaction.response.send_message(f"Removed {user.mention} from the anti-nuke whitelist.", ephemeral=True)

    @antiraid_group.command(name="nukeaction", description="Owner only: choose ban or strip dangerous roles on nuke")
    @app_commands.choices(action=[
        app_commands.Choice(name="ban", value="ban"),
        app_commands.Choice(name="strip", value="strip"),
    ])
    async def ar_nuke_action(interaction: discord.Interaction, action: app_commands.Choice[str]) -> None:
        if not is_owner(interaction):
            await interaction.response.send_message("Only the server owner can change the anti-nuke action.", ephemeral=True)
            return
        guard.cfg["nuke_action"] = action.value
        guard.save_cfg()
        await interaction.response.send_message(f"Anti-nuke action set to **{action.value}**.", ephemeral=True)

    backup_group = app_commands.Group(name="backup", description="Save, list, and restore full server backups", guild_only=True)

    @backup_group.command(name="save", description="Save a full snapshot of roles, channels, and permissions")
    async def bk_save(interaction: discord.Interaction) -> None:
        if not is_owner_or_admin(interaction) or interaction.guild is None:
            await interaction.response.send_message("Only admins or the server owner can save a backup.", ephemeral=True)
            return
        await interaction.response.defer(ephemeral=True)
        try:
            path, snap = await guard.create_backup(interaction.guild, tag="manual", force=True)
            await interaction.edit_original_response(
                content=f"Backup saved: `{path.name}` (`{len(snap['roles'])}` roles, `{len(snap['channels'])}` channels, `{len(snap['bans'])}` bans)."
            )
        except Exception as e:
            await interaction.edit_original_response(content=f"Backup failed: {e}")

    @backup_group.command(name="list", description="List saved server backup snapshots")
    async def bk_list(interaction: discord.Interaction) -> None:
        if not is_owner_or_admin(interaction):
            await interaction.response.send_message("Only admins or the server owner can list backups.", ephemeral=True)
            return
        snaps = list_snapshots(guard.backup_dir, guild_id)[:10]
        if not snaps:
            await interaction.response.send_message("No backups saved yet. Run `/backup save`.", ephemeral=True)
            return
        lines = []
        for p in snaps:
            try:
                sz = p.stat().st_size
                lines.append(f"- `{p.name}` ({sz:,} bytes)")
            except OSError:
                lines.append(f"- `{p.name}`")
        await interaction.response.send_message("**Saved Backups (newest first):**\n" + "\n".join(lines), ephemeral=True)

    @backup_group.command(name="restore", description="Owner only: rebuild missing roles/channels from a backup")
    @app_commands.describe(snapshot="Filename from /backup list, or 'latest'", delete_extra="Also delete channels created after the backup")
    async def bk_restore(interaction: discord.Interaction, snapshot: str = "latest", delete_extra: bool = False) -> None:
        if not is_owner(interaction) or interaction.guild is None:
            await interaction.response.send_message("Only the server owner can restore a backup.", ephemeral=True)
            return
        path = resolve_snapshot(guard.backup_dir, guild_id, snapshot)
        if path is None:
            await interaction.response.send_message("Backup snapshot not found. Use `/backup list` or `latest`.", ephemeral=True)
            return
        await interaction.response.defer(ephemeral=True)
        try:
            report = await guard.restore_snapshot(interaction.guild, path, delete_extra=delete_extra)
            err_text = f"\n**Warnings ({len(report['errors'])}):** " + "; ".join(report["errors"][:5]) if report["errors"] else ""
            await interaction.edit_original_response(
                content=(
                    f"Restore complete from `{report['source']}`\n"
                    f"- Safety snapshot saved first: `{report['pre_backup']}`\n"
                    f"- Roles recreated: `{report['roles_created']}`\n"
                    f"- Categories recreated: `{report['categories_created']}`\n"
                    f"- Channels recreated: `{report['channels_created']}`\n"
                    f"- Permission overwrites restored: `{report['overwrites_restored']}`\n"
                    f"- Extra spam channels deleted: `{report['extra_deleted']}`{err_text}"
                )
            )
        except Exception as e:
            await interaction.edit_original_response(content=f"Restore failed: {e}")

    tree.add_command(antiraid_group, guild=guild_obj)
    tree.add_command(backup_group, guild=guild_obj)
