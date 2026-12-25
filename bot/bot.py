import hmac
import os
import time
import logging
from datetime import timedelta

import aiohttp
import discord
from aiohttp import web
from discord import app_commands
from discord.ext import commands
from dotenv import load_dotenv

load_dotenv()


def env_id(name: str):
    return int(os.getenv(name, "0") or 0) or None


TOKEN = os.getenv("DISCORD_TOKEN")
GUILD_ID = env_id("GUILD_ID")
WELCOME_CHANNEL_ID = env_id("WELCOME_CHANNEL_ID")
LOG_CHANNEL_ID = env_id("LOG_CHANNEL_ID")
FEEDBACK_CHANNEL_ID = env_id("FEEDBACK_CHANNEL_ID")
AUTO_ROLE_ID = env_id("AUTO_ROLE_ID")
FEEDBACK_SECRET = os.getenv("FEEDBACK_SECRET", "")
FEEDBACK_BIND = os.getenv("FEEDBACK_BIND", "127.0.0.1")
FEEDBACK_PORT = int(os.getenv("FEEDBACK_PORT", "8470"))
# Health URL for /status, e.g. https://eu.retrora.org:8443/lightswitch/api/service/Fortnite/status
STATUS_URL = os.getenv("STATUS_URL", "")
SITE_URL = os.getenv("SITE_URL", "https://retrora.org")
# Retrora's account API on this machine, for /link (Discord two-factor sign-in, server/src/two_factor.rs).
API_URL = os.getenv("API_URL", "http://127.0.0.1:8787")
BRAND_COLOR = discord.Color.from_str("#5a2fae")

# Builds that pass the launch gate (see AGENTS.md).
TESTED_BUILDS = {
    "1.8.1": "Season 1",
    "1.11": "Season 1",
    "3.6": "Season 3",
    "4.5": "Season 4",
    "5.21": "Season 5",
}

logging.basicConfig(level=logging.INFO)
log = logging.getLogger("retrora-bot")

intents = discord.Intents.default()
intents.members = True
bot = commands.Bot(command_prefix="!", intents=intents)
started_at = time.time()


def embed(title: str, description: str = "") -> discord.Embed:
    return discord.Embed(title=title, description=description, color=BRAND_COLOR)


async def post_to(channel_id, em: discord.Embed):
    channel = bot.get_channel(channel_id) if channel_id else None
    if channel:
        await channel.send(embed=em)
        return True
    return False


async def mod_log(text: str):
    await post_to(LOG_CHANNEL_ID, embed("Mod log", text))


async def post_feedback(player: str, category: str, message: str, build: str = "", source: str = "in-game"):
    em = embed(f"Feedback: {category[:200]}", message[:3900])
    em.add_field(name="From", value=player[:200] or "unknown", inline=True)
    em.add_field(name="Source", value=source, inline=True)
    if build:
        em.add_field(name="Build", value=build[:100], inline=True)
    em.timestamp = discord.utils.utcnow()
    return await post_to(FEEDBACK_CHANNEL_ID, em)


# ---- inbound feedback from the Retrora server ----------------------------------------------

async def feedback_handler(request: web.Request):
    supplied = request.headers.get("Authorization", "").removeprefix("Bearer ").strip()
    if not FEEDBACK_SECRET or not hmac.compare_digest(supplied, FEEDBACK_SECRET):
        return web.json_response({"error": "unauthorized"}, status=401)
    try:
        body = await request.json()
    except Exception:
        return web.json_response({"error": "bad json"}, status=400)
    message = str(body.get("message", "")).strip()
    if not message:
        return web.json_response({"error": "message required"}, status=400)
    ok = await post_feedback(
        player=str(body.get("player", "unknown")),
        category=str(body.get("category", "General")),
        message=message,
        build=str(body.get("build", "")),
    )
    return web.json_response({"ok": ok}, status=200 if ok else 503)


# ---- Discord for Retrora accounts (server/src/two_factor.rs) -----------------------------------
# Linking (/link, a DM request with Approve, or Sign in with Discord), and optional two-factor sign-in (a code, or Approve).

