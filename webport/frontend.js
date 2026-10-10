// The browser front end around the engine: sign-in, the build's own art and fonts, and menus a controller can drive.

export const KEYS = ["retrora.access", "retrora.refresh", "retrora.user"];

export function isLocal() {
  return location.hostname === "127.0.0.1" || location.hostname === "localhost";
}

/// `?api=` points the page at another API, on a local test page only.
export function apiBase(params) {
  const asked = params.get("api");
  if (asked && isLocal() && /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?\/?$/.test(asked)) return asked.replace(/\/$/, "");
  return "https://api.retrora.org";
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
    const refresh = readKey("retrora.refresh");
    if (!refresh) throw new Error("No saved login.");
    const session = await this.call("/api/v1/auth/refresh", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ refresh }),
    });
    if (!session.access) throw new Error("The refresh gave no access token.");
    this.keep(session, readKey("retrora.user"));
    return session.access;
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
      this.admin = params.get("admin") === "1";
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
  w_shotgun: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-crusader",
  w_pistol: "/game/ui/foundation/textures/icons/weapons/items/t-icon-weapons-sk-vigilante",
  m_wood: "/game/ui/fort_hud/icon_wood",
  m_stone: "/game/ui/fort_hud/icon_stone",
  m_metal: "/game/ui/fort_hud/icon_metal",
  b_wall: "/game/ui/fort_quickbar/icon_building_wall",
  b_floor: "/game/ui/fort_quickbar/icon_building_floor",
  b_stairs: "/game/ui/fort_quickbar/icon_building_stair",
  b_roof: "/game/ui/fort_quickbar/icon_building_roof",
};

export const FONTS = [
  ["Burbank Big", "/game/slate/fonts/burbankbigcondensed-black", "900"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-black", "900"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-bold", "700"],
  ["Burbank Small", "/game/slate/fonts/burbanksmall-medium", "500"],
];

// The loading screen's empty side is stored black and drawn over Fortnite blue: key it out.
const KEY_BLACK = new Set(["loading"]);

function keyBlack(rgba) {
  for (let i = 0; i < rgba.length; i += 4) {
    const bright = Math.max(rgba[i], rgba[i + 1], rgba[i + 2]);
    if (bright < 20) rgba[i + 3] = Math.min(rgba[i + 3], Math.max(0, (bright - 4) * 16));
  }
}

function blobOf(rgba, w, h) {
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  canvas.getContext("2d").putImageData(new ImageData(new Uint8ClampedArray(rgba), w, h), 0, 0);
  return new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
}

/// Each picture becomes `--art-<name>` on the page and `art-<name>` on <html> once it is there.
export async function loadArt(engine, source, onError) {
  const root = document.documentElement;
  await Promise.all(Object.entries(ART).map(async ([name, path]) => {
    try {
      const [header, uexp, ubulk] = await source.package(path);
      if (!header.length) throw new Error("not in the hosted paks");
      const texture = engine.texture_rgba_max(header, uexp, ubulk, 2048);
      const dv = new DataView(texture.buffer, texture.byteOffset, 8);
      const pixels = texture.subarray(8);
      if (KEY_BLACK.has(name)) keyBlack(pixels);
      const blob = await blobOf(pixels, dv.getUint32(0, true), dv.getUint32(4, true));
      root.style.setProperty(`--art-${name}`, `url("${URL.createObjectURL(blob)}")`);
      root.classList.add(`art-${name}`);
    } catch (e) {
      if (onError) onError(name, e);
    }
  }));
}

export async function loadFonts(source, onError) {
  await Promise.all(FONTS.map(async ([family, path, weight]) => {
    try {
      const bytes = await source.file(path, "otf");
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
  }, true);
}

// Menus with a controller: the d-pad or left stick moves the focus to the nearest control that way, A presses, B goes back.

export function focusables(root) {
  return [...root.querySelectorAll("button, input, select, a[href]")].filter((el) => !el.disabled && el.getClientRects().length && !el.closest(".hidden"));
}

export function moveFocus(root, dx, dy) {
  const list = focusables(root);
  if (!list.length) return;
  const current = list.includes(document.activeElement) ? document.activeElement : null;
  if (!current) {
    (root.querySelector("[data-first]") || list[0]).focus();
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
    return { move, accept: pressed[0], back: pressed[1], start: pressed[9] };
  }
}

/// A short rumble, where the browser and the pad allow it.
export function rumble(gamepad, strong, ms) {
  const actuator = gamepad && gamepad.vibrationActuator;
  if (!actuator || !actuator.playEffect) return;
  actuator.playEffect("dual-rumble", { duration: ms, strongMagnitude: strong, weakMagnitude: Math.min(1, strong + 0.2) }).catch(() => {});
}
