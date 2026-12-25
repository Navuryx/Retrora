"""Discord for Retrora accounts, for the live Retrora bot (/root/discord-bots/retrora-bot on the VPS; server/src/two_factor.rs).

Linking a Retrora account to Discord, three ways: /link CODE, a DM request with an Approve button (started in the launcher), and
Sign in with Discord / Authorize (OAuth2: this module trades Discord's code for the member's id, because the bot holds the app's
client secret). Optional two-factor: the sign-in DM carries the 6-digit code and Approve / Deny buttons.

The bot loads it with two lines in bot.py: `retrora_accounts.install(self)` before the commands are synced, and
`retrora_accounts.add_routes(app, self)` beside /feedback. Settings (the bot's .env): FEEDBACK_SECRET (shared with the server),
GUILD_ID, API_URL (default http://127.0.0.1:8787), and for Sign in with Discord DISCORD_CLIENT_SECRET (Discord developer portal ->
the app -> OAuth2), with https://api.retrora.org/api/v1/discord/oauth/callback added to its Redirects.
"""

import hmac
import os

import aiohttp
import discord
from aiohttp import web
from discord import app_commands

SECRET = os.environ.get("FEEDBACK_SECRET", "")
API_URL = os.environ.get("API_URL", "http://127.0.0.1:8787")
GUILD_ID = int(os.environ.get("GUILD_ID", "0") or 0)
CLIENT_SECRET = os.environ.get("DISCORD_CLIENT_SECRET", "")
COLOR = discord.Color.from_str("#5a2fae")


def embed(title: str, text: str = "") -> discord.Embed:
    return discord.Embed(title=title, description=text, color=COLOR)


def from_server(request: web.Request) -> bool:
    supplied = request.headers.get("Authorization", "").removeprefix("Bearer ").strip()
    return bool(SECRET) and hmac.compare_digest(supplied, SECRET)


async def call_api(path: str, payload: dict):
    """POSTs to Retrora's account API as the bot. Returns (status, body)."""
    async with aiohttp.ClientSession() as http:
        async with http.post(f"{API_URL}{path}", json=payload, headers={"Authorization": f"Bearer {SECRET}"},
                             timeout=aiohttp.ClientTimeout(total=10)) as r:
            return r.status, await r.json(content_type=None)


def api_message(body, fallback="That did not work."):
    return ((body or {}).get("error") or {}).get("message", fallback)


def linked_text(username: str) -> str:
    return (f"Linked to Retrora account **{username}**. You can now sign in with Discord in the launcher. Two-factor is optional: "
            "turn it on in the launcher's Account page, and signing in will also ask for a code or an Approve here.")


def disable(view: discord.ui.View):
    for item in view.children:
        item.disabled = True


class SignInView(discord.ui.View):
    """Approve or Deny on a two-factor sign-in DM: Approve signs the launcher in without typing the code."""

    def __init__(self, challenge: str, minutes: int):
        super().__init__(timeout=minutes * 60)
        self.challenge = challenge

    async def answer(self, interaction: discord.Interaction, approve: bool):
        if not interaction.response.is_done():
            await interaction.response.defer(ephemeral=True)
        try:
            status, body = await call_api("/api/v1/discord/approve",
                                          {"challenge": self.challenge, "discord_id": str(interaction.user.id), "approve": approve})
            if status == 200:
                text = "Approved. The launcher signs you in now." if approve else \
                    "Denied. Nobody was signed in. Change your Retrora password if this was not you."
            else:
                text = api_message(body)
        except Exception as e:  # the API being down must not break the button
            print(f"approve failed: {e}")
            text = "Retrora's servers did not answer. Type the code in the launcher instead."
        disable(self)
        try:
            await interaction.message.edit(view=self)
        except Exception:
            pass
        await interaction.followup.send(text, ephemeral=True)
        self.stop()

    @discord.ui.button(label="Approve", style=discord.ButtonStyle.success)
    async def approve(self, interaction: discord.Interaction, button: discord.ui.Button):
        await self.answer(interaction, True)

    @discord.ui.button(label="Deny", style=discord.ButtonStyle.danger)
    async def deny(self, interaction: discord.Interaction, button: discord.ui.Button):
        await self.answer(interaction, False)


class LinkRequestView(discord.ui.View):
    """A link request started in the launcher: Approve links this Discord to the Retrora account."""

    def __init__(self, code: str, username: str):
        super().__init__(timeout=600)
        self.code = code
        self.username = username

    @discord.ui.button(label="Approve", style=discord.ButtonStyle.success)
    async def approve(self, interaction: discord.Interaction, button: discord.ui.Button):
        if not interaction.response.is_done():
            await interaction.response.defer(ephemeral=True)
        try:
            status, body = await call_api("/api/v1/discord/link",
                                          {"code": self.code, "discord_id": str(interaction.user.id), "discord_name": str(interaction.user)})
            text = linked_text(body.get("username", self.username)) if status == 200 else api_message(body)
        except Exception as e:
            print(f"link approve failed: {e}")
            text = "Retrora's servers did not answer. Try again, or use /link."
        disable(self)
        try:
            await interaction.message.edit(view=self)
        except Exception:
            pass
        await interaction.followup.send(text, ephemeral=True)
        self.stop()

    @discord.ui.button(label="Not me", style=discord.ButtonStyle.secondary)
    async def deny(self, interaction: discord.Interaction, button: discord.ui.Button):
        disable(self)
        await interaction.response.edit_message(view=self)
        await interaction.followup.send("Ignored. Nothing was linked.")
        self.stop()