DISCORD_CLIENT_ID = os.getenv("DISCORD_CLIENT_ID", "")
DISCORD_CLIENT_SECRET = os.getenv("DISCORD_CLIENT_SECRET", "")


def from_server(request: web.Request) -> bool:
    supplied = request.headers.get("Authorization", "").removeprefix("Bearer ").strip()
    return bool(FEEDBACK_SECRET) and hmac.compare_digest(supplied, FEEDBACK_SECRET)


async def call_api(path: str, payload: dict):
    """POSTs to Retrora's account API as the bot. Returns (status, body)."""
    async with aiohttp.ClientSession() as http:
        async with http.post(f"{API_URL}{path}", json=payload, headers={"Authorization": f"Bearer {FEEDBACK_SECRET}"},
                             timeout=aiohttp.ClientTimeout(total=10)) as r:
            return r.status, await r.json(content_type=None)


def api_message(body, fallback="That did not work."):
    return ((body or {}).get("error") or {}).get("message", fallback)


class SignInView(discord.ui.View):
    """Approve or Deny on a sign-in DM: Approve signs the launcher in without typing the code."""

    def __init__(self, challenge: str, minutes: int):
        super().__init__(timeout=minutes * 60)
        self.challenge = challenge

    async def answer(self, interaction: discord.Interaction, approve: bool):
        try:
            status, body = await call_api("/api/v1/discord/approve", {
                "challenge": self.challenge, "discord_id": str(interaction.user.id), "approve": approve})
            text = ("Approved. The launcher signs you in now." if approve else "Denied. Nobody was signed in. Change your password if this was not you.") \
                if status == 200 else api_message(body)
        except Exception as e:
            log.warning("approve failed: %s", e)
            text = "Retrora's servers did not answer. Type the code in the launcher instead."
        for item in self.children:
            item.disabled = True
        await interaction.response.edit_message(view=self)
        await interaction.followup.send(text)
        self.stop()

    @discord.ui.button(label="Approve", style=discord.ButtonStyle.success)
    async def approve(self, interaction: discord.Interaction, button: discord.ui.Button):
        await self.answer(interaction, True)

    @discord.ui.button(label="Deny", style=discord.ButtonStyle.danger)
    async def deny(self, interaction: discord.Interaction, button: discord.ui.Button):
        await self.answer(interaction, False)


async def two_factor_handler(request: web.Request):
    """The server asks for a two-factor sign-in to be sent to a linked player: the code, and Approve / Deny."""
    if not from_server(request):
        return web.json_response({"error": "unauthorized"}, status=401)
    try:
        body = await request.json()
        user_id = int(str(body.get("discord_id", "")))
        code = str(body.get("code", ""))
        challenge = str(body.get("challenge", ""))
        minutes = int(body.get("minutes", 5))
    except Exception:
        return web.json_response({"error": "bad request"}, status=400)
    if not (code.isdigit() and len(code) == 6):
        return web.json_response({"error": "bad code"}, status=400)
    try:
        user = bot.get_user(user_id) or await bot.fetch_user(user_id)
        em = embed("Sign in to Retrora?",
                   f"Press **Approve**, or type this code in the launcher:\n\n**{code}**\n\nIt works for {minutes} minutes.")
        em.set_footer(text="Not you? Press Deny and change your Retrora password.")
        await user.send(embed=em, view=SignInView(challenge, minutes) if challenge else None)
    except discord.Forbidden:
        log.warning("Could not DM %s (their DMs are closed)", user_id)
        return web.json_response({"error": "dm closed"}, status=409)
    except Exception as e:
        log.warning("Could not DM %s: %s", user_id, e)
        return web.json_response({"error": "not sent"}, status=502)
    return web.json_response({"ok": True})


def linked_text(username: str) -> str:
    return (f"Linked to Retrora account **{username}**. You can now sign in with Discord in the launcher. "
            "Two-factor is optional: turn it on in the launcher's Account page, and signing in will also ask for a code "
            "or an Approve here.")


