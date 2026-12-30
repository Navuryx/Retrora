// The browser front end around the engine: sign-in, the build's own art and fonts, and menus a controller can drive.

export const KEYS = ["retrora.access", "retrora.refresh", "retrora.user"];

export function shopRotationLabels(now = Date.now()) {
  const day = Math.floor(now / 86400000);
  const remaining = Math.max(0, Math.ceil(((day + 1) * 86400000 - now) / 1000));
  const daily = [Math.floor(remaining / 3600), Math.floor(remaining / 60) % 60, remaining % 60].map(value => String(value).padStart(2, "0")).join(":");
  const days = Math.ceil(((Math.floor(day / 7) + 1) * 7 * 86400000 - now) / 86400000);
  return { daily, weekly: `${days} ${days === 1 ? "Day" : "Days"}` };
}

export function worldBundleManifest(value) {
  if (!value || value.release !== "1.8.1" || value.format !== 1 || value.file !== "world-1.8.1.bin"
    || !/^[a-f0-9]{64}$/.test(value.sha256) || !Number.isSafeInteger(value.bytes) || value.bytes <= 0 || value.bytes > 256 * 1024 * 1024
    || !Number.isSafeInteger(value.packages) || value.packages <= 0 || value.packages > 16384
    || !Number.isSafeInteger(value.textures) || value.textures < 0 || value.textures > 4096) throw new Error("The original island startup manifest is invalid.");
  return { file: value.file, sha256: value.sha256, bytes: value.bytes, packages: value.packages, textures: value.textures };
}

export function visibleEliminations(hud) {
  const now = Number(hud.feed_time);
  if (!Number.isFinite(now) || !Array.isArray(hud.feed_events)) return [];
  return hud.feed_events.filter(event => Number.isFinite(event.at) && now >= event.at && now - event.at < 10)
    .slice(-5).map(event => ({
      id: event.id,
      parts: event.parts.map(part => ({ text: String(part.text), role: ["killer", "victim", "local-killer", "team-killer", "team-victim"].includes(part.role) ? part.role : "default" })),
    }));
}

export function weaponAmmoHud(hud) {
  const holdingGun = Number.isFinite(hud.magazine) && hud.magazine > 0 && hud.slot > 0
    && !hud.slots?.[hud.slot]?.healing && !hud.building && !hud.editing
    && (hud.phase === "ground" || hud.phase === "warmup");
  return {
    visible: holdingGun,
    rounds: holdingGun && !hud.reloading,
    text: holdingGun ? hud.reloading ? "Reloading" : `${hud.loaded ?? 0} | ${hud.reserve ?? 0}` : "",
  };
}

export const SEASON_XP_THRESHOLDS = [null, 100, 250, 300, 350, 700, 700, 700, 700, 700, 700, 700, 700, 700, 700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1700, 1800, 1900, 2000, 2100, 2200, 2300, 2400, 2500, 2600, 2700, 2800, 2900, 3000, 3100, 3200, 3300, 3400, 3500, 3600, 3700, 3800, 3900, 4000, 4100, 4200, 4300, 4400, 4500, 4600, 4700, 4800, 4900, 5000, 5100, 5200, 5300, 5400, 5500, 5600, 5700, 5800, 5900, 6000, 6100, 6200, 6300, 6400, 6500, 6600, 6700, 6800, 6900, 7000, 7100, 7200, 7300, 7400, 7500, 7600, 7700, 7800, 7900, 8000, 8100, 8200, 8300, 8400, 8500, 8600, 8700, 8800, 8900, 9000, 9100];

export function seasonDailyChallenges(profile) {
  if (profile?.available !== true || profile.season !== 1 || !Array.isArray(profile.challenges) || profile.challenges.length > 3) return null;
  const ids = new Set();
  const validCount = value => Number.isSafeInteger(value) && value >= 0;
  const rows = [];
  for (const quest of profile.challenges) {
    if (!quest || typeof quest.id !== "string" || !quest.id.length || quest.id.length > 160 || ids.has(quest.id)
      || typeof quest.title !== "string" || !quest.title.trim() || quest.title.length > 240
      || !validCount(quest.progress) || !validCount(quest.target) || quest.target === 0 || quest.progress > quest.target
      || !validCount(quest.reward_xp) || quest.reward_xp !== 500) return null;
    ids.add(quest.id);
    rows.push({ id: quest.id, title: quest.title, progress: quest.progress, target: quest.target, rewardXp: quest.reward_xp });
  }
  return rows;
}

export const CHAT_COMMANDS = [
  { command: "/dance", description: "Dance Moves" },
  { command: "/ridethepony", description: "Ride the Pony" },
  { command: "/hoppindih", description: "Hoppin Dih" },
  { command: "/stopdance", description: "Stop dancing" },
  { command: "/clear", description: "Clear your chat" },
];

export function chatSuggestions(text) {
  const prefix = String(text || "").trimStart().toLowerCase();
  return prefix.startsWith("/") && !/\s/.test(prefix) ? CHAT_COMMANDS.filter(item => item.command.startsWith(prefix)) : [];
}

export function chatCommand(text) {
  const clean = String(text || "").trim().slice(0, 240);
  if (!clean) return { type: "empty" };
  if (!clean.startsWith("/")) return { type: "message", text: clean };
  if (/^\/hoppin\s+dih$/i.test(clean)) return { type: "emote", command: "hoppindih" };
  const [command, ...args] = clean.toLowerCase().split(/\s+/);
  if (args.length) return { type: "error", text: "This command does not take arguments. Press / to view commands." };
  if (["/help", "/commands"].includes(command)) return { type: "help", text: "/dance: Dance Moves. /ridethepony: Ride the Pony. /hoppindih: Hoppin Dih. /stopdance: stop dancing. /clear: clear your chat. /help: show commands. Move, jump or attack to stop dancing." };
  if (command === "/clear") return { type: "clear" };
  if (command === "/dance") return { type: "emote", command: "dance" };
  if (command === "/ridethepony") return { type: "emote", command: "pony" };
  if (command === "/hoppindih") return { type: "emote", command: "hoppindih" };
  if (command === "/stopdance") return { type: "emote", command: "stop" };
  return { type: "error", text: "Unknown command. Press / to view commands." };
}

export function selectedWebRelease(params) {
  const requested = (params.get("release") || "").trim();
  if (requested === "28.01" || requested === "winterfest-2023") {
    // Both names are the same release, and both are playable with `play=1`. Only `28.01` used to be,
    // so the documented `?release=winterfest-2023&play=1` entry reported itself unavailable and the
    // page never started a match.
    const directMatch = (params.get("play") === "1" || params.get("fly") === "1" || params.get("experience") === "buildfight");
    return { requested, available: directMatch, build: "28.01", entry: "winterfest", match: "28.01" };
  }
  if (requested === "12.00" || requested === "12.0.0" || requested === "ch2s2") {
    const directMatch = params.get("play") === "1" || params.get("fly") === "1";
    return { requested, available: directMatch, build: "12.00", entry: "ch2s2", match: "12.00" };
  }
  const available = requested === "1.8.1" || /^[a-f0-9]{12}$/i.test(requested);
  return { requested, available, build: available ? "1.8.1" : null };
}

export function webportSettingsKey(build) {
  if (!/^\d+\.\d+(?:\.\d+)?$/.test(build || "")) throw new Error("Choose a valid webport build.");
  return `retrora.settings.${build}`;
}

export function canUseMatchTools(playing, online, accountAdmin, matchAdmin) {
  return playing === true && (online ? accountAdmin === true && matchAdmin === true : true);
}

/** Retrora anticheat QA only. Opt in with `?anticheat_test=1` on `/play/`. */
export function anticheatTestEnabled(params = new URLSearchParams(typeof location !== "undefined" ? location.search : "")) {
  const value = (params.get("anticheat_test") || "").trim().toLowerCase();
  return value === "1" || value === "on" || value === "true" || value === "yes";
}

