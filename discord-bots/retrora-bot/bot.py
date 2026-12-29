"""Retrora's Discord bot.

* Receives the game's in-game Send Feedback (the Retrora server POSTs it to /feedback) and posts it
  into an existing #feedback channel.
* /serveruptime: which Retrora services are up right now. The same information is kept live in the
  configured server uptime channel.
* Leaves every server except the one in GUILD_ID.

Configuration comes from the environment (or a .env file next to this file, see .env.example):
    DISCORD_TOKEN      bot token (required)
    FEEDBACK_SECRET    the shared secret the Retrora server sends as `Authorization: Bearer ...` (required)
    GUILD_ID           the only server the bot stays in (default 1556811292696641536)
    FEEDBACK_HOST      address the feedback listener binds to (default 127.0.0.1)
    FEEDBACK_PORT      its port (default 8470)
    RETRORA_CHECKS     comma list of "Name:host:port" to show in /serveruptime (default Europe:127.0.0.1:8444,Account:127.0.0.1:8443)
    WEBSITE_URLS       comma list of what /website replies with (default https://retrora.org,https://retrora.lol)
    DONATE_URL         what /donate replies with (default https://paypal.me/hitboyxx23)
    UPDATES_CHANNEL_ID the channel /update posts to (default 1556921190868844557)
    MEMBERS_INTENT     1 to see members (needs "Server Members Intent" on in the developer portal): bots joining get the
                       Bots role, and the stats show humans and bots separately (default off)

Commands: /serveruptime, /website, /donate, /invites, /serverinfo and /poll are for everyone; /mute and /unmute are for staff;
/announce and /update are administrators only (both take an optional role to ping instead of @everyone, and an optional
attachment). The server stats voice channels auto-refresh every 5 minutes on their own; there is no command to force it.
"""
import asyncio
import hmac
import json
import os
import tempfile
import time
import uuid
from datetime import timedelta
from pathlib import Path

import discord
from aiohttp import web
from discord import app_commands
from discord.ext import tasks

import account_link
import antiraid
import community
import emoji_render
import giveaways
import serverkit


def load_env() -> None:
    env = Path(__file__).with_name(".env")
    if not env.is_file():
        return
    for line in env.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#") and "=" in line:
            key, value = line.split("=", 1)
            os.environ.setdefault(key.strip(), value.strip().strip('"').strip("'"))


load_env()

TOKEN = os.environ.get("DISCORD_TOKEN", "")
SECRET = os.environ.get("FEEDBACK_SECRET", "")
GUILD_ID = int(os.environ.get("GUILD_ID", "1556811292696641536"))
HOST = os.environ.get("FEEDBACK_HOST", "127.0.0.1")
PORT = int(os.environ.get("FEEDBACK_PORT", "8470"))


def parse_poll_hours(hours: int, duration: str = "") -> int:
    text = duration.strip().lower()
    if not text:
        total_hours = hours
    elif text.isdigit():
        total_hours = int(text)
    else:
        import re
        tokens = re.findall(r"(\d+)\s*([hdw])", text)
        rebuilt = "".join(f"{amount}{unit}" for amount, unit in tokens)
        if not tokens or rebuilt != re.sub(r"\s+", "", text):
            raise ValueError("Use a poll duration like 6h, 2d, or 1w (1 hour to 32 days).")
        multipliers = {"h": 1, "d": 24, "w": 168}
        total_hours = sum(int(amount) * multipliers[unit] for amount, unit in tokens)
    if not 1 <= total_hours <= 768:
        raise ValueError("Poll duration must be between 1 hour and 32 days (768 hours).")
    return total_hours


def build_poll(question: str, answers: tuple[str, ...], hours: int, multiple: bool) -> discord.Poll:
    question = question.strip()
    options = [answer.strip() for answer in answers if answer.strip()]
    if not 1 <= len(question) <= 300:
        raise ValueError("Enter a question of 1–300 characters.")
    if len(options) < 2:
        raise ValueError("Enter at least two answers.")
    if len(options) > 10:
        raise ValueError("A poll can have at most 10 answers.")
    if any(len(option) > 55 for option in options):
        raise ValueError("Each answer must be at most 55 characters.")
    if len({option.casefold() for option in options}) != len(options):
        raise ValueError("Give each answer different text.")
    if not 1 <= hours <= 768:
        raise ValueError("Poll duration must be between 1 hour and 32 days (768 hours).")
    poll = discord.Poll(question, duration=timedelta(hours=hours), multiple=multiple)
    for option in options:
        poll.add_answer(text=option)
    return poll