class LinkRequestView(discord.ui.View):
    """A link request started in the launcher: Approve links this Discord to the Retrora account."""

    def __init__(self, code: str, username: str):
        super().__init__(timeout=600)
        self.code = code
        self.username = username

    @discord.ui.button(label="Approve", style=discord.ButtonStyle.success)
    async def approve(self, interaction: discord.Interaction, button: discord.ui.Button):
        try:
            status, body = await call_api("/api/v1/discord/link", {
                "code": self.code, "discord_id": str(interaction.user.id), "discord_name": str(interaction.user)})
            text = linked_text(body.get("username", self.username)) if status == 200 else api_message(body)
        except Exception as e:
            log.warning("link approve failed: %s", e)
            text = "Retrora's servers did not answer. Try again, or use /link."
        for item in self.children:
            item.disabled = True
        await interaction.response.edit_message(view=self)
        await interaction.followup.send(text)
        self.stop()

    @discord.ui.button(label="Not me", style=discord.ButtonStyle.secondary)
    async def deny(self, interaction: discord.Interaction, button: discord.ui.Button):
        for item in self.children:
            item.disabled = True
        await interaction.response.edit_message(view=self)
        await interaction.followup.send("Ignored. Nothing was linked.")
        self.stop()


def find_member(name: str):
    """A member of Retrora's server by username, display name or id."""
    name = name.strip().lstrip("@").lower()
    guilds = [bot.get_guild(GUILD_ID)] if GUILD_ID else list(bot.guilds)
    for guild in guilds:
        if not guild:
            continue
        for member in guild.members:
            if name in (member.name.lower(), member.display_name.lower(), str(member.id), str(member).lower()):
                return member
    return None


async def link_request_handler(request: web.Request):
    """The server asks for a link request to be DMed to a member (started in the launcher with their Discord name)."""
    if not from_server(request):
        return web.json_response({"error": "unauthorized"}, status=401)
    try:
        body = await request.json()
        name, username, code = str(body["discord"]), str(body["username"]), str(body["code"])
    except Exception:
        return web.json_response({"error": "bad request"}, status=400)
    member = find_member(name)
    if member is None:
        return web.json_response({"error": "not found"}, status=404)
    em = embed("Link your Discord to Retrora?", f"Someone asked to link this Discord to the Retrora account **{username}**.\n\n"
               "Press **Approve** if that was you. Linking lets you sign in with Discord; two-factor stays optional.")
    try:
        await member.send(embed=em, view=LinkRequestView(code, username))
    except discord.Forbidden:
        return web.json_response({"error": "dm closed"}, status=409)
    return web.json_response({"ok": True})


async def oauth_exchange_handler(request: web.Request):
    """Sign in with Discord: trades the code Discord gave the server for the member's id (the bot holds the app's client secret)."""
    if not from_server(request):
        return web.json_response({"error": "unauthorized"}, status=401)
    if not (DISCORD_CLIENT_ID and DISCORD_CLIENT_SECRET):
        return web.json_response({"error": "not set up"}, status=503)
    try:
        body = await request.json()
        form = {"client_id": DISCORD_CLIENT_ID, "client_secret": DISCORD_CLIENT_SECRET, "grant_type": "authorization_code",
                "code": str(body["code"]), "redirect_uri": str(body["redirect_uri"])}
        async with aiohttp.ClientSession() as http:
            async with http.post("https://discord.com/api/oauth2/token", data=form, timeout=aiohttp.ClientTimeout(total=10)) as r:
                token = await r.json(content_type=None)
            if "access_token" not in token:
                log.warning("Discord refused the code: %s", token.get("error"))
                return web.json_response({"error": "refused"}, status=400)
            async with http.get("https://discord.com/api/users/@me", headers={"Authorization": f"Bearer {token['access_token']}"},
                                timeout=aiohttp.ClientTimeout(total=10)) as r:
                me = await r.json(content_type=None)
    except Exception as e:
        log.warning("oauth exchange failed: %s", e)
        return web.json_response({"error": "failed"}, status=502)
    return web.json_response({"id": str(me.get("id", "")), "username": str(me.get("username", ""))})


