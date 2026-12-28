const keys = ["retrora.access", "retrora.refresh", "retrora.user"];

export function accountHome(page = location) {
  void page;
  return "/portal/";
}

export function apiBase(params, page = location) {
  const requested = params.get("api");
  return ["localhost", "127.0.0.1"].includes(page.hostname) && /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?\/?$/.test(requested || "")
    ? requested.replace(/\/$/, "") : "https://api.retrora.org";
}

export function readKey(key) {
  for (const name of ["localStorage", "sessionStorage"]) {
    try {
      const value = globalThis[name].getItem(key);
      if (value) return value;
    } catch {}
  }
  return null;
}

function store(key, value) {
  let saved = false;
  for (const name of ["localStorage", "sessionStorage"]) {
    try {
      if (value === null || saved) globalThis[name].removeItem(key);
      else { globalThis[name].setItem(key, value); saved = true; }
    } catch {}
  }
  if (value !== null && !saved) throw new Error("Your browser could not save the refreshed session. Enable site storage and try again.");
}

export function forget() {
  for (const key of keys) store(key, null);
}

export class Auth {
  constructor(api) {
    this.api = api;
    this.user = null;
    this.admin = false;
  }

  async call(path, options = {}) {
    const response = await fetch(this.api + path, options);
    let body = {};
    try { body = await response.json(); } catch {}
    if (!response.ok) throw Object.assign(new Error(body.error?.message || body.message || `The Retrora service answered ${response.status}.`), { status: response.status });
    return body;
  }

  async me(access) {
    const profile = await this.call("/api/v1/me", { headers: { authorization: "Bearer " + access } });
    if (typeof profile.username !== "string" || !profile.username.trim() || profile.username.length > 64 || /[\u0000-\u001f\u007f]/.test(profile.username)) throw new Error("The account service returned an invalid player profile.");
    this.user = profile.username;
    this.admin = profile.is_admin === true;
    return this.user;
  }

  async authorized(path, options = {}) {
    const user = this.user;
    let access = readKey("retrora.access");
    const current = () => this.user === user && readKey("retrora.access") === access;
    if (!user || !access) throw new Error("Sign in to view your V-Bucks balance.");
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const result = await this.call(path, { ...options, cache: "no-store", headers: { ...options.headers, authorization: "Bearer " + access } });
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        return result;
      } catch (error) {
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        if (error.status !== 401 || attempt !== 0) throw error;
        access = await this.refresh();
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
        await this.me(access);
        if (!current()) throw new Error("Your sign-in changed. Please try again.");
      }
    }
  }

  async wallet() {
    const result = await this.authorized("/api/v1/game/item-shop");
    if (!Number.isSafeInteger(result.balance) || result.balance < 0) throw new Error("The account service returned an invalid V-Bucks balance.");
    return result.balance;
  }

  async purchase(amount, purchaseId) {
    if (![1000, 2800, 13500].includes(amount) || !/^wf-[a-f0-9]{32}$/.test(purchaseId || "")) throw new Error("Choose an available Winterfest V-Bucks offer.");
    const result = await this.authorized("/api/v1/game/vbucks/purchase", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ amount, purchase_id: purchaseId }),
    });
    if (result.credited !== true || !Number.isSafeInteger(result.balance) || result.balance < 0) throw new Error("The account service did not confirm the purchase.");
    return result.balance;
  }

  async purchaseShopOffer(offerId, purchaseId) {
    if (typeof offerId !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(offerId) || !/^wfs-[a-f0-9]{32}$/.test(purchaseId || "")) {
      throw new Error("Choose an item currently shown in the Item Shop.");
    }
    const result = await this.authorized("/api/v1/game/item-shop/purchase", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ offer_id: offerId, purchase_id: purchaseId }),
    });
    if (!Number.isSafeInteger(result.balance) || result.balance < 0) throw new Error("The account service did not confirm the Item Shop purchase.");
    return result.balance;
  }

  async refresh() {
    if (this.refreshing) return this.refreshing;
    const refresh = readKey("retrora.refresh");
    const access = readKey("retrora.access");
    if (!refresh) throw new Error("No saved login.");
    this.refreshing = (async () => {
      const session = await this.call("/api/v1/auth/refresh", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ refresh }) });
      if (readKey("retrora.refresh") !== refresh || readKey("retrora.access") !== access) throw new Error("Your sign-in changed. Please try again.");
      if (typeof session.access !== "string" || !session.access || (session.refresh !== undefined && (typeof session.refresh !== "string" || !session.refresh))) throw new Error("The account service returned an invalid refreshed session.");
      store("retrora.access", session.access);
      if (session.refresh) store("retrora.refresh", session.refresh);
      return session.access;
    })();
    try { return await this.refreshing; } finally { this.refreshing = null; }
  }
}