def parse_checks(raw: str) -> list[tuple[str, str, int]]:
    """Parses 'Name:host:port,Name:host:port'; a bare 'host:port' is named after its host."""
    out = []
    for entry in raw.split(","):
        entry = entry.strip()
        if not entry:
            continue
        parts = entry.rsplit(":", 2) if entry.count(":") >= 2 else entry.split(":", 1)
        if len(parts) == 3:
            name, host, port = parts
        else:
            host, port = parts
            name = host
        out.append((name.strip(), host.strip() or "127.0.0.1", int(port)))
    return out


# "Europe" is the one VPS the game server runs on; "Account" is the login/profile API on the same box.
CHECKS = parse_checks(os.environ.get("RETRORA_CHECKS", "Europe:127.0.0.1:8444,Account:127.0.0.1:8443"))
CHANNEL_NAME = "feedback"
# Where up/down changes are announced. Its own channel rather than #announcements, because
# "the Fortnite server went down for 40 seconds and came back" is not an announcement - it is
# a log, and mixing the two means the one channel people actually read is full of noise.
UPTIME_CHANNEL_NAME = "server uptime"
UPTIME_CHANNEL_ID = 1558849445804908546
UPDATES_CHANNEL_ID = int(os.environ.get("UPDATES_CHANNEL_ID", "1556921190868844557"))
UPTIME_STATE_FILE = Path(os.environ.get("UPTIME_STATE_FILE", Path(__file__).with_name("uptime-state.json")))
GIVEAWAYS_STATE_FILE = Path(os.environ.get("GIVEAWAYS_STATE_FILE", Path(__file__).with_name("giveaways-state.json")))


def same_name(a: str, b: str) -> bool:
    """Whether two channel names are the same name.

    Needed because **Discord rewrites the name a channel is created with**: `"server uptime"`
    comes back as `server-uptime`, lower-cased with the space turned into a dash. A matcher that
    compares the string it asked for with the string Discord stored therefore never matches, and
    a "find it or create it" helper creates a fresh channel every single time it runs. That is not
    a hypothesis - it happened on the first deployment of this, which left two channels.

    Both sides are reduced with `serverkit.name_key`: undo double-struck styling, lowercase, keep
    letters and digits only. That matches `"server stats"` to `📊・𝕤𝕖𝕣𝕧𝕖𝕣-𝕤𝕥𝕒𝕥𝕤` and to the
    spaced fancy form the old exact-match lookup used.
    """
    return serverkit.name_key(a) == serverkit.name_key(b)
WEBSITE_URLS = [u.strip() for u in os.environ.get("WEBSITE_URLS", "https://retrora.org,https://retrora.lol").split(",") if u.strip()]
DONATE_URL = os.environ.get("DONATE_URL", "https://paypal.me/hitboyxx23")
# Members and invites are needed for the welcome/goodbye messages and the invite tracker, so the intent is on by default (turn it
# on in the developer portal: Bot -> Server Members Intent). If it is not on yet the bot starts without it (see main()).
MEMBERS_INTENT = os.environ.get("MEMBERS_INTENT", "1") != "0"
COLOURS = {"bug": 0xE74C3C, "comment": 0x3498DB, "player": 0xF1C40F}

STARTED = time.time()


def human(seconds: float) -> str:
    seconds = int(seconds)
    days, rest = divmod(seconds, 86400)
    hours, rest = divmod(rest, 3600)
    minutes, secs = divmod(rest, 60)
    parts = [f"{days}d" if days else "", f"{hours}h" if hours or days else "", f"{minutes}m", f"{secs}s"]
    return " ".join(p for p in parts if p)


def uptime_embed(service_status: dict[str, tuple[bool, float]], now: float) -> discord.Embed:
    lines = []
    up = 0
    for name, _, _ in CHECKS:
        state = service_status.get(name)
        if state is None:
            lines.append(f"\U0001f7e1 **{name}** server checking...")
            continue
        ok, since = state
        if ok:
            up += 1
        mark = "[\U0001f7e2](https://discord.com/assets/2d6d478121939bde.svg)" if ok else "\U0001f534"
        label = "up" if ok else "down"
        lines.append(f"{mark} **{name}** server {label} ({human(max(0, now - since))})")
    lines.append("*More servers coming soon.*")
    colour = 0x3EC28F if CHECKS and up == len(CHECKS) else 0xE0536A
    return discord.Embed(title="Server uptime", description="\n".join(lines), colour=colour)


def observe_service_checks(
    previous: dict[str, tuple[bool, float]],
    checks: list[tuple[str, bool]],
    now: float,
) -> tuple[dict[str, tuple[bool, float]], list[dict[str, object]]]:
    current = dict(previous)
    events = []
    for name, ok in checks:
        prior = current.get(name)
        if prior is None:
            current[name] = (ok, now)
        elif prior[0] != ok:
            events.append({"id": uuid.uuid4().hex, "name": name, "up": ok, "duration": human(max(0, now - prior[1]))})
            current[name] = (ok, now)
    return current, events