/**
 * Project an enemy world position for the anticheat QA ESP overlay.
 * Viewer yaw/pitch use the same degrees convention as the match (yaw 0 looks +X).
 */
export function projectAnticheatTestEsp(viewer, targetPos, width, height, fovDegrees = 75) {
  if (!viewer || !Array.isArray(viewer.pos) || !Array.isArray(targetPos) || width <= 0 || height <= 0) return null;
  const dx = targetPos[0] - viewer.pos[0];
  const dy = targetPos[1] - viewer.pos[1];
  const dz = (targetPos[2] || 0) - (viewer.pos[2] || 0);
  const yaw = (-(viewer.yaw || 0) * Math.PI) / 180;
  const pitch = (-(viewer.pitch || 0) * Math.PI) / 180;
  const cosY = Math.cos(yaw);
  const sinY = Math.sin(yaw);
  const rx = dx * cosY - dy * sinY;
  const ry = dx * sinY + dy * cosY;
  const cosP = Math.cos(pitch);
  const sinP = Math.sin(pitch);
  const forward = rx * cosP + dz * sinP;
  const up = -rx * sinP + dz * cosP;
  if (!(forward > 1)) return null;
  const scale = (height * 0.5) / Math.tan(((fovDegrees || 75) * Math.PI) / 360);
  return {
    x: width * 0.5 + (ry / forward) * scale,
    y: height * 0.5 - (up / forward) * scale,
    distance: Math.hypot(dx, dy, dz),
  };
}

export function danceAudioVariant(value = Math.random()) {
  return value < 1 / 3 ? "dance_soldier" : value < 2 / 3 ? "dance_outlander" : "dance_ninja";
}

export function numericOption(params, name, fallback, min, max) {
  const raw = params.get(name);
  if (raw == null || raw.trim() === "") return fallback;
  const value = Number(raw);
  return Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;
}

export function mapMarker(map, bounds, clientX, clientY) {
  if (![map.xTop, map.yLeft, map.size, bounds.left, bounds.top, bounds.width, bounds.height, clientX, clientY].every(Number.isFinite) || bounds.width <= 0 || bounds.height <= 0 || map.size <= 0) return null;
  const u = (clientX - bounds.left) / bounds.width, v = (clientY - bounds.top) / bounds.height;
  if (u < 0 || u > 1 || v < 0 || v > 1) return null;
  return [map.xTop - v * map.size, map.yLeft + u * map.size];
}

const replayLimit = 5;
const replayFrameLimit = 900;
const replayKey = user => `retrora.chapter5.replays.${user.trim().toLowerCase()}`;

export function readChapterReplays(user, storage) {
  if (typeof user !== "string" || !user.trim()) return [];
  try {
    const raw = (storage ?? globalThis.localStorage).getItem(replayKey(user));
    if (!raw || raw.length > 300000) return [];
    const records = JSON.parse(raw);
    if (!Array.isArray(records)) return [];
    return records.slice(0, replayLimit).filter(record => record && Number.isFinite(record.date) && Math.abs(record.date) <= 8640000000000000 && typeof record.mode === "string" && record.mode.length < 60
      && Number.isSafeInteger(record.place) && Number.isSafeInteger(record.eliminations) && typeof record.won === "boolean"
      && Array.isArray(record.frames) && record.frames.length >= 2 && record.frames.length <= replayFrameLimit
      && record.frames.every((frame, index, frames) => Array.isArray(frame) && frame.length === 5 && frame.every(Number.isSafeInteger)
        && frame[0] >= 0 && (!index || frame[0] > frames[index - 1][0]) && frame.slice(1).every(value => value >= 0 && value <= 1000)));
  } catch {
    return [];
  }
}

export class ChapterReplay {
  constructor(user, mode) {
    this.user = user;
    this.mode = mode;
    this.date = Date.now();
    this.frames = [];
    this.started = null;
  }

  sample(now, hud, map) {
    if (this.frames.length >= replayFrameLimit || ![now, hud?.pos?.[0], hud?.pos?.[1], map.xTop, map.yLeft, map.size].every(Number.isFinite) || map.size <= 0) return;
    this.started ??= now;
    const seconds = Math.floor((now - this.started) / 1000);
    if (this.frames.length && seconds - this.frames.at(-1)[0] < 2) return;
    const [x, y] = hud.pos;
    const normal = value => Number.isFinite(value) ? Math.round(Math.max(0, Math.min(1000, value))) : 0;
    this.frames.push([seconds, normal((y - map.yLeft) / map.size * 1000), normal((map.xTop - x) / map.size * 1000), normal(hud.health || 0), normal(hud.shield || 0)]);
  }

  finish(result, storage) {
    if (!this.user || result.lost || this.frames.length < 2) return false;
    try {
      const store = storage ?? globalThis.localStorage;
      const record = { date: this.date, mode: this.mode, won: Boolean(result.won), place: Math.max(0, Math.trunc(result.place || 0)), eliminations: Math.max(0, Math.trunc(result.kills || 0)), frames: this.frames };
      store.setItem(replayKey(this.user), JSON.stringify([record, ...readChapterReplays(this.user, store)].slice(0, replayLimit)));
      return true;
    } catch {
      return false;
    }
  }
}

export function isLocal() {
  return location.hostname === "127.0.0.1" || location.hostname === "localhost";
}

export function accountHome(pageLocation = location) {
  void pageLocation;
  return "/portal/";
}

export async function restorePlayAccount(auth, params, pageLocation = location) {
  const restored = await auth.restore(params);
  const local = ["127.0.0.1", "localhost"].includes(pageLocation.hostname) || pageLocation.protocol === "file:";
  return { restored, redirect: restored || local ? null : accountHome(pageLocation) };
}

/// `?api=` points the page at another API, on a local test page only.
export function onlineMatchUrl(params, build, pageLocation = location) {
  const playable2801 = build === "28.01" && (params.get("play") === "1" || params.get("fly") === "1");
  if ((build !== "1.8.1" && !playable2801) || params.get("match") === "off") return null;
  const local = ["127.0.0.1", "localhost"].includes(pageLocation.hostname);
  const asked = params.get("match");
  if (local && /^wss?:\/\/(127\.0\.0\.1|localhost)(:\d+)?\/?$/.test(asked || "")) return asked;
  const friend = (params.get("friend") || "").toUpperCase().replace(/[^A-Z0-9]/g, "");
  if (friend.length === 6) {
    const relayHost = /^(?:[a-z0-9-]+\.)*retrora\.(org|lol)$/i.test(pageLocation.hostname) ? pageLocation.host : "retrora.org";
    return `wss://${relayHost}/relay/match/${friend}`;
  }
  if (/^(?:[a-z0-9-]+\.)*retrora\.(org|lol)$/.test(pageLocation.hostname)) return `wss://${pageLocation.host}/match/`;
  return local || pageLocation.protocol === "file:" ? "wss://retrora.org/match/" : null;
}

export function apiBase(params) {
  const asked = params.get("api");
  if (asked && isLocal() && /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?\/?$/.test(asked)) return asked.replace(/\/$/, "");
  return "https://api.retrora.org";
}

export function pakFilesBase(params, pageLocation = location) {
  const asked = params.get("files");
  if (asked) return asked;
  const rawBuild = selectedWebRelease(params).build || "1.8.1";
  const inMatch = (rawBuild === "28.01" && (params.get("play") === "1" || params.get("fly") === "1" || params.get("experience") === "buildfight"))
    || (rawBuild === "12.00" && (params.get("play") === "1" || params.get("fly") === "1"));
  const build = inMatch ? "1.8.1" : rawBuild;
  const localPage = pageLocation.protocol === "file:" || pageLocation.hostname === "localhost" || pageLocation.hostname === "127.0.0.1";
  return localPage ? `https://retrora.org/gamefiles/${build}/` : `/gamefiles/${build}/`;
}