@bot.tree.command(description="Link your Retrora account to this Discord (the code is on the launcher's Account page)")
@app_commands.describe(code="The link code the Retrora launcher shows you")
async def link(interaction: discord.Interaction, code: str):
    await interaction.response.defer(ephemeral=True)
    try:
        status, body = await call_api("/api/v1/discord/link", {
            "code": code.strip(), "discord_id": str(interaction.user.id), "discord_name": str(interaction.user)})
        message = linked_text(body.get("username", "?")) if status == 200 else api_message(body)
    except Exception as e:
        log.warning("/link failed: %s", e)
        message = "Retrora's servers did not answer. Try again in a minute."
    await interaction.followup.send(message, ephemeral=True)


async def start_feedback_server():
    app = web.Application(client_max_size=64 * 1024)
    app.router.add_post("/feedback", feedback_handler)
    app.router.add_post("/two-factor", two_factor_handler)
    app.router.add_post("/link-request", link_request_handler)
    app.router.add_post("/oauth-exchange", oauth_exchange_handler)
    app.router.add_get("/health", lambda r: web.json_response({"ok": True}))
    runner = web.AppRunner(app)
    await runner.setup()
    await web.TCPSite(runner, FEEDBACK_BIND, FEEDBACK_PORT).start()
    log.info("Feedback endpoint on %s:%s", FEEDBACK_BIND, FEEDBACK_PORT)


@bot.event
async def setup_hook():
    await start_feedback_server()


@bot.event
async def on_ready():
    if GUILD_ID:
        target = discord.Object(id=GUILD_ID)
        bot.tree.copy_global_to(guild=target)
        await bot.tree.sync(guild=target)
    else:
        await bot.tree.sync()
    await bot.change_presence(activity=discord.Game("Retrora"))
    log.info("Logged in as %s", bot.user)


@bot.event
async def on_member_join(member: discord.Member):
    if AUTO_ROLE_ID:
        role = member.guild.get_role(AUTO_ROLE_ID)
        if role:
            await member.add_roles(role, reason="Auto role")
    channel = member.guild.get_channel(WELCOME_CHANNEL_ID) if WELCOME_CHANNEL_ID else None
    if channel:
        await channel.send(
            embed=embed(
                "Welcome to Retrora",
                f"{member.mention}, grab the launcher at {SITE_URL}, pick a build, and play. "
                "Use `/builds` to see what works and `/help` if you get stuck.",
            )
        )


# ---- Retrora commands ------------------------------------------------------------------------

@bot.tree.command(description="About Retrora")
async def about(interaction: discord.Interaction):
    await interaction.response.send_message(
        embed=embed("Retrora", f"Play old Fortnite builds on a private server.\n{SITE_URL}")
    )


@bot.tree.command(description="Builds that are known to work")
async def builds(interaction: discord.Interaction):
    lines = [f"**{v}** ({season})" for v, season in TESTED_BUILDS.items()]
    await interaction.response.send_message(
        embed=embed("Working builds", "\n".join(lines) + "\n\nOther builds may launch but are untested.")
    )


@bot.tree.command(description="Check the Retrora service status")
async def status(interaction: discord.Interaction):
    if not STATUS_URL:
        await interaction.response.send_message("STATUS_URL is not configured.", ephemeral=True)
        return
    await interaction.response.defer()
    try:
        async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=5)) as session:
            async with session.get(STATUS_URL) as resp:
                text = f"{'Online' if resp.status < 400 else 'Degraded'} (HTTP {resp.status})"
    except Exception as exc:
        text = f"Offline ({type(exc).__name__})"
    await interaction.followup.send(embed=embed("Retrora status", text))


FAQ = {
    "errorcode 1015 / oauth.unauthorized_client": (
        "You started the game exe directly. That skips host patching, so the game talks to real Epic. "
        "Always launch through the Retrora launcher."
    ),
    "Green silhouette in the shop": "Cosmetic meshes are downloaded at runtime and are not in the build. This is expected.",
    "Launcher says nothing is listening": "Only one client can run at a time. Close any open Fortnite process and try again.",
    "Lobby takes a while": "The lobby is usually up around 90 seconds after launch. Splash art stays up until then.",
}


@bot.tree.command(name="help", description="Common problems and fixes")
async def help_cmd(interaction: discord.Interaction):
    em = embed("Retrora help")
    for q, a in FAQ.items():
        em.add_field(name=q, value=a, inline=False)
    em.set_footer(text="Still stuck? Ask in the support channel or use /feedback.")
    await interaction.response.send_message(embed=em)