def load_uptime_state(path: Path) -> tuple[dict[str, tuple[bool, float]], list[dict[str, object]], int | None]:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        services = {
            str(name): (bool(value["up"]), float(value["since"]))
            for name, value in raw.get("services", {}).items()
            if isinstance(value, dict) and isinstance(value.get("up"), bool) and isinstance(value.get("since"), (int, float))
        }
        pending = [
            event for event in raw.get("pending", [])
            if isinstance(event, dict) and isinstance(event.get("id"), str) and isinstance(event.get("name"), str)
            and isinstance(event.get("up"), bool) and isinstance(event.get("duration"), str)
        ]
        message_id = raw.get("status_message_id")
        return services, pending, message_id if isinstance(message_id, int) else None
    except (OSError, ValueError, TypeError, AttributeError):
        return {}, [], None


def save_uptime_state(
    path: Path,
    service_status: dict[str, tuple[bool, float]],
    pending_events: list[dict[str, object]],
    status_message_id: int | None,
) -> None:
    document = {
        "services": {name: {"up": ok, "since": since} for name, (ok, since) in service_status.items()},
        "pending": pending_events,
        "status_message_id": status_message_id,
    }
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary_path = tempfile.mkstemp(prefix=f"{path.name}.", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as output:
            json.dump(document, output, separators=(",", ":"))
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary_path, path)
    finally:
        if os.path.exists(temporary_path):
            os.unlink(temporary_path)


async def post_with_ping(
    interaction: discord.Interaction,
    target: discord.TextChannel,
    kind: str,
    message: str,
    role: discord.Role | None,
    ping_everyone: bool,
    media: discord.Attachment | None,
) -> None:
    """Posts `message` as an embed to `target`, with an optional role ping (taking priority over @everyone) and an
    optional attachment re-uploaded alongside it. Shared by /announce and /update."""
    if not interaction.response.is_done():
        await interaction.response.defer(ephemeral=True)
    rendered, mirrored, unresolved = await emoji_render.resolve_emojis(interaction.client, target.guild, message)
    embed = discord.Embed(description=rendered, colour=0x5865F2, timestamp=discord.utils.utcnow())
    embed.set_author(name=f"{kind} from {interaction.user.display_name}", icon_url=interaction.user.display_avatar.url)
    content = role.mention if role is not None else ("@everyone" if ping_everyone else None)
    allowed = discord.AllowedMentions(everyone=ping_everyone and role is None, roles=[role] if role is not None else [])
    file = await media.to_file() if media is not None else None
    if file is not None:
        embed.set_image(url=f"attachment://{file.filename}")
    await target.send(content=content, embed=embed, file=file, allowed_mentions=allowed)
    notes = []
    if mirrored:
        notes.append(f"rendered {mirrored} Nitro emoji(s)")
    if unresolved:
        notes.append(f"{unresolved} external emoji(s) could not be mirrored")
    me = target.guild.me if target.guild is not None else None
    if me is not None and not target.permissions_for(me).use_external_emojis:
        notes.append("enable **Use External Emojis** for the bot role if custom emojis look like text")
    suffix = f" ({'; '.join(notes)})" if notes else ""
    await interaction.followup.send(f"Posted in {target.mention}.{suffix}", ephemeral=True)


def clean_feedback(raw: object) -> dict | None:
    """The fields the Retrora server sends, trimmed to what Discord allows; None if it is not feedback."""
    if not isinstance(raw, dict):
        return None
    out = {k: str(raw.get(k, "")).strip() for k in ("player", "category", "message", "build")}
    if not out["message"]:
        return None
    out["player"] = out["player"][:80] or "unknown"
    out["category"] = out["category"][:20] or "Comment"
    out["build"] = out["build"][:80]
    out["message"] = out["message"][:3900]
    return out