export function terrainDataUrls(params, files, build, pageLocation = location) {
  const override = params.get("data");
  if (override) return [override];
  const release = selectedWebRelease(params).build || "1.8.1";
  const direct2801 = release === "28.01" && (params.get("play") === "1" || params.get("fly") === "1" || params.get("experience") === "buildfight");
  const direct1200 = release === "12.00" && (params.get("play") === "1" || params.get("fly") === "1");
  const heightFile = `heights-${release}.bin`;
  const terrainFiles = (release === "28.01" || release === "12.00") ? files.replace(/\/gamefiles\/1\.8\.1\/?$/, `/gamefiles/${release}/`) : files;
  const hosted = new URL(heightFile, new URL(terrainFiles, pageLocation.href));
  hosted.searchParams.set("v", build);
  if (pageLocation.protocol === "file:" || (release !== "1.8.1" && !direct2801 && !direct1200)) return [hosted.href];
  const bundled = new URL(`./${heightFile}`, pageLocation.href);
  bundled.searchParams.set("v", build);
  return [...new Set([bundled.href, hosted.href])];
}

export function audioFilesBase(pageLocation) {
  const page = pageLocation || globalThis.location || { protocol: "https:", href: "https://retrora.org/play/" };
  return page.protocol === "file:" ? "https://retrora.org/play/audio/" : new URL("./audio/", page.href || "https://retrora.org/play/").href;
}

export function readKey(key) {
  try { return localStorage.getItem(key) || sessionStorage.getItem(key); } catch (e) { return null; }
}

function store(key, value) {
  try {
    if (value == null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch (e) {}
  try { sessionStorage.removeItem(key); } catch (e) {}
}

export function forget() {
  for (const key of KEYS) store(key, null);
}

export function friendNotification(previous, friends, action = null) {
  if (action === "request") return "sent";
  if (action === "accept") return "accepted";
  if (!previous) return null;
  const old = new Map(previous.map(friend => [friend.account_id, friend.status]));
  if (friends.some(friend => friend.status === "incoming" && old.get(friend.account_id) !== "incoming")) return "incoming";
  if (friends.some(friend => friend.status === "accepted" && old.get(friend.account_id) === "outgoing")) return "accepted";
  return null;
}

export async function friendsRequest(auth, target = null, action = null) {
  const options = { headers: { authorization: "Bearer " + await auth.token() } };
  let path = "/api/v1/friends";
  if (target !== null) {
    if (typeof target !== "string" || !target.trim() || target.length > 64 || /[\u0000-\u001f\u007f]/.test(target)) throw new Error("Enter a valid player name.");
    if (!["request", "accept", "reject", "remove"].includes(action)) throw new Error("Unknown friend action.");
    path += "/" + encodeURIComponent(target.trim());
    options.method = "POST";
    options.headers["content-type"] = "application/json";
    options.body = JSON.stringify({ action });
  }
  const result = await auth.call(path, options);
  if (!Array.isArray(result.friends) || result.friends.some(friend => !friend || !/^[a-f0-9]{32}$/i.test(friend.account_id)
      || typeof friend.username !== "string" || typeof friend.display_name !== "string"
      || !["accepted", "incoming", "outgoing"].includes(friend.status) || typeof friend.online !== "boolean")) {
    throw new Error("The friends service returned an invalid list.");
  }
  return result.friends;
}

export async function partyRequest(auth, action = null) {
  const options = { headers: { authorization: "Bearer " + await auth.token() } };
  if (action) {
    if (!["create", "invite", "accept", "decline", "leave", "kick", "ready", "emote", "settings"].includes(action.action)) throw new Error("Choose a valid party action.");
    options.method = "POST";
    options.headers["content-type"] = "application/json";
    options.body = JSON.stringify(action);
  }
  const result = await auth.call("/api/v1/party", options);
  const id = value => typeof value === "string" && /^[a-f0-9]{32}$/i.test(value);
  const name = value => typeof value === "string" && value.length > 0 && value.length <= 64 && !/[\u0000-\u001f\u007f]/.test(value);
  if (!result || !Number.isFinite(result.server_time_ms) || !Array.isArray(result.invites) || result.invites.length > 20
      || result.invites.some(invite => !id(invite.party_id) || !name(invite.from) || !Number.isFinite(invite.expires_at))
      || (result.party !== null && (!id(result.party?.id) || !id(result.party.owner_id) || !["solo", "duo", "trio", "squad"].includes(result.party.mode) || typeof result.party.fill !== "boolean" || !Array.isArray(result.party.members)
        || result.party.members.length < 1 || result.party.members.length > 4 || result.party.members.some(member =>
          !id(member.account_id) || !name(member.name) || typeof member.ready !== "boolean" || ![0, 12, 38, 172].includes(member.emote_pose)
          || !Number.isFinite(member.emote_at) || (member.outfit !== null && (typeof member.outfit !== "string" || member.outfit.length > 256)))
        || new Set(result.party.members.map(member => member.account_id)).size !== result.party.members.length))) {
    throw new Error("The party service returned an invalid roster.");
  }
  return result;
}

export class Auth {
  constructor(api) {
    this.api = api;
    this.user = null;
    this.admin = false;
  }

  async call(path, options) {
    const response = await fetch(this.api + path, options);
    let body = {};
    try { body = await response.json(); } catch (e) {}
    if (!response.ok) {
      const error = new Error((body.error && body.error.message) || body.message || `The Retrora service answered ${response.status}.`);
      error.status = response.status;
      throw error;
    }
    return body;
  }

  async me(access) {
    const profile = await this.call("/api/v1/me", { headers: { authorization: "Bearer " + access } });
    this.user = profile.username || readKey("retrora.user") || "Player";
    this.admin = Boolean(profile.is_admin);
    return this.user;
  }

  async refresh() {
    if (this.refreshing) return this.refreshing;
    const refresh = readKey("retrora.refresh");
    if (!refresh) throw new Error("No saved login.");
    this.refreshing = (async () => {
      const session = await this.call("/api/v1/auth/refresh", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ refresh }),
      });
      if (readKey("retrora.refresh") !== refresh) throw new Error("Your sign-in changed. Please try again.");
      if (!session.access) throw new Error("The refresh gave no access token.");
      this.keep(session, readKey("retrora.user"));
      return session.access;
    })();
    try {
      return await this.refreshing;
    } finally {
      this.refreshing = null;
    }
  }

  keep(session, fallbackName) {
    store("retrora.access", session.access);
    if (session.refresh) store("retrora.refresh", session.refresh);
    store("retrora.user", session.username || fallbackName || "Player");
  }

  /// Signs back in from the stored tokens; false when there is no usable login.
  async restore(params) {
    if (isLocal() && params.get("auth") === "0") {
      this.user = "Tester";
      this.admin = false;
      return true;
    }
    const access = readKey("retrora.access");
    if (access) {
      try { await this.me(access); return true; } catch (e) {}
    }
    try {
      await this.me(await this.refresh());
      return true;
    } catch (e) {
      if (access || readKey("retrora.refresh")) forget();
      return false;
    }
  }

  async login(username, password) {
    const session = await this.call("/api/v1/auth/login", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ username, password }),
    });
    this.keep(session, username);
    await this.me(session.access);
    return this.user;
  }

  /// A fresh access token for the match socket.
  async token() {
    const access = readKey("retrora.access");
    if (access) {
      try { await this.me(access); return access; } catch (e) {}
    }
    return this.refresh();
  }

  signOut() {
    forget();
    this.user = null;
    this.admin = false;
  }
}

