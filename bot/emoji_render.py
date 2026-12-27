"""Emoji and Discord Nitro custom emoji resolver for Retrora bot announcements."""
from __future__ import annotations

import logging
import re
from typing import Any

import aiohttp

log = logging.getLogger("retrora-bot.emoji")

CUSTOM_EMOJI_RE = re.compile(r"<(?P<anim>a?):(?P<name>[A-Za-z0-9_~]{1,32}):(?P<id>\d{15,22})>")
SHORTCODE_RE = re.compile(r"(?<![<\w]):([A-Za-z0-9_~]{2,32}):(?!\d{15,22}>)")

DISCORD_EMOJI_MAX_BYTES = 256 * 1024

UNICODE_SHORTCODES: dict[str, str] = {
    "100": "💯",
    "bell": "🔔",
    "bug": "🐛",
    "bulb": "💡",
    "calendar": "📅",
    "check": "✅",
    "checkmark": "✅",
    "christmas_tree": "🎄",
    "clap": "👏",
    "clock": "🕐",
    "confetti_ball": "🎊",
    "controller": "🎮",
    "cool": "😎",
    "crown": "👑",
    "cry": "😢",
    "exclamation": "❗",
    "eyes": "👀",
    "fire": "🔥",
    "flame": "🔥",
    "gift": "🎁",
    "globe": "🌐",
    "globe_with_meridians": "🌐",
    "hammer": "🔨",
    "heart": "❤️",
    "blue_heart": "💙",
    "purple_heart": "💜",
    "info": "ℹ️",
    "information_source": "ℹ️",
    "joy": "😂",
    "link": "🔗",
    "lock": "🔒",
    "loudspeaker": "📢",
    "mega": "📣",
    "new": "🆕",
    "ok": "👌",
    "ok_hand": "👌",
    "party": "🥳",
    "party_popper": "🎉",
    "partying_face": "🥳",
    "pin": "📌",
    "pushpin": "📌",
    "question": "❓",
    "rocket": "🚀",
    "rotating_light": "🚨",
    "saluting_face": "🫡",
    "santa": "🎅",
    "shield": "🛡️",
    "skull": "💀",
    "smile": "😄",
    "snowflake": "❄️",
    "sob": "😭",
    "sparkle": "✨",
    "sparkles": "✨",
    "star": "⭐",
    "star2": "🌟",
    "sunglasses": "😎",
    "tada": "🎉",
    "thinking": "🤔",
    "thumbsdown": "👎",
    "thumbsup": "👍",
    "trophy": "🏆",
    "unlock": "🔓",
    "video_game": "🎮",
    "warning": "⚠️",
    "wave": "👋",
    "white_check_mark": "✅",
    "wrench": "🔧",
    "x": "❌",
    "zap": "⚡",
}


def mirror_emoji_name(name: str, emoji_id: str) -> str:
    """Stable Discord-valid Application Emoji name unique per source emoji ID."""
    base = re.sub(r"[^A-Za-z0-9_]", "_", name).strip("_") or "emoji"
    suffix = emoji_id[-8:]
    max_base = 32 - 1 - len(suffix)
    return f"{base[:max_base]}_{suffix}"


def unescape_text(text: str) -> str:
    """Convert literal '\\n' sequences from slash command input into real newlines."""
    return text.replace("\\r\\n", "\n").replace("\\n", "\n")


async def _fetch_emoji_bytes(emoji_id: str, animated: bool) -> bytes | None:
    """Download a custom/Nitro emoji image from Discord's CDN within the 256 KiB upload limit."""
    candidates = []
    if animated:
        candidates = [
            f"https://cdn.discordapp.com/emojis/{emoji_id}.gif?size=128&quality=lossless",
            f"https://cdn.discordapp.com/emojis/{emoji_id}.gif?size=64&quality=lossless",
            f"https://cdn.discordapp.com/emojis/{emoji_id}.gif?size=48",
        ]
    else:
        candidates = [
            f"https://cdn.discordapp.com/emojis/{emoji_id}.png?size=128&quality=lossless",
            f"https://cdn.discordapp.com/emojis/{emoji_id}.png?size=64&quality=lossless",
            f"https://cdn.discordapp.com/emojis/{emoji_id}.png?size=48",
        ]
    timeout = aiohttp.ClientTimeout(total=5)
    async with aiohttp.ClientSession(timeout=timeout) as session:
        for url in candidates:
            try:
                async with session.get(url) as resp:
                    if resp.status != 200:
                        continue
                    data = await resp.read()
                    if 0 < len(data) <= DISCORD_EMOJI_MAX_BYTES:
                        return data
            except Exception as exc:
                log.warning("failed fetching emoji %s from %s: %s", emoji_id, url, exc)
    return None