async def find_member(client: discord.Client, name: str):
    """A member of Retrora's server by username, display name or id (asks Discord when the member list is not cached)."""
    name = name.strip().lstrip("@").lower()
    guild = client.get_guild(GUILD_ID) if GUILD_ID else (client.guilds[0] if client.guilds else None)
    if guild is None:
        return None
    if name.isdigit():
        found = guild.get_member(int(name))
        if found:
            return found
        try:
            return await guild.fetch_member(int(name))
        except discord.HTTPException:
            return None
    for member in guild.members:
        if name in (member.name.lower(), member.display_name.lower(), str(member).lower()):
            return member
    try:
        for member in await guild.query_members(query=name, limit=10):
            if name in (member.name.lower(), member.display_name.lower()):
                return member
    except Exception as e:
        print(f"member search failed: {e}")
    return None


def install(client: discord.Client) -> None:
    """Registers /link. Call before the command tree is synced."""

    @client.tree.command(name="link", description="Link your Retrora account to this Discord (the code is on the launcher's Account page)")
    @app_commands.describe(code="The link code the Retrora launcher shows you")
    async def link(interaction: discord.Interaction, code: str) -> None:
        await interaction.response.defer(ephemeral=True)
        try:
            status, body = await call_api("/api/v1/discord/link",
                                          {"code": code.strip(), "discord_id": str(interaction.user.id), "discord_name": str(interaction.user)})
            message = linked_text(body.get("username", "?")) if status == 200 else api_message(body)
        except Exception as e:
            print(f"/link failed: {e}")
            message = "Retrora's servers did not answer. Try again in a minute."
        await interaction.followup.send(message, ephemeral=True)


def add_routes(app: web.Application, client: discord.Client) -> None:
    """The server's requests to the bot, on the same local listener as /feedback."""

    async def two_factor(request: web.Request) -> web.Response:
        if not from_server(request):
            return web.json_response({"error": "unauthorized"}, status=401)
        try:
            body = await request.json()
            user_id, code = int(str(body["discord_id"])), str(body["code"])
            challenge, minutes = str(body.get("challenge", "")), int(body.get("minutes", 5))
        except Exception:
            return web.json_response({"error": "bad request"}, status=400)
        if not (code.isdigit() and len(code) == 6):
            return web.json_response({"error": "bad code"}, status=400)
        try:
            user = client.get_user(user_id) or await client.fetch_user(user_id)
            em = embed("Sign in to Retrora?", f"Press **Approve**, or type this code in the launcher:\n\n**{code}**\n\nIt works for {minutes} minutes.")
            em.set_footer(text="Not you? Press Deny and change your Retrora password.")
            await user.send(embed=em, view=SignInView(challenge, minutes) if challenge else None)
        except discord.Forbidden:
            return web.json_response({"error": "dm closed"}, status=409)
        except Exception as e:
            print(f"two-factor DM to {user_id} failed: {e}")
            return web.json_response({"error": "not sent"}, status=502)
        return web.json_response({"ok": True})

    async def link_request(request: web.Request) -> web.Response:
        if not from_server(request):
            return web.json_response({"error": "unauthorized"}, status=401)
        try:
            body = await request.json()
            name, username, code = str(body["discord"]), str(body["username"]), str(body["code"])
        except Exception:
            return web.json_response({"error": "bad request"}, status=400)
        member = await find_member(client, name)
        if member is None:
            return web.json_response({"error": "not found"}, status=404)
        em = embed("Link your Discord to Retrora?", f"Someone asked to link this Discord to the Retrora account **{username}**.\n\n"
                   "Press **Approve** if that was you. Linking lets you sign in with Discord; two-factor stays optional.")
        try:
            await member.send(embed=em, view=LinkRequestView(code, username))
        except discord.Forbidden:
            return web.json_response({"error": "dm closed"}, status=409)
        return web.json_response({"ok": True})

    async def oauth_client(request: web.Request) -> web.Response:
        if not from_server(request):
            return web.json_response({"error": "unauthorized"}, status=401)
        return web.json_response({"client_id": str(client.application_id or ""), "ready": bool(CLIENT_SECRET)})

    async def oauth_exchange(request: web.Request) -> web.Response:
        if not from_server(request):
            return web.json_response({"error": "unauthorized"}, status=401)
        if not CLIENT_SECRET or not client.application_id:
            return web.json_response({"error": "not set up"}, status=503)
        try:
            body = await request.json()
            form = {"client_id": str(client.application_id), "client_secret": CLIENT_SECRET, "grant_type": "authorization_code",
                    "code": str(body["code"]), "redirect_uri": str(body["redirect_uri"])}
            async with aiohttp.ClientSession() as http:
                async with http.post("https://discord.com/api/oauth2/token", data=form, timeout=aiohttp.ClientTimeout(total=10)) as r:
                    token = await r.json(content_type=None)
                if "access_token" not in token:
                    print(f"Discord refused the sign-in code: {token.get('error')}")
                    return web.json_response({"error": "refused"}, status=400)
                async with http.get("https://discord.com/api/users/@me", headers={"Authorization": f"Bearer {token['access_token']}"},
                                    timeout=aiohttp.ClientTimeout(total=10)) as r:
                    me = await r.json(content_type=None)
        except Exception as e:
            print(f"Discord sign-in exchange failed: {e}")
            return web.json_response({"error": "failed"}, status=502)
        return web.json_response({"id": str(me.get("id", "")), "username": str(me.get("username", ""))})

    app.router.add_post("/two-factor", two_factor)
    app.router.add_post("/link-request", link_request)
    app.router.add_post("/oauth-client", oauth_client)
    app.router.add_post("/oauth-exchange", oauth_exchange)