class RetroraBot(discord.Client):
    def __init__(self) -> None:
        intents = discord.Intents.default()
        intents.members = MEMBERS_INTENT
        super().__init__(intents=intents)
        self.tree = app_commands.CommandTree(self)
        self.runner: web.AppRunner | None = None
        self.invites = community.InviteTracker()
        self.stats_dirty = True
        self.stats_last_refresh = 0.0
        state = load_uptime_state(UPTIME_STATE_FILE)
        self.service_status, self.pending_uptime_events = state[0], state[1]
        # The live status card in #server uptime, edited in place rather than re-sent.
        self.status_message_id: int | None = state[2]
        self.giveaways: giveaways.GiveawayManager | None = None
        self.antiraid = antiraid.AntiRaidGuard(self, GUILD_ID, Path(__file__).parent)

    async def setup_hook(self) -> None:
        @self.tree.command(name="serveruptime", description="Whether the Retrora servers are up, and for how long")
        async def serveruptime(interaction: discord.Interaction) -> None:
            await interaction.response.send_message(embed=uptime_embed(self.service_status, time.time()))

        @self.tree.command(name="website", description="Retrora's website")
        async def website(interaction: discord.Interaction) -> None:
            await interaction.response.send_message(" or ".join(WEBSITE_URLS))

        @self.tree.command(name="donate", description="Support Retrora")
        async def donate(interaction: discord.Interaction) -> None:
            await interaction.response.send_message(f"Retrora is free. If you want to support it: {DONATE_URL}")

        self.add_view(community.TicketPanel())
        self.add_view(community.TicketClose())
        self.giveaways = giveaways.install(self, self.tree, GIVEAWAYS_STATE_FILE)
        admin_only = app_commands.default_permissions(administrator=True)

        @self.tree.command(name="invites", description="How many people someone has invited")
        @app_commands.guild_only()
        async def invites(interaction: discord.Interaction, member: discord.Member | None = None) -> None:
            target = member or interaction.user
            joined, left = community.InviteTracker.counts(target.id)
            await interaction.response.send_message(f"**{target.display_name}** has invited **{joined}** people ({left} left, {joined - left} still here).")

        @self.tree.command(name="serverinfo", description="Member count, boosts, channels and roles right now")
        @app_commands.guild_only()
        async def serverinfo(interaction: discord.Interaction) -> None:
            guild = interaction.guild
            lines = self.guild_stats(guild)
            embed = discord.Embed(title=guild.name, colour=0x5865F2, description="\n".join(lines))
            if guild.icon:
                embed.set_thumbnail(url=guild.icon.url)
            await interaction.response.send_message(embed=embed)

        @self.tree.command(name="mute", description="Give someone the Muted role so they cannot speak")
        @app_commands.describe(member="Who to mute", reason="Why (shown in the mod log channel, if there is one)")
        @app_commands.guild_only()
        async def mute(interaction: discord.Interaction, member: discord.Member, reason: str = "") -> None:
            if not community.is_staff(interaction.user):
                await interaction.response.send_message("Staff only.", ephemeral=True)
                return
            role = discord.utils.get(interaction.guild.roles, name="Muted")
            if role is None:
                await interaction.response.send_message("No **Muted** role in this server.", ephemeral=True)
                return
            await member.add_roles(role, reason=f"/mute by {interaction.user}: {reason}" if reason else f"/mute by {interaction.user}")
            await interaction.response.send_message(f"🔇 Muted {member.mention}." + (f" Reason: {reason}" if reason else ""))
            log = community.channel_like(interaction.guild, "mod log")
            if isinstance(log, discord.TextChannel):
                await log.send(f"{interaction.user.mention} muted {member.mention}." + (f" Reason: {reason}" if reason else ""),
                               allowed_mentions=discord.AllowedMentions.none())

        @self.tree.command(name="unmute", description="Remove the Muted role from someone")
        @app_commands.guild_only()
        async def unmute(interaction: discord.Interaction, member: discord.Member) -> None:
            if not community.is_staff(interaction.user):
                await interaction.response.send_message("Staff only.", ephemeral=True)
                return
            role = discord.utils.get(interaction.guild.roles, name="Muted")
            if role is None or role not in member.roles:
                await interaction.response.send_message(f"{member.mention} is not muted.", ephemeral=True)
                return
            await member.remove_roles(role, reason=f"/unmute by {interaction.user}")
            await interaction.response.send_message(f"🔊 Unmuted {member.mention}.")

        @self.tree.command(name="announce", description="Post an announcement to #announcements")
        @app_commands.describe(message="The announcement text", role="Ping this role instead of @everyone (optional)",
                               ping_everyone="Mention @everyone (default off; ignored if role is set)",
                               media="A screenshot, clip or file to attach (optional)")
        @admin_only
        @app_commands.guild_only()
        async def announce(interaction: discord.Interaction, message: str, role: discord.Role | None = None,
                           ping_everyone: bool = False, media: discord.Attachment | None = None) -> None:
            if not interaction.response.is_done():
                await interaction.response.defer(ephemeral=True)
            if not interaction.user.guild_permissions.administrator:
                await interaction.followup.send("Administrators only.", ephemeral=True)
                return
            target = community.channel_like(interaction.guild, "announcements")
            if not isinstance(target, discord.TextChannel):
                await interaction.followup.send("No **announcements** channel in this server.", ephemeral=True)
                return
            await post_with_ping(interaction, target, "Announcement", message, role, ping_everyone, media)

        @self.tree.command(name="update", description="Post an update or changelog to the updates channel")
        @app_commands.describe(message="The update text", role="Ping this role instead of @everyone (optional)",
                               ping_everyone="Mention @everyone (default off; ignored if role is set)",
                               media="A screenshot, clip or file to attach (optional)")
        @admin_only
        @app_commands.guild_only()
        async def update(interaction: discord.Interaction, message: str, role: discord.Role | None = None,
                         ping_everyone: bool = False, media: discord.Attachment | None = None) -> None:
            if not interaction.response.is_done():
                await interaction.response.defer(ephemeral=True)
            if not interaction.user.guild_permissions.administrator:
                await interaction.followup.send("Administrators only.", ephemeral=True)
                return
            target = await self.updates_channel(interaction.guild)
            if target is None:
                await interaction.followup.send(f"Could not reach the updates channel ({UPDATES_CHANNEL_ID}).", ephemeral=True)
                return
            await post_with_ping(interaction, target, "Update", message, role, ping_everyone, media)

        @self.tree.command(name="poll", description="Post a timed poll with live results")
        @app_commands.describe(question="What you're asking", option1="First choice", option2="Second choice",
                               option3="Third choice (optional)", option4="Fourth choice (optional)",
                               option5="Fifth choice (optional)", option6="Sixth choice (optional)",
                               option7="Seventh choice (optional)", option8="Eighth choice (optional)",
                               option9="Ninth choice (optional)", option10="Tenth choice (optional)",
                               hours="Hours to vote (1-768, default 24)",
                               duration="Optional duration such as 6h, 2d, or 1w (overrides hours)",
                               multiple="Allow voters to select more than one answer",
                               channel="Channel to post the poll in (optional)",
                               role="Role to ping when posting the poll (optional)")
        @app_commands.guild_only()
        async def poll(interaction: discord.Interaction, question: app_commands.Range[str, 1, 300],
                       option1: app_commands.Range[str, 1, 55], option2: app_commands.Range[str, 1, 55],
                       option3: app_commands.Range[str, 1, 55] = "", option4: app_commands.Range[str, 1, 55] = "",
                       option5: app_commands.Range[str, 1, 55] = "", option6: app_commands.Range[str, 1, 55] = "",
                       option7: app_commands.Range[str, 1, 55] = "", option8: app_commands.Range[str, 1, 55] = "",
                       option9: app_commands.Range[str, 1, 55] = "", option10: app_commands.Range[str, 1, 55] = "",
                       hours: app_commands.Range[int, 1, 768] = 24, duration: str = "",
                       multiple: bool = False, channel: discord.TextChannel | None = None,
                       role: discord.Role | None = None) -> None:
            target = channel if channel is not None else interaction.channel
            if channel is not None:
                user_perms = target.permissions_for(interaction.user)
                bot_member = interaction.guild.me if interaction.guild is not None else None
                bot_perms = target.permissions_for(bot_member) if bot_member is not None else interaction.app_permissions
            else:
                user_perms = interaction.permissions
                bot_perms = interaction.app_permissions
            if not user_perms.send_polls:
                await interaction.response.send_message("You need Create Polls permission in that channel.", ephemeral=True)
                return
            if not isinstance(target, discord.abc.Messageable) or not bot_perms.send_polls:
                await interaction.response.send_message("I can't post polls in that channel.", ephemeral=True)
                return
            try:
                resolved_hours = parse_poll_hours(hours, duration)
                vote = build_poll(
                    question,
                    (option1, option2, option3, option4, option5, option6, option7, option8, option9, option10),
                    resolved_hours,
                    multiple,
                )
            except ValueError as error:
                await interaction.response.send_message(str(error), ephemeral=True)
                return
            await interaction.response.defer(ephemeral=True, thinking=True)
            send_kwargs: dict[str, object] = {
                "poll": vote,
                "allowed_mentions": (
                    discord.AllowedMentions(everyone=False, users=False, roles=[role], replied_user=False)
                    if role is not None
                    else discord.AllowedMentions.none()
                ),
            }
            if role is not None:
                send_kwargs["content"] = role.mention
            try:
                message = await target.send(**send_kwargs)
            except discord.Forbidden:
                await interaction.edit_original_response(content="I don't have permission to post polls here.")
                return
            except discord.HTTPException:
                await interaction.edit_original_response(content="Discord couldn't post the poll. Try again in a moment.")
                return
            await interaction.edit_original_response(content=f"Poll posted: {message.jump_url}")

        if os.environ.get("RETRORA_ACCOUNT_LINK_COMMAND") == "1":
            endpoint, credential = account_link.sidecar_settings(os.environ, SECRET)
            account_link.install(self.tree, GUILD_ID, credential, enabled=True, endpoint=endpoint)
        # Application registration binds views and commands only; never creates Discord structure.
        team_config_path = Path(__file__).with_name("team_application_config.json")
        if team_config_path.is_file():
            import team_application_ui
            from team_applications import TeamApplications
            team_config = json.loads(team_config_path.read_text(encoding="utf-8"))
            store_path = Path(team_config.pop("database"))
            config = team_application_ui.Config(**team_config)
            if config.guild_id != GUILD_ID:
                raise RuntimeError("Team applications are scoped to the configured Retrora guild")
            self.team_ux = team_application_ui.install(self, TeamApplications(store_path), config)
        antiraid.install_commands(self.tree, self.antiraid, GUILD_ID)
        guild = discord.Object(id=GUILD_ID)
        self.tree.copy_global_to(guild=guild)
        synced_commands = await self.tree.sync(guild=guild)
        print("synced application commands: " + ", ".join(command.name for command in synced_commands))

        app = web.Application(client_max_size=256 * 1024)
        app.router.add_post("/feedback", self.handle_feedback)
        app.router.add_get("/health", lambda request: web.json_response({"ok": True, "uptime": int(time.time() - STARTED)}))
        self.runner = web.AppRunner(app)
        await self.runner.setup()
        await web.TCPSite(self.runner, HOST, PORT).start()
        print(f"feedback listener on http://{HOST}:{PORT}/feedback")

    async def on_ready(self) -> None:
        print(f"logged in as {self.user} ({self.user.id})")
        for guild in list(self.guilds):
            if guild.id != GUILD_ID:
                print(f"leaving {guild.name} ({guild.id})")
                await guild.leave()
        guild = self.get_guild(GUILD_ID)
        if guild:
            await self.uptime_channel(guild)
            await self.invites.prime(guild)
            await self.sync_all_boosters(guild)
        if not self.stats_loop.is_running():
            self.stats_loop.start()
        if not self.monitor_loop.is_running():
            self.monitor_loop.start()
        if not self.giveaway_loop.is_running():
            self.giveaway_loop.start()
        if not self.backup_loop.is_running():
            self.backup_loop.start()

    @tasks.loop(hours=6)
    async def backup_loop(self) -> None:
        guild = self.get_guild(GUILD_ID)
        if guild is None:
            return
        try:
            path, snap = await self.antiraid.create_backup(guild, tag="auto")
            print(f"auto backup saved: {path.name} ({len(snap['roles'])} roles, {len(snap['channels'])} channels)")
        except RuntimeError as e:
            print(f"auto backup skipped: {e}")
        except Exception as e:
            print(f"auto backup failed: {e}")

    @backup_loop.before_loop
    async def _before_backup_loop(self) -> None:
        await self.wait_until_ready()

    async def on_guild_channel_delete(self, channel: discord.abc.GuildChannel) -> None:
        await self.antiraid.handle_audit_event(channel.guild, "channel_delete", discord.AuditLogAction.channel_delete, channel.id)

    async def on_guild_channel_create(self, channel: discord.abc.GuildChannel) -> None:
        await self.antiraid.handle_audit_event(channel.guild, "channel_create", discord.AuditLogAction.channel_create, channel.id)

    async def on_guild_role_delete(self, role: discord.Role) -> None:
        await self.antiraid.handle_audit_event(role.guild, "role_delete", discord.AuditLogAction.role_delete, role.id)

    async def on_guild_role_create(self, role: discord.Role) -> None:
        await self.antiraid.handle_audit_event(role.guild, "role_create", discord.AuditLogAction.role_create, role.id)

    async def on_member_ban(self, guild: discord.Guild, user: discord.User | discord.Member) -> None:
        await self.antiraid.handle_audit_event(guild, "member_ban", discord.AuditLogAction.ban, user.id)

    async def on_webhooks_update(self, channel: discord.abc.GuildChannel) -> None:
        await self.antiraid.handle_audit_event(channel.guild, "webhook_create", discord.AuditLogAction.webhook_create, None)

    async def on_guild_join(self, guild: discord.Guild) -> None:
        if guild.id != GUILD_ID:
            print(f"left {guild.name} ({guild.id}): not the allowed server")
            await guild.leave()
        else:
            await self.uptime_channel(guild)

    async def feedback_channel(self, guild: discord.Guild) -> discord.TextChannel | None:
        styled = serverkit.fancy(CHANNEL_NAME)
        return next((c for c in guild.text_channels if c.name == CHANNEL_NAME or c.name.endswith(styled)), None)

    async def uptime_channel(self, guild: discord.Guild) -> discord.TextChannel | None:
        return await self.channel_by_id(UPTIME_CHANNEL_ID, guild)

    async def updates_channel(self, guild: discord.Guild) -> discord.TextChannel | None:
        return await self.channel_by_id(UPDATES_CHANNEL_ID, guild)

    async def channel_by_id(self, channel_id: int, guild: discord.Guild) -> discord.TextChannel | None:
        existing = guild.get_channel(channel_id)
        if isinstance(existing, discord.TextChannel):
            return existing
        try:
            existing = await self.fetch_channel(channel_id)
        except discord.HTTPException as e:
            print(f"could not access channel {channel_id}: {e}")
            return None
        return existing if isinstance(existing, discord.TextChannel) and existing.guild.id == guild.id else None

    def guild_stats(self, guild: discord.Guild) -> list[str]:
        bots = sum(1 for member in guild.members if member.bot) if self.intents.members and guild.chunked else None
        return serverkit.stats_lines(guild.member_count or 0, guild.premium_subscription_count or 0,
                                     len(guild.text_channels), len(guild.voice_channels), len(guild.roles), bots)

    async def update_stats(self, guild: discord.Guild) -> None:
        _, plain = serverkit.STATS_CATEGORY
        category = next((c for c in guild.categories if same_name(c.name, plain)), None)
        if category is None:
            print(f"stats update skipped: no category matching {plain!r}")
            return
        lines = self.guild_stats(guild)
        by_label = {serverkit.stats_label(v.name): v for v in category.voice_channels}
        for current_name, new_name in serverkit.planned_stats_edits([v.name for v in category.voice_channels], lines):
            voice = by_label.get(serverkit.stats_label(current_name))
            if voice is not None and voice.name != new_name:
                await voice.edit(name=new_name, reason="Retrora stats")
        for line in lines:
            if serverkit.stats_label(line) not in by_label:
                print(f"stats update: no voice channel for {line.split(':', 1)[0]}")

    @tasks.loop(seconds=15)
    async def giveaway_loop(self) -> None:
        if self.giveaways is None:
            return
        await self.giveaways.process_due(self)

    @tasks.loop(seconds=15)
    async def stats_loop(self) -> None:
        guild = self.get_guild(GUILD_ID)
        now = time.monotonic()
        if guild is None or (not self.stats_dirty and now - self.stats_last_refresh < 300):
            return
        self.stats_dirty = False
        self.stats_last_refresh = now
        try:
            await self.update_stats(guild)
        except discord.HTTPException as e:
            print(f"stats update failed: {e}")

    @tasks.loop(minutes=1)
    async def monitor_loop(self) -> None:
        observations = []
        for name, host, port in CHECKS:
            observations.append((name, await tcp_up(host, port)))
        self.service_status, events = observe_service_checks(self.service_status, observations, time.time())
        self.pending_uptime_events.extend(events)
        save_uptime_state(UPTIME_STATE_FILE, self.service_status, self.pending_uptime_events, self.status_message_id)

        guild = self.get_guild(GUILD_ID)
        target = await self.uptime_channel(guild) if guild else None

        if not isinstance(target, discord.TextChannel):
            return

        while self.pending_uptime_events:
            event = self.pending_uptime_events[0]
            name = str(event["name"])
            ok = bool(event["up"])
            was_for = str(event["duration"])
            mark = "\U0001f7e2 UP" if ok else "\U0001f534 DOWN"
            colour = 0x3EC28F if ok else 0xE0536A
            other = "was down for" if ok else "was up for"
            em = discord.Embed(
                title=f"{name} server is {mark}",
                description=f"It {other} {was_for}." if was_for else "Checked for the first time.",
                colour=colour,
                timestamp=discord.utils.utcnow(),
            )
            try:
                await target.send(
                    content="@everyone",
                    embed=em,
                    allowed_mentions=discord.AllowedMentions(everyone=True),
                )
                self.pending_uptime_events.pop(0)
                save_uptime_state(UPTIME_STATE_FILE, self.service_status, self.pending_uptime_events, self.status_message_id)
            except discord.HTTPException as e:
                print(f"could not announce {name} status change: {e}")
                break

        card = uptime_embed(self.service_status, time.time())

        if self.status_message_id is not None:
            try:
                await target.get_partial_message(self.status_message_id).edit(embed=card)
            except discord.NotFound:
                self.status_message_id = None
            except discord.HTTPException as e:
                print(f"could not update the status card: {e}")
                return
        if self.status_message_id is None:
            try:
                self.status_message_id = (await target.send(embed=card)).id
            except discord.HTTPException as e:
                print(f"could not post the status card: {e}")
        save_uptime_state(UPTIME_STATE_FILE, self.service_status, self.pending_uptime_events, self.status_message_id)

    async def on_member_join(self, member: discord.Member) -> None:
        if member.guild.id != GUILD_ID:
            return
        if await self.antiraid.handle_member_join(member):
            return
        self.stats_dirty = True
        names = {"Bots" if member.bot else "Member"}
        for role in member.guild.roles:
            if role.name in names:
                try:
                    await member.add_roles(role, reason="Retrora auto role")
                except discord.HTTPException:
                    pass
        if member.bot:
            chan = community.channel_like(member.guild, "bots-setup")
            if isinstance(chan, discord.TextChannel):
                await chan.send(f"{member.mention} joined and got the **Bots** role. Set it up with its own commands or dashboard.")
            return
        invited_by = None
        used = await self.invites.who_invited(member.guild, member)
        if used:
            code, inviter_id = used
            inviter = member.guild.get_member(inviter_id)
            invited_by = str(inviter or inviter_id or "unknown")
            log = community.channel_like(member.guild, "invite-log")
            if isinstance(log, discord.TextChannel):
                joined, left = community.InviteTracker.counts(inviter_id)
                await log.send(f"{member.mention} joined with invite `{code}` from **{invited_by}** ({joined} joined, {left} left).",
                               allowed_mentions=discord.AllowedMentions.none())
        await community.welcome(member, invited_by)

    async def sync_booster_role(self, member: discord.Member) -> bool:
        role = next((r for r in member.guild.roles if r.name.lower() == "booster"), None)
        if role is None:
            return False
        is_boosting = member.premium_since is not None
        has_role = role in member.roles
        if is_boosting and not has_role:
            try:
                await member.add_roles(role, reason="Retrora server booster")
                return True
            except discord.HTTPException:
                return False
        if not is_boosting and has_role:
            try:
                await member.remove_roles(role, reason="Retrora server boost ended")
                return True
            except discord.HTTPException:
                return False
        return False

    async def sync_all_boosters(self, guild: discord.Guild) -> None:
        seen: set[int] = set()
        for member in list(guild.premium_subscribers):
            seen.add(member.id)
            await self.sync_booster_role(member)
        role = next((r for r in guild.roles if r.name.lower() == "booster"), None)
        if role is not None:
            for member in list(role.members):
                if member.id not in seen:
                    await self.sync_booster_role(member)

    async def on_member_update(self, before: discord.Member, after: discord.Member) -> None:
        if after.guild.id != GUILD_ID:
            return
        if before.premium_since != after.premium_since:
            self.stats_dirty = True
            await self.sync_booster_role(after)

    async def on_member_remove(self, member: discord.Member) -> None:
        if member.guild.id != GUILD_ID:
            return
        await self.antiraid.handle_audit_event(member.guild, "member_kick", discord.AuditLogAction.kick, member.id)
        self.stats_dirty = True
        if member.bot:
            return
        inviter = community.InviteTracker.member_left(member)
        log = community.channel_like(member.guild, "invite-log")
        if isinstance(log, discord.TextChannel):
            await log.send(f"**{member}** left" + (f" (was invited by <@{inviter}>)." if inviter else "."), allowed_mentions=discord.AllowedMentions.none())
        await community.goodbye(member)

    async def on_invite_create(self, invite: discord.Invite) -> None:
        if invite.guild and invite.guild.id == GUILD_ID:
            await self.invites.prime(invite.guild)

    async def on_invite_delete(self, invite: discord.Invite) -> None:
        # A one-use invite that vanished may be the one a member just used: leave the cache so `who_invited` still sees it.
        pass

    async def handle_feedback(self, request: web.Request) -> web.Response:
        header = request.headers.get("Authorization", "")
        expected = f"Bearer {SECRET}"
        if not SECRET or not hmac.compare_digest(header.encode(), expected.encode()):
            return web.json_response({"error": "unauthorized"}, status=401)
        try:
            data = clean_feedback(json.loads(await request.text()))
        except ValueError:
            data = None
        if data is None:
            return web.json_response({"error": "bad feedback"}, status=400)
        guild = self.get_guild(GUILD_ID)
        channel = await self.feedback_channel(guild) if guild else None
        if channel is None:
            return web.json_response({"error": "no feedback channel"}, status=503)
        embed = discord.Embed(
            title=f"{data['category']} from {data['player']}",
            description=data["message"],
            colour=COLOURS.get(data["category"].lower(), 0x95A5A6),
            timestamp=discord.utils.utcnow(),
        )
        if data["build"]:
            embed.set_footer(text=data["build"])
        await channel.send(embed=embed, allowed_mentions=discord.AllowedMentions.none())
        return web.json_response({"ok": True})

    async def close(self) -> None:
        if self.runner:
            await self.runner.cleanup()
        await super().close()


async def tcp_up(host: str, port: int) -> bool:
    try:
        _, writer = await asyncio.wait_for(asyncio.open_connection(host, port), timeout=2)
        writer.close()
        return True
    except (OSError, asyncio.TimeoutError):
        return False


def main() -> None:
    if not TOKEN or not SECRET:
        raise SystemExit("Set DISCORD_TOKEN and FEEDBACK_SECRET (see .env.example).")
    global MEMBERS_INTENT
    try:
        RetroraBot().run(TOKEN)
    except discord.PrivilegedIntentsRequired:
        print("The Server Members Intent is not enabled for this bot: welcome/goodbye and the invite tracker will not work. "
              "Turn it on at discord.com/developers -> your application -> Bot -> Server Members Intent. Starting without it.")
        MEMBERS_INTENT = False
        RetroraBot().run(TOKEN)


if __name__ == "__main__":
    main()