// The build's own front-end art, from the hosted paks.
export const ART = {
  loading: "/game/ui/foundation/textures/loadingscreens/fort_load_battleroyale",
  br: "/game/ui/login/subgameselect/textures/t_battleroyalekeyart",
  stw: "/game/ui/foundation/textures/loadingscreens/fort_load_atlas",
  wordmark: "/game/ui/foundation/textures/logo/t-logo-wordmark-1024x256",
  // The HUD: each weapon's own icon (its item's SmallPreviewImage), the materials, the build bar.
  w_pickaxe: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-pick",
  w_rifle: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-machinegun-01",
  w_scar: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-scar",
  w_shotgun: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-crusader",
  w_pistol: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-vigilante",
  w_smg: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-pistol-auto",
  w_revolver: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-sixshooter",
  w_tactical_shotgun: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-longarm-enforcer-athena",
  h_bandage: "/game/ui/foundation/textures/icons/items/t-icon-medbandage",
  h_medkit: "/game/ui/foundation/textures/icons/items/t-icon-medkit",
  h_shield: "/game/ui/foundation/textures/icons/items/t-icon-items-mineralpowder-06",
  m_wood: "/game/ui/fort_hud/icon_wood",
  m_stone: "/game/ui/fort_hud/icon_stone",
  m_metal: "/game/ui/fort_hud/icon_metal",
  hud_alive: "/game/athena/hud/art/aliveico",
  hud_kills: "/game/athena/hud/art/killsico",
  hud_death: "/game/athena/hud/art/dedbanner",
  hud_victory: "/game/athena/hud/art/winbanner",
  b_wall: "/game/ui/fort_quickbar/icon_building_wall",
  b_floor: "/game/ui/fort_quickbar/icon_building_floor",
  b_stairs: "/game/ui/fort_quickbar/icon_building_stair",
  b_roof: "/game/ui/fort_quickbar/icon_building_roof",
  // The first loading screen's yellow tag (FortniteLoadingScreen "EARLY ACCESS" is written on it).
  early_access: "/game/ui/foundation/textures/loadingscreens/t-loading-earlyaccessplate",
  // AthenaLobby: its top-left logo, the tab texture, the banner (HB-Banner-Base with the default icon), currency, party.
  br_logo: "/game/ui/foundation/textures/battleroyale/logo/fortnite-br-logo",
  tab: "/game/ui/foundation/textures/buttons/t-tab-secondary-base-32x64",
  banner_base: "/game/ui/homebase/bannerwidget/hb-banner-base",
  banner_icon: "/game/ui/foundation/textures/banner/standard/t-banners-icons-arrow-l",
  vbucks: "/game/ui/foundation/textures/icons/currency/t-vbuck-64",
  friends: "/game/ui/foundation/shell/textures/t-icon-friends-s",
  social_profile: "/game/ui/friends_ui/social/lg_defaultprofile_white",
  social_add: "/game/ui/friends_ui/social/lg_addperson_white",
  social_settings: "/game/ui/friends_ui/social/lg_socialsettings_white",
  social_back: "/game/ui/friends_ui/social/arrow",
  social_search: "/game/ui/friends_ui/social/search",
  season_lock: "/game/ui/foundation/textures/icons/locks/t-icon-lock-24",
  season_xp: "/game/ui/foundation/textures/icons/items/t-fnbr-seasonalxp",
};

// [family, package, weight, file extension]: Burbank for headings, Noto Sans (a .ufont is a plain TrueType file) for text.
export const FONTS = [
  ["Burbank Big", "/game/slate/fonts/burbankbigcondensed-black", "900", "otf"],
  ["Burbank Big Regular", "/game/slate/fonts/burbankbigregular-black", "900", "otf"],
  ["Burbank Big Regular", "/game/slate/fonts/burbankbigregular-bold", "700", "otf"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-black", "900", "otf"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-bold", "700", "otf"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-medium", "500", "otf"],
  ["Noto Sans", "/game/ui/foundation/fonts/notosans-regular", "400", "ufont"],
  ["Noto Sans", "/game/ui/foundation/fonts/notosans-bold", "700", "ufont"],
];

function blobOf(rgba, w, h, maxSide = 0) {
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  canvas.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(rgba), w, h), 0, 0);
  if (maxSide > 0 && Math.max(w, h) > maxSide) {
    const thumbnail = document.createElement("canvas");
    const scale = maxSide / Math.max(w, h);
    thumbnail.width = Math.max(1, Math.round(w * scale));
    thumbnail.height = Math.max(1, Math.round(h * scale));
    thumbnail.getContext("2d").drawImage(canvas, 0, 0, thumbnail.width, thumbnail.height);
    return new Promise(resolve => thumbnail.toBlob(resolve, "image/png"));
  }
  return new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
}

export async function cosmeticMedia(kind, path, engine, source) {
  if (!["banner", "music"].includes(kind) || typeof path !== "string" || path.length > 512 || !/^\/game\/(?:[a-z0-9_-]+\/)*[a-z0-9_-]+$/i.test(path)) throw new Error("Invalid cosmetic media asset.");
  if (kind === "music") {
    const bytes = await source.sound(path);
    if (!(bytes instanceof Uint8Array) || bytes.length < 4 || bytes.length > 32 * 1024 * 1024 || bytes[0] !== 79 || bytes[1] !== 103 || bytes[2] !== 103 || bytes[3] !== 83) throw new Error("The selected music has no supported audio stream.");
    return new Blob([bytes], { type: "audio/ogg" });
  }
  const [header, exports, bulk] = await source.package(path);
  if (!header.length) throw new Error("The selected banner asset is missing.");
  const texture = engine.texture_rgba_max(header, exports, bulk, 128);
  if (texture.length < 8) throw new Error("The selected banner is unreadable.");
  const dimensions = new DataView(texture.buffer, texture.byteOffset, 8);
  const width = dimensions.getUint32(0, true), height = dimensions.getUint32(4, true);
  if (!width || !height || width > 1024 || height > 1024 || texture.length !== 8 + width * height * 4) throw new Error("The selected banner has invalid dimensions.");
  return blobOf(texture.subarray(8), width, height, 128);
}

/// Each picture becomes `--art-<name>` on the page and `art-<name>` on <html> once it is there.
export async function loadArt(engine, source, onError, names = null) {
  const root = document.documentElement;
  const requested = names == null ? null : new Set(names);
  const entries = Object.entries(ART).filter(([name]) => (!requested || requested.has(name)) && !root.classList.contains(`art-${name}`));
  for (let offset = 0; offset < entries.length; offset += 6) {
    await Promise.all(entries.slice(offset, offset + 6).map(async ([name, path]) => {
      try {
        const [header, uexp, ubulk] = await source.package(path);
        if (!header.length) throw new Error("not in the hosted paks");
        const texture = engine.texture_rgba_max(header, uexp, ubulk, 2048);
        const dv = new DataView(texture.buffer, texture.byteOffset, 8);
        const pixels = texture.subarray(8);
        const blob = await blobOf(pixels, dv.getUint32(0, true), dv.getUint32(4, true));
        root.style.setProperty(`--art-${name}`, `url("${URL.createObjectURL(blob)}")`);
        root.classList.add(`art-${name}`);
      } catch (e) {
        if (onError) onError(name, e);
      }
    }));
  }
}

const FONT_FILES = {
  "/game/slate/fonts/burbankbigcondensed-black": "burbankbigcondensed-black.otf",
  "/game/slate/fonts/burbankbigregular-black": "burbankbigregular-black.otf",
  "/game/slate/fonts/burbankbigregular-bold": "burbankbigregular-black.otf",
  "/game/slate/fonts/burbanksmall-black": "burbanksmall-black.otf",
  "/game/slate/fonts/burbanksmall-bold": "burbanksmall-bold.otf",
  "/game/slate/fonts/burbanksmall-medium": "burbanksmall-bold.otf",
  "/game/ui/foundation/fonts/notosans-regular": "notosans-regular.otf",
  "/game/ui/foundation/fonts/notosans-bold": "notosans-regular.otf",
};