def _format_emoji(emoji: Any) -> str:
    animated = bool(getattr(emoji, "animated", False))
    prefix = "a" if animated else ""
    return f"<{prefix}:{emoji.name}:{emoji.id}>"


async def _load_app_emojis(client: Any) -> list[Any]:
    if not hasattr(client, "fetch_application_emojis"):
        return []
    cached = getattr(client, "_retrora_app_emojis", None)
    if cached is not None:
        return list(cached)
    try:
        emojis = list(await client.fetch_application_emojis())
        setattr(client, "_retrora_app_emojis", emojis)
        return emojis
    except Exception as exc:
        log.warning("could not fetch application emojis: %s", exc)
        return []


def _build_lookup(guild: Any, client: Any, app_emojis: list[Any]) -> tuple[set[int], dict[str, str], dict[str, Any]]:
    known_ids: set[int] = set()
    by_name: dict[str, str] = {}
    app_by_name: dict[str, Any] = {}

    for em in app_emojis:
        known_ids.add(int(em.id))
        app_by_name[em.name.lower()] = em
        by_name.setdefault(em.name.lower(), _format_emoji(em))

    for em in getattr(client, "emojis", ()) or ():
        known_ids.add(int(em.id))
        by_name.setdefault(em.name.lower(), _format_emoji(em))

    if guild is not None:
        for em in getattr(guild, "emojis", ()) or ():
            known_ids.add(int(em.id))
            # Prefer current server's emoji on name collisions.
            by_name[em.name.lower()] = _format_emoji(em)

    return known_ids, by_name, app_by_name


async def resolve_emojis(client: Any, guild: Any, text: str) -> tuple[str, int, int]:
    """Resolve server emojis, plain `:shortcodes:`, and external Discord Nitro emojis.

    External Nitro emojis (`<:name:id>` / `<a:name:id>`) that the bot cannot directly access are
    mirrored once into Discord Application Emojis so they render inline (static or animated) in
    embeds and regular messages with no Nitro required.

    Returns `(rendered_text, mirrored_count, unresolved_count)`.
    """
    rendered = unescape_text(text)
    if ":" not in rendered:
        return rendered, 0, 0

    app_emojis = await _load_app_emojis(client)
    known_ids, by_name, app_by_name = _build_lookup(guild, client, app_emojis)
    mirrored = 0
    unresolved = 0
    replacements: dict[str, str] = {}

    # 1. Inspect every explicit custom/Nitro emoji tag first.
    for match in CUSTOM_EMOJI_RE.finditer(rendered):
        raw = match.group(0)
        if raw in replacements:
            continue
        animated = match.group("anim") == "a"
        name = match.group("name")
        emoji_id = match.group("id")
        if int(emoji_id) in known_ids:
            continue
        mirrored_name = mirror_emoji_name(name, emoji_id)
        existing = app_by_name.get(mirrored_name.lower())
        if existing is not None:
            replacements[raw] = _format_emoji(existing)
            continue
        if not hasattr(client, "create_application_emoji"):
            unresolved += 1
            continue
        image_bytes = await _fetch_emoji_bytes(emoji_id, animated)
        if not image_bytes:
            unresolved += 1
            continue
        try:
            created = await client.create_application_emoji(name=mirrored_name, image=image_bytes)
            app_emojis.append(created)
            setattr(client, "_retrora_app_emojis", app_emojis)
            known_ids.add(int(created.id))
            app_by_name[created.name.lower()] = created
            by_name.setdefault(name.lower(), _format_emoji(created))
            replacements[raw] = _format_emoji(created)
            mirrored += 1
            log.info("mirrored Nitro emoji %s -> %s", raw, replacements[raw])
        except Exception as exc:
            log.warning("failed mirroring emoji %s as %s: %s", raw, mirrored_name, exc)
            unresolved += 1

    # Protect already-resolved explicit `<a?:name:id>` tokens before scanning plain `:shortcodes:`.
    placeholders: dict[str, str] = {}

    def _protect(match: re.Match[str]) -> str:
        raw = match.group(0)
        final = replacements.get(raw, raw)
        key = f"\x00EM{len(placeholders)}\x00"
        placeholders[key] = final
        return key

    protected = CUSTOM_EMOJI_RE.sub(_protect, rendered)

    # 2. Resolve plain `:shortcode:` text using guild/bot/app emojis, then common Unicode map.
    def _replace_shortcode(match: re.Match[str]) -> str:
        name = match.group(1)
        lower = name.lower()
        if lower in by_name:
            return by_name[lower]
        if lower in UNICODE_SHORTCODES:
            return UNICODE_SHORTCODES[lower]
        return match.group(0)

    resolved = SHORTCODE_RE.sub(_replace_shortcode, protected)
    for key, val in placeholders.items():
        resolved = resolved.replace(key, val)

    return resolved, mirrored, unresolved