class FeedbackModal(discord.ui.Modal, title="Send feedback"):
    category = discord.ui.TextInput(label="Category", placeholder="Bug, suggestion, other", max_length=40)
    build = discord.ui.TextInput(label="Build (optional)", required=False, max_length=30)
    message = discord.ui.TextInput(label="Feedback", style=discord.TextStyle.paragraph, max_length=1500)

    async def on_submit(self, interaction: discord.Interaction):
        ok = await post_feedback(
            player=str(interaction.user), category=str(self.category), message=str(self.message),
            build=str(self.build), source="discord",
        )
        await interaction.response.send_message(
            "Thanks, the team has it." if ok else "Feedback channel is not set up yet.", ephemeral=True
        )


@bot.tree.command(description="Send feedback to the Retrora team (private)")
async def feedback(interaction: discord.Interaction):
    await interaction.response.send_modal(FeedbackModal())


@bot.tree.command(description="Bot uptime")
async def uptime(interaction: discord.Interaction):
    await interaction.response.send_message(f"Up for {timedelta(seconds=int(time.time() - started_at))}", ephemeral=True)


# ---- staff commands --------------------------------------------------------------------------

@bot.tree.command(description="Post an announcement")
@app_commands.describe(channel="Where to post", title="Headline", message="Body text")
@app_commands.default_permissions(manage_guild=True)
async def announce(interaction: discord.Interaction, channel: discord.TextChannel, title: str, message: str):
    await channel.send(embed=embed(title, message))
    await interaction.response.send_message("Posted.", ephemeral=True)


@bot.tree.command(description="Announce a new build")
@app_commands.describe(version="Build version, e.g. 4.5", notes="What changed")
@app_commands.default_permissions(manage_guild=True)
async def newbuild(interaction: discord.Interaction, channel: discord.TextChannel, version: str, notes: str = ""):
    await channel.send(embed=embed(f"Build {version} is playable", notes or "Update the launcher and pick it from the library."))
    await interaction.response.send_message("Posted.", ephemeral=True)


@bot.tree.command(description="Delete recent messages")
@app_commands.default_permissions(manage_messages=True)
async def purge(interaction: discord.Interaction, amount: app_commands.Range[int, 1, 100]):
    await interaction.response.defer(ephemeral=True)
    deleted = await interaction.channel.purge(limit=amount)
    await interaction.followup.send(f"Deleted {len(deleted)} messages.", ephemeral=True)
    await mod_log(f"{interaction.user.mention} purged {len(deleted)} in {interaction.channel.mention}")


@bot.tree.command(description="Timeout a member")
@app_commands.default_permissions(moderate_members=True)
async def timeout(interaction: discord.Interaction, member: discord.Member, minutes: app_commands.Range[int, 1, 40320], reason: str = "No reason given"):
    await member.timeout(timedelta(minutes=minutes), reason=reason)
    await interaction.response.send_message(f"Timed out {member.mention} for {minutes}m.", ephemeral=True)
    await mod_log(f"{interaction.user.mention} timed out {member.mention} for {minutes}m: {reason}")


@bot.tree.command(description="Kick a member")
@app_commands.default_permissions(kick_members=True)
async def kick(interaction: discord.Interaction, member: discord.Member, reason: str = "No reason given"):
    await member.kick(reason=reason)
    await interaction.response.send_message(f"Kicked {member}.", ephemeral=True)
    await mod_log(f"{interaction.user.mention} kicked {member}: {reason}")


@bot.tree.command(description="Ban a member")
@app_commands.default_permissions(ban_members=True)
async def ban(interaction: discord.Interaction, member: discord.Member, reason: str = "No reason given"):
    await member.ban(reason=reason)
    await interaction.response.send_message(f"Banned {member}.", ephemeral=True)
    await mod_log(f"{interaction.user.mention} banned {member}: {reason}")


if __name__ == "__main__":
    if not TOKEN:
        raise SystemExit("Set DISCORD_TOKEN in bot/.env (copy .env.example)")
    bot.run(TOKEN)