async function fontBytes(source, path, ext) {
  try {
    const bytes = await source.file(path, ext || "otf");
    if (bytes?.byteLength || bytes?.length) return bytes;
  } catch (_) {}
  const file = FONT_FILES[path.toLowerCase()];
  if (!file) throw new Error(`${path} has no local font fallback`);
  const response = await fetch(`./fonts/${file}`);
  if (!response.ok) throw new Error(`font fallback ${file}: HTTP ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
}

export async function loadFonts(source, onError) {
  await Promise.all(FONTS.map(async ([family, path, weight, ext]) => {
    try {
      const bytes = await fontBytes(source, path, ext);
      const face = new FontFace(family, bytes, { weight });
      await face.load();
      document.fonts.add(face);
    } catch (e) {
      if (onError) onError(path, e);
    }
  }));
  document.documentElement.classList.add("fonts");
}

/// Keys typed into a text field stay there: the engine listens on the window for movement keys.
export function keepTypingFromTheGame() {
  document.addEventListener("keydown", (e) => {
    const t = e.target;
    if (t && (t.tagName === "INPUT" && !["checkbox", "range"].includes(t.type) || t.tagName === "TEXTAREA") && e.code !== "Escape") e.stopPropagation();
  });
}

// Menus with a controller: the d-pad or left stick moves the focus to the nearest control that way, A presses, B goes back.

export function connectedGamepad(source = globalThis.navigator) {
  try {
    const pads = source?.getGamepads ? Array.from(source.getGamepads()).filter(pad => pad?.connected) : [];
    return pads.find(pad => pad.mapping === "standard") || pads[0] || null;
  } catch { return null; }
}

export function focusables(root) {
  return [...root.querySelectorAll("button, input, select, a[href]")].filter((el) => !el.disabled && el.getClientRects().length && !el.closest(".hidden"));
}

export function moveFocus(root, dx, dy) {
  const list = focusables(root);
  if (!list.length) return;
  const current = list.includes(document.activeElement) ? document.activeElement : null;
  if (!current) {
    (list.find(element => element.hasAttribute("data-first")) || list[0]).focus();
    return;
  }
  const a = current.getBoundingClientRect();
  const ax = a.left + a.width / 2, ay = a.top + a.height / 2;
  let best = null, bestScore = Infinity;
  for (const el of list) {
    if (el === current) continue;
    const b = el.getBoundingClientRect();
    const vx = b.left + b.width / 2 - ax, vy = b.top + b.height / 2 - ay;
    const along = vx * dx + vy * dy;
    if (along <= 4) continue;
    const score = along + Math.abs(vx * dy - vy * dx) * 2;
    if (score < bestScore) { best = el; bestScore = score; }
  }
  if (best) best.focus();
}

/// Left and right on a slider or a list change it, as on a console.
export function adjust(el, dir) {
  if (el.tagName === "INPUT" && el.type === "range") {
    const step = Number(el.step) || 1;
    el.value = String(Math.min(Number(el.max), Math.max(Number(el.min), Number(el.value) + dir * step)));
  } else if (el.tagName === "SELECT") {
    el.selectedIndex = Math.min(el.options.length - 1, Math.max(0, el.selectedIndex + dir));
  } else {
    return false;
  }
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
  return true;
}

export function activate(el) {
  if (!el) return;
  if (el.tagName === "INPUT" && !["checkbox", "button", "submit"].includes(el.type)) {
    el.focus();
    return;
  }
  el.click();
}

const REPEAT_FIRST = 0.35;
const REPEAT_NEXT = 0.14;

/// Turns a pad's d-pad, stick and face buttons into menu moves with key-repeat. `step` returns what happened.
export class MenuPad {
  constructor() {
    this.held = null;
    this.next = 0;
  }

  reset() {
    this.held = null;
    this.next = 0;
  }

  direction(axes, down) {
    const [x, y] = [axes[0] || 0, axes[1] || 0];
    if (down[12] || y < -0.6) return [0, -1];
    if (down[13] || y > 0.6) return [0, 1];
    if (down[14] || x < -0.6) return [-1, 0];
    if (down[15] || x > 0.6) return [1, 0];
    return null;
  }

  step(axes, down, pressed, now) {
    const dir = this.direction(axes, down);
    let move = null;
    const key = dir ? dir.join() : null;
    if (key !== this.held) {
      this.held = key;
      if (dir) { move = dir; this.next = now + REPEAT_FIRST; }
    } else if (dir && now >= this.next) {
      move = dir;
      this.next = now + REPEAT_NEXT;
    }
    // Shoulders page between tabs, as on a console: LB is button 4, RB is button 5.
    const tab = pressed[5] ? 1 : pressed[4] ? -1 : 0;
    return { move, tab, accept: pressed[0], back: pressed[1], start: pressed[9] };
  }
}

/// A short rumble, where the browser and the pad allow it.
export function rumble(gamepad, strong, ms) {
  const actuator = gamepad && gamepad.vibrationActuator;
  if (!actuator || !actuator.playEffect) return;
  actuator.playEffect("dual-rumble", { duration: ms, strongMagnitude: strong, weakMagnitude: Math.min(1, strong + 0.2) }).catch(() => {});
}

const weaponFireSounds = new Map([
  ["Assault Rifle", "rifle"],
  ["Striker AR", "rifle"],
  ["Enforcer AR", "rifle"],
  ["Pump Shotgun", "pump_shotgun"],
  ["Hammer Pump Shotgun", "pump_shotgun"],
  ["Tactical Shotgun", "tactical_shotgun"],
  ["Frenzy Auto Shotgun", "tactical_shotgun"],
  ["Pistol", "pistol"],
  ["Ranger Pistol", "pistol"],
  ["Submachine Gun", "submachine_gun"],
  ["Thunder Burst SMG", "submachine_gun"],
  ["Revolver", "revolver"],
]);

export class GameAudio {
  constructor() {
    this.context = null;
    this.audio = null;
    this.base = audioFilesBase();
    this.loop = null;
    this.previous = null;
    this.stepAt = 0;
    this.stormAt = 0;
    this.ambience = null;
    this.musicLevel = 1;
    this.effectsLevel = 1;
    const probe = globalThis.document?.createElement?.("audio");
    this.ext = typeof probe?.canPlayType === "function" && !probe.canPlayType('audio/ogg; codecs="vorbis"') ? ".m4a" : ".ogg";
  }

  unlock() {
    if (!this.context) {
      const Context = globalThis.AudioContext || globalThis.webkitAudioContext;
      if (Context) this.context = new Context();
    }
    if (this.context && this.context.state === "suspended") this.context.resume().catch(() => {});
  }

  play(name, loop = false, volume = 0.45) {
    if (typeof globalThis.Audio !== "function") return false;
    const source = new globalThis.Audio(name === "lobby" && this.lobbyTrack ? this.lobbyTrack : this.base + name + this.ext);
    const level = name === "lobby" ? this.musicLevel : this.effectsLevel;
    source.volume = Math.min(1, Math.max(0, volume * level));
    source.loop = loop;
    source.preload = "auto";
    source.play().catch(() => {});
    if (loop) {
      if (this.loop) this.loop.pause();
      this.loop = source;
      this.loopBaseVolume = volume;
      this.loopMusic = name === "lobby";
    } else {
      this.oneshots = this.oneshots || [];
      this.oneshots.push(source);
      while (this.oneshots.length > 24) {
        const old = this.oneshots.shift();
        try { old.pause(); old.src = ""; } catch (_) {}
      }
      source.addEventListener?.("ended", () => {
        const index = this.oneshots?.indexOf(source) ?? -1;
        if (index >= 0) this.oneshots.splice(index, 1);
      }, { once: true });
    }
    return true;
  }

  social(event) {
    const count = { incoming: 4, sent: 2, accepted: 3 }[event];
    if (!count || typeof globalThis.Audio !== "function") return false;
    this.socialAudio?.pause();
    const variant = String(1 + Math.floor(Math.random() * count)).padStart(2, "0");
    const source = new globalThis.Audio(`${this.base}friend_${event}_${variant}${this.ext}`);
    source.volume = 0.65 * this.effectsLevel;
    source.preload = "auto";
    source.play().catch(() => {});
    this.socialAudio = source;
    return true;
  }

  setLobbyTrack(url) {
    if (url !== null && (typeof url !== "string" || !url.startsWith("blob:"))) throw new Error("Invalid lobby music source.");
    if ((this.lobbyTrack || null) === url) return;
    this.lobbyTrack = url;
    if (this.ambience) this.play("lobby", true, 0.28);
  }

  setLevels(music, effects) {
    this.musicLevel = Number.isFinite(music) ? Math.min(1, Math.max(0, music)) : 1;
    this.effectsLevel = Number.isFinite(effects) ? Math.min(1, Math.max(0, effects)) : 1;
    if (this.loop) this.loop.volume = Math.min(1, this.loopBaseVolume * (this.loopMusic ? this.musicLevel : this.effectsLevel));
    for (const source of this.emoteSources || []) source.volume = 0.45 * this.effectsLevel;
    if (this.socialAudio) this.socialAudio.volume = 0.65 * this.effectsLevel;
  }


  setAmbience(enabled) {
    if (this.ambience === enabled) return;
    this.ambience = enabled;
    if (!enabled) {
      this.preview?.pause();
      if (this.loop) this.loop.pause();
      this.loop = null;
    } else this.play("lobby", true, 0.28);
  }

  updateEmote(elapsed, kind = "dance") {
    const duration = kind === "hoppindih" ? 7 : kind === "pony" ? 2.5666666 : 205 / 30;
    if (!Number.isFinite(elapsed) || elapsed < 0 || elapsed >= duration) {
      for (const source of this.emoteSources || []) source.pause();
      this.emoteSources = [];
      this.emoteElapsed = null;
      return;
    }
    if (this.emoteElapsed == null || this.emoteKind !== kind) {
      for (const source of this.emoteSources || []) source.pause();
      this.emoteSources = [];
      this.emoteEvents = new Set();
      this.emoteElapsed = null;
      this.emoteKind = kind;
      this.emoteMusic = kind === "pony" ? (Math.random() < 0.5 ? "pony_a" : "pony_b") : danceAudioVariant();
    }
    elapsed = Math.max(elapsed, this.emoteElapsed || 0);
    this.emoteElapsed = elapsed;
    const events = kind === "hoppindih" ? [[0, "hoppindih", 5.784]] : kind === "pony" ? [[0.0017485333, this.emoteMusic, 4.303125]] : [[0.042490434, this.emoteMusic, 8.8], [0.3904077, "dance_clap", 0.54833335], [2.4144893, "dance_clap", 0.54833335]];
    for (const [index, [at, sound, duration]] of events.entries()) {
      if (elapsed < at || this.emoteEvents.has(index)) continue;
      this.emoteEvents.add(index);
      if (elapsed - at >= duration || typeof globalThis.Audio !== "function") continue;
      const source = new globalThis.Audio(this.base + sound + (kind === "hoppindih" ? ".mp3" : this.ext));
      source.loop = false;
      source.volume = 0.45 * this.effectsLevel;
      source.currentTime = elapsed - at;
      if (kind === "hoppindih" && typeof source.addEventListener === "function") {
        source.addEventListener("ended", () => {
          if (this.emoteKind === kind && this.emoteSources.includes(source)) this.onEmoteEnd?.(kind);
        }, { once: true });
      }
      source.play().catch(() => {});
      this.emoteSources = this.emoteSources || [];
      this.emoteSources.push(source);
      while (this.emoteSources.length > 4) {
        const old = this.emoteSources.shift();
        try { old.pause(); old.src = ""; } catch (_) {}
      }
    }
  }

  update(screen, state, now = performance.now() / 1000) {
    const before = this.previous;
    if (screen === "lobby") this.dropPlayed = false;
    if (before?.phase === "bus" && state?.phase !== "bus") {
      this.loop?.pause();
      this.loop = null;
    }
    this.setAmbience(screen === "lobby");
    if (!state) {
      this.previous = null;
      return;
    }
    if (state.phase === "bus") this.dropPlayed = false;
    if (before && state.phase !== before.phase) {
      if (before.phase === "bus" && (state.phase === "skydive" || state.phase === "glide") && !this.dropPlayed) {
        this.play("drop");
        this.dropPlayed = true;
      }
      if (state.phase === "glide") this.play("glider");
      if (before.phase === "glide" && (state.phase === "ground" || state.phase === "skydive")) this.play("glider_close");
      if (state.phase === "bus") this.play("bus", true, 0.35);
    }
    if (!before && state.phase === "bus") this.play("bus", true, 0.35);
    const leftBus = before?.phase === "bus";
    if (!leftBus && state.jump_events > (before?.jump_events ?? 0) && (state.phase === "ground" || state.phase === "warmup")) this.play("jump");
    const landed = state.land_events > (before?.land_events ?? 0);
    if (landed && (state.phase === "ground" || state.phase === "warmup")) this.play("land");
    if (before && Number.isFinite(state.harvest_swings) && Number.isFinite(before.harvest_swings) && state.harvest_swings > before.harvest_swings && state.weapon === "Pickaxe") {
      this.play(`pickaxe_swing_${String(1 + state.harvest_swings % 4).padStart(2, "0")}`);
    }
    if (before && state.weapon === "Pickaxe" && state.hit && !before.hit) this.play("pickaxe");
    const fireSound = weaponFireSounds.get(state.weapon);
    const fired = before && fireSound && (
      (Number.isFinite(state.fire_events) && Number.isFinite(before.fire_events) && state.fire_events !== before.fire_events)
      || (state.weapon === before.weapon && state.slot === before.slot && Number.isFinite(state.loaded) && Number.isFinite(before.loaded) && state.loaded < before.loaded && !state.reloading)
    );
    if (fired) this.play(fireSound);
    if (before && state.reloading && !before.reloading) this.play("ui");
    if (before && state.edit_events !== before.edit_events) this.play("build");
    if (before && state.break_events !== before.break_events) this.play("llama_break");
    if (before && state.materials && before.materials && state.materials.reduce((sum, value, index) => sum + value - before.materials[index], 0) < 0) this.play("build");
    if (before && state.health < before.health) this.play("hurt");
    if (!landed && state.grounded && before?.grounded && state.pos && before.pos && (state.phase === "ground" || state.phase === "warmup")) {
      const moved = Math.hypot(state.pos[0] - before.pos[0], state.pos[1] - before.pos[1]);
      if (moved > 9 && now >= this.stepAt) {
        this.play("footstep", false, 0.22);
        this.stepAt = now + 0.42;
      }
    }
    const outside = state.storm && state.phase === "ground" && Math.hypot(state.pos[0] - state.storm.center[0], state.pos[1] - state.storm.center[1]) > state.storm.radius;
    if (outside && now >= this.stormAt) {
      this.play("storm", false, 0.22);
      this.stormAt = now + 4;
    }
    this.previous = state;
    if (before && state.ended && !before.ended && state.ended.won) this.play("victory");
  }
}

export class BotPolicyGpu {
  constructor() {
    this.device = null;
    this.pending = false;
    this.initializing = null;
    this.failed = false;
    this.lastPump = 0;
    this.lastTick = null;
    this.generation = null;
    this.status = "idle";
    this.dispatches = 0;
  }

  async initialize(model) {
    if (!globalThis.navigator?.gpu) throw new Error("WebGPU is unavailable for bot inference.");
    if (model.inputs !== 7 || model.hidden !== 24 || model.outputs !== 5 || model.w1.length !== 168 || model.b1.length !== 24 || model.w2.length !== 120 || model.b2.length !== 5) throw new Error("The bot model dimensions are invalid.");
    const weights = new Float32Array([...model.w1, ...model.b1, ...model.w2, ...model.b2]);
    if (weights.some(value => !Number.isFinite(value))) throw new Error("The bot model contains invalid weights.");
    const adapter = await navigator.gpu.requestAdapter({ powerPreference: "low-power" });
    if (!adapter) throw new Error("A WebGPU adapter is unavailable for bot inference.");
    const device = await adapter.requestDevice();
    this.device = device;
    device.lost.then(() => { this.failed = true; this.status = "device lost; using existing bot controls"; });
    const shader = device.createShaderModule({ code: `
struct Values { values: array<f32> }
@group(0) @binding(0) var<storage, read> inputs: Values;
@group(0) @binding(1) var<storage, read> weights: Values;
@group(0) @binding(2) var<storage, read_write> outputs: Values;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let row = id.x;
  if row >= u32(inputs.values[0]) { return; }
  var hidden: array<f32, 24>;
  for (var h = 0u; h < 24u; h++) {
    var sum = weights.values[168u + h];
    for (var i = 0u; i < 7u; i++) { sum += inputs.values[1u + row * 7u + i] * weights.values[h * 7u + i]; }
    hidden[h] = max(sum, 0.0);
  }
  for (var action = 0u; action < 5u; action++) {
    var sum = weights.values[312u + action];
    for (var h = 0u; h < 24u; h++) { sum += hidden[h] * weights.values[192u + action * 24u + h]; }
    outputs.values[row * 5u + action] = sum;
  }
}` });
    this.pipeline = await device.createComputePipelineAsync({ layout: "auto", compute: { module: shader, entryPoint: "main" } });
    this.inputs = device.createBuffer({ size: (1 + 99 * 7) * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    this.weights = device.createBuffer({ size: weights.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
    this.outputs = device.createBuffer({ size: 99 * 5 * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
    this.readback = device.createBuffer({ size: 99 * 5 * 4, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
    device.queue.writeBuffer(this.weights, 0, weights);
    this.bindGroup = device.createBindGroup({ layout: this.pipeline.getBindGroupLayout(0), entries: [this.inputs, this.weights, this.outputs].map((buffer, binding) => ({ binding, resource: { buffer } })) });
    this.status = "WebGPU";
  }

  async infer(requests) {
    if (!this.device || this.failed || !Array.isArray(requests) || !requests.length || requests.length > 99) throw new Error("The bot inference batch is invalid.");
    const inputs = new Float32Array(1 + requests.length * 7);
    inputs[0] = requests.length;
    requests.forEach((request, row) => {
      if (!Number.isInteger(request.id) || request.features?.length !== 7 || request.features.some(value => !Number.isFinite(value))) throw new Error("A bot inference input is invalid.");
      inputs.set(request.features, 1 + row * 7);
    });
    const device = this.device;
    device.queue.writeBuffer(this.inputs, 0, inputs);
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginComputePass();
    pass.setPipeline(this.pipeline);
    pass.setBindGroup(0, this.bindGroup);
    pass.dispatchWorkgroups(Math.ceil(requests.length / 64));
    pass.end();
    encoder.copyBufferToBuffer(this.outputs, 0, this.readback, 0, requests.length * 5 * 4);
    device.queue.submit([encoder.finish()]);
    await this.readback.mapAsync(GPUMapMode.READ);
    const logits = new Float32Array(this.readback.getMappedRange()).slice(0, requests.length * 5);
    this.readback.unmap();
    if (logits.some(value => !Number.isFinite(value))) throw new Error("Bot inference produced invalid scores.");
    this.dispatches++;
    return { logits, actions: requests.map((request, row) => {
      let best = 0;
      for (let action = 1; action < 5; action++) if (logits[row * 5 + action] > logits[row * 5 + best]) best = action;
      return [request.id, best];
    }) };
  }

  pump(view, active, now) {
    if (!active || !view?.bot_policy_batch || this.pending || now - this.lastPump < 100) return;
    this.lastPump = now;
    const batch = JSON.parse(view.bot_policy_batch());
    if (!batch) { this.generation = null; this.lastTick = null; return; }
    if (this.failed) { if (batch.enabled) view.enable_bot_policy(batch.generation, false); return; }
    if (!batch.requests.length) return;
    if (!this.device) {
      if (!this.initializing) this.initializing = this.initialize(JSON.parse(view.bot_policy_model())).catch(error => { this.failed = true; this.status = error.message; });
      return;
    }
    if (!this.pipeline) return;
    if (!batch.enabled) view.enable_bot_policy(batch.generation, true);
    const key = `${batch.generation}:${batch.tick}`;
    if (key === this.lastTick || !batch.requests.length) return;
    this.lastTick = key;
    this.generation = batch.generation;
    this.pending = true;
    this.infer(batch.requests).then(result => {
      view.apply_bot_policy(batch.generation, batch.tick, JSON.stringify(result.actions));
    }).catch(error => {
      this.failed = true;
      this.status = error.message;
      view.enable_bot_policy(batch.generation, false);
    }).finally(() => { this.pending = false; });
  }
}

export class TeamVoice {
  constructor(onChange = () => {}) {
    this.onChange = onChange;
    this.peers = new Map();
    this.generation = 0;
    this.mode = "push";
    this.volume = 1;
    this.status = "Team voice is off.";
  }

  report(status = this.status) {
    this.status = status;
    this.onChange({ enabled: Boolean(this.stream || this.connecting), ready: Boolean(this.ready), talking: Boolean(this.stream?.getAudioTracks().some(track => track.enabled)), status, playbackBlocked: Boolean(this.playbackBlocked), peers: [...this.peers].map(([id, peer]) => ({ id, name: peer.name, connected: peer.pc.connectionState === "connected" })) });
  }

  async enable({ url, token, match, player }) {
    this.stop();
    const generation = this.generation;
    if (!globalThis.navigator?.mediaDevices?.getUserMedia || !globalThis.RTCPeerConnection) {
      this.report("Team voice needs a browser with microphone support on HTTPS.");
      return false;
    }
    this.connecting = true;
    this.report("Allow microphone access to join team voice.");
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true }, video: false });
      if (this.generation !== generation) { stream.getTracks().forEach(track => track.stop()); return false; }
      this.stream = stream;
      for (const track of stream.getAudioTracks()) {
        track.enabled = false;
        track.addEventListener("ended", () => { if (this.generation === generation) this.stop("The microphone disconnected. Enable team voice to reconnect."); });
      }
      const socket = new WebSocket(url);
      this.socket = socket;
      this.incoming = Promise.resolve();
      socket.addEventListener("open", () => {
        if (this.generation === generation) socket.send(JSON.stringify({ t: "voice_join", protocol: 2, token, match_id: match, player }));
      });
      socket.addEventListener("message", event => {
        if (this.generation !== generation) return;
        this.incoming = this.incoming.then(async () => {
          if (this.generation !== generation) return;
          const message = JSON.parse(event.data);
          await this.receive(message);
        }).catch(() => { if (this.generation === generation) this.report("A teammate could not connect. Disable and enable team voice to retry."); });
      });
      socket.addEventListener("close", () => { if (this.generation === generation) this.stop(this.lastError || "Team voice disconnected. Enable it to reconnect."); });
      socket.addEventListener("error", () => { if (this.generation === generation) this.report("The team voice service could not be reached."); });
      this.connectionTimer = setTimeout(() => { if (this.generation === generation && !this.ready) this.stop("Team voice did not connect. Try again in a moment."); }, 12000);
      this.report("Connecting team voice...");
      return true;
    } catch (error) {
      if (this.generation !== generation) return false;
      this.stop(error?.name === "NotAllowedError" ? "Microphone access was denied. Allow it in browser settings to use team voice." : "The microphone could not be opened. Check your input device and try again.");
      return false;
    }
  }

  stop(status = "Team voice is off.") {
    clearTimeout(this.connectionTimer);
    this.generation++;
    this.ready = false;
    this.connecting = false;
    this.pressed = false;
    this.lastError = null;
    this.playbackBlocked = false;
    const socket = this.socket;
    this.socket = null;
    if (socket) socket.close();
    for (const id of [...this.peers.keys()]) this.removePeer(id);
    const stream = this.stream;
    this.stream = null;
    stream?.getTracks().forEach(track => track.stop());
    this.report(status);
  }

  setMode(mode) {
    this.mode = mode === "open" ? "open" : "push";
    this.updateMicrophone();
  }

  setTalking(pressed) {
    this.pressed = Boolean(pressed);
    this.updateMicrophone();
  }

  updateMicrophone() {
    const enabled = Boolean(this.ready && !globalThis.document?.hidden && (this.mode === "open" || this.pressed));
    this.stream?.getAudioTracks().forEach(track => { track.enabled = enabled; });
    this.report();
  }

  setVolume(volume) {
    this.volume = Number.isFinite(volume) ? Math.min(1, Math.max(0, volume)) : 1;
    for (const peer of this.peers.values()) if (peer.audio) peer.audio.volume = this.volume;
  }

  async resumeAudio() {
    this.playbackBlocked = false;
    for (const peer of this.peers.values()) {
      if (peer.audio) await peer.audio.play().catch(() => { this.playbackBlocked = true; });
    }
    this.report();
  }

  send(to, payload) {
    if (this.socket?.readyState === WebSocket.OPEN) this.socket.send(JSON.stringify({ t: "voice_signal", to, payload }));
  }

  async receive(message) {
    if (message.t === "voice_error") {
      this.lastError = message.reason || "Team voice is unavailable.";
      this.report(this.lastError);
      return;
    }
    if (message.t === "voice_ready") {
      clearTimeout(this.connectionTimer);
      this.you = message.you;
      this.iceServers = Array.isArray(message.ice_servers) ? message.ice_servers : [];
      this.ready = true;
      this.connecting = false;
      this.updateMicrophone();
    }
    if (message.t === "voice_ready" || message.t === "voice_peers") {
      const peers = (Array.isArray(message.peers) ? message.peers : []).filter(peer => Number.isInteger(peer.id) && peer.id !== this.you).slice(0, 3);
      const wanted = new Set(peers.map(peer => peer.id));
      for (const id of [...this.peers.keys()]) if (!wanted.has(id)) this.removePeer(id);
      for (const { id, name, generation } of peers) {
        const previous = this.peers.get(id);
        const peer = this.peerFor(id, generation, String(name || "Teammate"));
        if (peer && peer !== previous && this.you < id) await this.offer(id, peer);
      }
      this.report(peers.length ? "Team voice connected." : "Team voice connected. Waiting for teammates to enable it.");
    } else if (message.t === "voice_signal" && this.ready && Number.isInteger(message.from) && message.from !== this.you) {
      const peer = this.peerFor(message.from, message.generation);
      if (!peer) return;
      const isCurrent = () => this.peers.get(message.from) === peer;
      const payload = message.payload;
      if (payload?.kind === "description") {
        if (payload.type === "offer" && peer.pc.signalingState !== "stable") return;
        await peer.pc.setRemoteDescription({ type: payload.type, sdp: payload.sdp });
        for (const candidate of peer.pending.splice(0)) {
          if (!isCurrent()) return;
          await peer.pc.addIceCandidate(candidate);
        }
        if (payload.type === "offer") {
          if (!isCurrent()) return;
          const answer = await peer.pc.createAnswer();
          if (!isCurrent()) return;
          await peer.pc.setLocalDescription(answer);
          if (isCurrent()) this.send(message.from, { kind: "description", type: peer.pc.localDescription.type, sdp: peer.pc.localDescription.sdp });
        }
      } else if (payload?.kind === "candidate") {
        const candidate = { candidate: payload.candidate, sdpMid: payload.sdp_mid, sdpMLineIndex: payload.sdp_m_line_index, usernameFragment: payload.username_fragment };
        if (peer.pc.remoteDescription) await peer.pc.addIceCandidate(candidate);
        else if (peer.pending.length < 64) peer.pending.push(candidate);
      }
    }
  }

  peerFor(id, generation, name) {
    const active = this.peers.get(id);
    if (active && generation !== undefined && active.generation !== undefined) {
      if (generation < active.generation) return null;
      if (generation > active.generation) this.removePeer(id);
    }
    const peer = this.peers.get(id) || this.addPeer(id, name || active?.name || "Teammate");
    if (name) peer.name = name;
    if (generation !== undefined) peer.generation = generation;
    return peer;
  }

  addPeer(id, name) {
    if (this.peers.size >= 3) throw new Error("Team voice is full.");
    const pc = new RTCPeerConnection({ iceServers: this.iceServers, bundlePolicy: "max-bundle" });
    const peer = { pc, name, pending: [], audio: null };
    this.peers.set(id, peer);
    const isCurrent = () => this.peers.get(id) === peer;
    for (const track of this.stream.getAudioTracks()) pc.addTrack(track, this.stream);
    pc.addEventListener("icecandidate", event => {
      if (!isCurrent() || !event.candidate) return;
      const candidate = event.candidate;
      this.send(id, { kind: "candidate", candidate: candidate.candidate, sdp_mid: candidate.sdpMid, sdp_m_line_index: candidate.sdpMLineIndex, username_fragment: candidate.usernameFragment });
    });
    pc.addEventListener("track", event => {
      if (!isCurrent()) return;
      const audio = peer.audio || new Audio();
      peer.audio = audio;
      audio.autoplay = true;
      audio.volume = this.volume;
      audio.srcObject = event.streams[0] || new MediaStream([event.track]);
      audio.play().catch(() => { if (isCurrent()) { this.playbackBlocked = true; this.report(); } });
    });
    pc.addEventListener("connectionstatechange", () => {
      if (!isCurrent()) return;
      this.report(pc.connectionState === "failed" ? "A teammate connection failed. Reconnect team voice to retry." : this.status);
    });
    return peer;
  }

  async offer(id, peer) {
    const offer = await peer.pc.createOffer();
    if (this.peers.get(id) !== peer) return;
    await peer.pc.setLocalDescription(offer);
    if (this.peers.get(id) === peer) this.send(id, { kind: "description", type: peer.pc.localDescription.type, sdp: peer.pc.localDescription.sdp });
  }

  removePeer(id) {
    const peer = this.peers.get(id);
    if (!peer) return;
    this.peers.delete(id);
    peer.pc.close();
    if (peer.audio) { peer.audio.pause(); peer.audio.srcObject = null; }
  }
}
export function defaultGraphicsQuality(touch, device = globalThis.navigator) {
  const memory = device?.deviceMemory;
  const cores = device?.hardwareConcurrency;
  const limitedMemory = Number.isFinite(memory) && memory > 0 && memory <= 8;
  const limitedCores = Number.isFinite(cores) && cores > 0 && cores <= 4;
  return touch || limitedMemory || limitedCores ? "low" : "medium";
}

/// True on a machine the browser reports as 4 GB or less, or with two cores or fewer. Used to shrink
/// the render targets and the minimap, which are the two allocations that grow with the window.
let lowMemoryForced = false;

/// The settings toggle, for a machine the browser reports as larger than it plays like.
export function setLowMemory(value) {
  lowMemoryForced = Boolean(value);
  return lowMemoryForced;
}

export function lowMemory(device = globalThis.navigator) {
  if (lowMemoryForced) return true;
  const memory = device?.deviceMemory;
  const cores = device?.hardwareConcurrency;
  if (Number.isFinite(memory) && memory > 0 && memory <= 4) return true;
  return Number.isFinite(cores) && cores > 0 && cores <= 2;
}

/// The largest square the minimap may allocate, and the largest pixel budget a 3D canvas may use.
/// Both halve on a 4 GB machine, which is where the tab was being killed.
export function renderBudget(device = globalThis.navigator) {
  return lowMemory(device) ? { minimap: 512, pixels: 1280000, dpr: 1 } : { minimap: 1024, pixels: 2073600, dpr: 1.5 };
}
