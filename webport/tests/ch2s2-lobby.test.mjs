import assert from "node:assert/strict";
import { test } from "node:test";
import { Auth as Ch2s2Auth, saveCh2s2Favorite } from "../ch2s2/account.js";
import { CH2S2_SLOTS, Ch2s2Locker, ch2s2AgentVariants, ch2s2LockerData } from "../ch2s2/locker.js";
import { APOLLO_MODES, loadApolloMode, modeStorageKey, saveApolloMode } from "../ch2s2/modes.js";
import { Ch2s2Shop, ch2s2ShopCatalog, cosmeticIconUrl } from "../ch2s2/shop.js";

function memoryStorage() {
  const map = new Map();
  return {
    getItem: key => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
  };
}

test("Ch2S2 account restores a profile and authorizes locker requests", async () => {
  const previousLocal = globalThis.localStorage;
  const previousSession = globalThis.sessionStorage;
  const storage = memoryStorage();
  storage.setItem("retrora.access", "saved-token");
  globalThis.localStorage = storage;
  globalThis.sessionStorage = memoryStorage();
  try {
    const requests = [];
    const auth = new Ch2s2Auth("https://api.retrora.org");
    auth.call = async (path, options) => {
      requests.push({ path, options });
      return path === "/api/v1/me" ? { username: "Agent", account_id: "account-1" } : { free: [], owned: [], loadout: {} };
    };
    assert.deepEqual(await auth.me(), { username: "Agent", account_id: "account-1" });
    assert.deepEqual(await auth.authorized("/api/v1/cosmetics/locker?build=12.00"), { free: [], owned: [], loadout: {} });
    assert.deepEqual(requests.map(request => request.path), ["/api/v1/me", "/api/v1/cosmetics/locker?build=12.00"]);
    assert.equal(requests[1].options.headers.authorization, "Bearer saved-token");
  } finally {
    globalThis.localStorage = previousLocal;
    globalThis.sessionStorage = previousSession;
  }
});

test("Ch2S2 Favorite adapter handles an unavailable endpoint without changing the item", async () => {
  const template = "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar";
  const requests = [];
  const auth = { authorized: async (url, options) => {
    requests.push({ url, body: JSON.parse(options.body) });
    throw Object.assign(new Error("Missing route"), { status: 404 });
  } };
  assert.deepEqual(await saveCh2s2Favorite(auth, template, true), { supported: false });
  assert.deepEqual(requests, [{ url: "/api/v1/cosmetics/favorite?build=12.00", body: { template, favorite: true } }]);
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.selected = { template, favorite: false };
  locker.favoriteBtn = { disabled: false, textContent: "Favorite", setAttribute() {} };
  locker.statusEl = { textContent: "" };
  await locker.toggleFavorite();
  assert.equal(locker.selected.favorite, false);
  assert.equal(locker.favoriteBtn.disabled, false);
  assert.match(locker.statusEl.textContent, /not available/);
});

test("Ch2S2 Apollo mode list excludes Zero Build and Ranked and persists per account", () => {
  assert.equal(APOLLO_MODES.length, 6);
  assert.equal(APOLLO_MODES.some(m => /zero|ranked|shatterpoint|ship it/i.test(m.title)), false);
  const store = memoryStorage();
  const key = modeStorageKey("00000000000000000000000000000001");
  assert.equal(key, "retrora.ch2s2.lobby-mode.00000000000000000000000000000001");
  saveApolloMode("00000000000000000000000000000001", "Playlist_Trios", store);
  assert.equal(loadApolloMode("00000000000000000000000000000001", store).id, "Playlist_Trios");
  assert.equal(loadApolloMode("00000000000000000000000000000002", store).id, "Playlist_DefaultSolo");
});

test("Ch2S2 shop catalog accepts BRSeason12 Token grants and skips CurrencyStorefront", () => {
  const sections = ch2s2ShopCatalog({
    storefronts: [
      { name: "CurrencyStorefront", catalogEntries: [{ offerId: "vb-1", prices: [{ currencyType: "RealMoney", finalPrice: 899 }], itemGrants: [] }] },
      {
        name: "BRSeason12",
        catalogEntries: [
          {
            offerId: "offer-bp-s12",
            title: "Chapter 2 Season 2 Battle Pass",
            prices: [{ currencyType: "MtxCurrency", finalPrice: 950 }],
            itemGrants: [{ templateId: "Token:AthenaSeason12Tier" }],
            owned: false,
          },
        ],
      },
      {
        name: "BRWeeklyStorefront",
        catalogEntries: [
          {
            offerId: "offer-midas",
            title: "Midas",
            prices: [{ currencyType: "MtxCurrency", finalPrice: 1500 }],
            itemGrants: [{ templateId: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar" }],
            owned: true,
          },
        ],
      },
    ],
  });
  assert.equal(sections.length, 2);
  assert.equal(sections[0].name, "SEASON 12 BATTLE PASS");
  assert.equal(sections[0].offers[0].isToken, true);
  assert.equal(sections[1].offers[0].owned, true);
  assert.equal(cosmeticIconUrl("AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar"), "../cosmetics/CID_694_Athena_Commando_M_CatBurglar.png");
});

test("Ch2S2 purchase retries reuse the receipt ID after an uncertain response", async () => {
  const requests = [];
  let attempts = 0;
  const auth = { authorized: async (url, options) => {
    requests.push({ url, body: JSON.parse(options.body) });
    attempts += 1;
    if (attempts === 1) throw new Error("Connection lost after purchase.");
    return { balance: 500, replayed: true };
  } };
  const shop = Object.create(Ch2s2Shop.prototype);
  shop.getAuth = () => auth;
  shop.onBalance = balance => { shop.balance = balance; };
  shop.statusEl = { textContent: "" };
  shop.busy = false;
  shop.pendingPurchases = new Map();
  shop.purchaseAuth = null;
  const offer = { id: "offer-midas", title: "Midas", price: 1500, owned: false };
  const button = { dataset: { confirm: "true" }, disabled: false, textContent: "Confirm" };
  const price = { textContent: "1,500 V-Bucks" };
  await shop.purchase(offer, button, price);
  assert.equal(offer.owned, false);
  assert.equal(shop.statusEl.textContent, "Connection lost after purchase.");
  button.dataset.confirm = "true";
  await shop.purchase(offer, button, price);
  assert.equal(requests.length, 2);
  assert.equal(requests[0].url, "/api/v1/game/item-shop/purchase");
  assert.deepEqual(requests[0].body, requests[1].body);
  assert.equal(requests[0].body.build, "12.00");
  assert.equal(requests[0].body.offer_id, offer.id);
  assert.match(requests[0].body.purchase_id, /^c2s2-/);
  assert.equal(shop.pendingPurchases.size, 0);
  assert.equal(offer.owned, true);
  assert.equal(button.textContent, "Owned");
  assert.equal(price.textContent, "Owned");
  assert.equal(shop.balance, 500);
});

test("Ch2S2 purchase completion cannot update a different account's shop", async () => {
  let complete;
  const oldAuth = { authorized: () => new Promise(resolve => { complete = resolve; }) };
  let auth = oldAuth;
  const shop = Object.create(Ch2s2Shop.prototype);
  shop.getAuth = () => auth;
  shop.onBalance = balance => { shop.balance = balance; };
  shop.statusEl = { textContent: "" };
  shop.busy = false;
  shop.pendingPurchases = new Map();
  shop.purchaseAuth = null;
  const offer = { id: "offer-midas", title: "Midas", price: 1500, owned: false };
  const button = { dataset: { confirm: "true" }, disabled: false, textContent: "Confirm" };
  const price = { textContent: "1,500 V-Bucks" };
  const purchase = shop.purchase(offer, button, price);
  auth = { authorized: async () => ({}) };
  complete({ balance: 500 });
  await purchase;
  assert.equal(offer.owned, false);
  assert.equal(shop.balance, undefined);
  assert.equal(shop.statusEl.textContent, "");
});

test("Ch2S2 shop exposes 12.00 catalog failures with a retry action", async () => {
  const requests = [];
  const auth = { authorized: async url => {
    requests.push(url);
    throw new Error("Catalog unavailable.");
  } };
  const shop = Object.create(Ch2s2Shop.prototype);
  shop.getAuth = () => auth;
  shop.statusEl = { textContent: "" };
  shop.retryBtn = { hidden: true };
  shop.sectionsEl = { replaceChildren: (...children) => { shop.children = children; } };
  await shop.load();
  assert.deepEqual(requests, ["/api/v1/game/item-shop?build=12.00"]);
  assert.equal(shop.statusEl.textContent, "Catalog unavailable.");
  assert.equal(shop.retryBtn.hidden, false);
  assert.deepEqual(shop.children, []);
});

test("Ch2S2 shop ignores a stale catalog response after a newer load", async () => {
  const requests = [];
  const auth = { authorized: url => {
    assert.equal(url, "/api/v1/game/item-shop?build=12.00");
    return new Promise((resolve, reject) => requests.push({ resolve, reject }));
  } };
  const shop = Object.create(Ch2s2Shop.prototype);
  shop.getAuth = () => auth;
  shop.statusEl = { textContent: "" };
  shop.retryBtn = { hidden: true };
  shop.sectionsEl = { replaceChildren: (...children) => { shop.children = children; } };
  shop.renderSection = section => section;
  shop.onBalance = balance => { shop.balance = balance; };
  const older = shop.load();
  const newer = shop.load();
  requests[1].resolve({ balance: 900, storefronts: [] });
  await newer;
  requests[0].reject(new Error("Old request failed."));
  await older;
  assert.equal(shop.balance, 900);
  assert.equal(shop.statusEl.textContent, "No Season 12 offers available yet.");
  assert.equal(shop.retryBtn.hidden, true);
  assert.deepEqual(shop.children, []);
});

test("Ch2S2 locker validator merges server free/owned arrays and normalizes slot IDs", () => {
  const parsed = ch2s2LockerData({
    free: [
      { kind: "outfit", template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar", name: "Midas" },
      { kind: "outfit" },
    ],
    owned: [
      { kind: "outfit", template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar", name: "Midas Owned" },
      { kind: "emote", template: "AthenaDance:EID_NeverGonna", name: "Never Gonna" },
    ],
    loadout: { character: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar", loading: "AthenaLoadingScreen:LSID_001" },
  });
  assert.equal(parsed.items.length, 2);
  assert.equal(parsed.items[0].name, "Midas Owned");
  assert.equal(parsed.items[1].kind, "emote");
  assert.equal(parsed.loadout.outfit, "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar");
  assert.equal(parsed.loadout.loadingscreen, "AthenaLoadingScreen:LSID_001");
});

test("Ch2S2 Agent styles use only owned MCP variant choices when provided", () => {
  const variants = [{ channel: "Material", active: "Mat1", owned: ["Mat1", "Mat2"] }];
  for (const id of [690, 691, 692, 693, 694, 695, 701, 705]) {
    assert.deepEqual(ch2s2AgentVariants({ template: `AthenaCharacter:CID_${id}_Agent`, variants }), variants);
    assert.deepEqual(ch2s2AgentVariants({ template: `AthenaCharacter:CID_${id}_Agent` }), []);
  }
  assert.deepEqual(ch2s2AgentVariants({ template: "AthenaCharacter:CID_800_Other", variants }), []);
  assert.deepEqual(ch2s2AgentVariants({ template: "AthenaCharacter:CID_694_Agent", variants: [{ channel: "Material", active: "Locked", owned: ["Mat1", "Mat2"] }] }), variants);
});

test("Ch2S2 equip sends only canonical locker slots", async () => {
  const canonical = ["outfit", "backpack", "pickaxe", "glider", "contrail", "emote", "wrap", "music", "loadingscreen"];
  assert.deepEqual(CH2S2_SLOTS.map(slot => slot.id), canonical);
  const requests = [];
  const auth = { authorized: async (url, options) => {
    assert.equal(url, "/api/v1/cosmetics/loadout?build=12.00");
    requests.push(JSON.parse(options.body));
    return {};
  } };
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.data = { items: [], loadout: {} };
  locker.equipBtn = { disabled: false };
  locker.statusEl = { textContent: "" };
  locker.previewMeta = { textContent: "" };
  locker.renderItems = () => {};
  locker.saving = false;
  for (const slot of [...canonical, "character", "dance", "loading", "unknown"]) {
    locker.activeSlot = slot;
    locker.selected = { template: `Test:${slot}` };
    await locker.equipSelected();
  }
  assert.deepEqual(requests.map(request => request.slot), [...canonical, "outfit", "emote", "loadingscreen"]);
  assert.equal(requests.some(request => ["character", "dance", "loading", "unknown"].includes(request.slot)), false);
});

test("Ch2S2 Agent styles require a confirmed variant response before reporting a save", async () => {
  const requests = [];
  let response = {};
  const auth = { authorized: async (_url, options) => {
    requests.push(JSON.parse(options.body));
    return response;
  } };
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.activeSlot = "outfit";
  locker.selected = { template: "AthenaCharacter:CID_694_Agent", name: "Midas", variants: [{ channel: "Material", active: "Mat1", owned: ["Mat1", "Mat2"] }] };
  locker.variantChoices = new Map([["Material", "Mat2"]]);
  locker.data = { items: [locker.selected], loadout: { outfit: locker.selected.template } };
  locker.equipBtn = { disabled: false };
  locker.statusEl = { textContent: "" };
  locker.previewMeta = { textContent: "" };
  locker.renderItems = () => {};
  locker.saving = false;
  await locker.equipSelected();
  assert.deepEqual(requests[0], { slot: "outfit", template: locker.selected.template, variants: [{ channel: "Material", active: "Mat2" }] });
  assert.equal(locker.selected.variants[0].active, "Mat1");
  assert.match(locker.statusEl.textContent, /not available/);
  assert.equal(locker.equipBtn.disabled, false);
  response = { variants: [{ channel: "Material", active: "Mat2" }] };
  await locker.equipSelected();
  assert.equal(locker.selected.variants[0].active, "Mat2");
  assert.equal(locker.variantChoices.size, 0);
  assert.equal(locker.statusEl.textContent, "Equipped Midas.");
});

test("Ch2S2 locker ignores an older account response", async () => {
  let resolveOld;
  let resolveNew;
  const oldAuth = { authorized: url => {
    assert.equal(url, "/api/v1/cosmetics/locker?build=12.00");
    return new Promise(resolve => { resolveOld = resolve; });
  } };
  const newAuth = { authorized: url => {
    assert.equal(url, "/api/v1/cosmetics/locker?build=12.00");
    return new Promise(resolve => { resolveNew = resolve; });
  } };
  let auth = oldAuth;
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.statusEl = { textContent: "" };
  locker.data = { items: [], loadout: {} };
  locker.renderSlots = () => {};
  locker.renderItems = () => {};
  const older = locker.load();
  auth = newAuth;
  const newer = locker.load();
  resolveNew({ owned: [{ kind: "outfit", template: "AthenaCharacter:CID_New" }], free: [], loadout: {} });
  await newer;
  resolveOld({ owned: [{ kind: "outfit", template: "AthenaCharacter:CID_Old" }], free: [], loadout: {} });
  await older;
  assert.equal(locker.data.items[0].template, "AthenaCharacter:CID_New");
  assert.equal(locker.statusEl.textContent, "1 items available for 12.00.");
});

test("Ch2S2 equip saves the original selection when the user changes categories", async () => {
  let complete;
  let request;
  const auth = { authorized: (url, options) => {
    request = { url, options };
    return new Promise(resolve => { complete = resolve; });
  } };
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.activeSlot = "outfit";
  locker.selected = { template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar", name: "Midas" };
  locker.data = { items: [], loadout: {} };
  locker.equipBtn = { disabled: false };
  locker.statusEl = { textContent: "" };
  locker.previewMeta = { textContent: "Unchanged" };
  locker.saving = false;
  locker.renderItems = () => {};
  const saving = locker.equipSelected();
  locker.activeSlot = "pickaxe";
  locker.selected = { template: "AthenaPickaxe:Pickaxe_ID_001", name: "Pickaxe" };
  complete({});
  await saving;
  assert.equal(request.url, "/api/v1/cosmetics/loadout?build=12.00");
  assert.deepEqual(JSON.parse(request.options.body), { slot: "outfit", template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar" });
  assert.equal(locker.data.loadout.outfit, "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar");
  assert.equal(locker.data.loadout.pickaxe, undefined);
  assert.equal(locker.statusEl.textContent, "Equipped Midas.");
  assert.equal(locker.previewMeta.textContent, "Unchanged");
  assert.equal(locker.equipBtn.disabled, false);
});

test("Ch2S2 equip completion cannot change another account's loadout", async () => {
  let complete;
  const oldAuth = { authorized: () => new Promise(resolve => { complete = resolve; }) };
  let auth = oldAuth;
  const locker = Object.create(Ch2s2Locker.prototype);
  locker.getAuth = () => auth;
  locker.activeSlot = "outfit";
  locker.selected = { template: "AthenaCharacter:CID_Old", name: "Old" };
  locker.data = { items: [], loadout: {} };
  locker.equipBtn = { disabled: false };
  locker.statusEl = { textContent: "" };
  locker.previewMeta = { textContent: "" };
  locker.saving = false;
  locker.renderItems = () => {};
  const saving = locker.equipSelected();
  auth = { authorized: async () => ({}) };
  locker.statusEl.textContent = "New account";
  complete({});
  await saving;
  assert.deepEqual(locker.data.loadout, {});
  assert.equal(locker.statusEl.textContent, "New account");
});

test("Ch2S2 shop rejects malformed catalog responses cleanly", () => {
  assert.throws(() => ch2s2ShopCatalog(null), /invalid catalog/i);
  assert.throws(() => ch2s2ShopCatalog({ storefronts: "bad" }), /invalid catalog/i);
  assert.deepEqual(ch2s2ShopCatalog({ storefronts: [{ name: "BRDailyStorefront", catalogEntries: [{ offerId: "bad", prices: [{ currencyType: "RealMoney", finalPrice: 100 }], itemGrants: [] }] }] }), []);
});

test("Ch2S2 shop purchase sends { build, offer_id, purchase_id } matching server API", async () => {
  const { readFile } = await import("node:fs/promises");
  const shopSrc = await readFile(new URL("../ch2s2/shop.js", import.meta.url), "utf8");
  const acctSrc = await readFile(new URL("../ch2s2/account.js", import.meta.url), "utf8");
  assert.match(shopSrc, /purchaseCh2s2Offer\(\s*auth,\s*offer\.id,\s*purchaseId\s*\)/);
  assert.match(acctSrc, /purchase_id:\s*purchaseId/);
  assert.equal(/request_id|expected_price/.test(shopSrc), false);
  assert.equal(/request_id|expected_price/.test(acctSrc), false);
});

test("Ch2S2 app wires MenuPad.step and moveFocus(scope, dx, dy) without crashing", async () => {
  const { readFile } = await import("node:fs/promises");
  const src = await readFile(new URL("../ch2s2/app.js", import.meta.url), "utf8");
  assert.doesNotMatch(src, /new MenuPad\([\s\S]*?\)\.start\(/);
  assert.match(src, /menuPad\.step\(/);
  assert.match(src, /moveFocus\(scope,\s*step\.move\[0\],\s*step\.move\[1\]\)/);
  assert.match(src, /Array\.from\(navigator\.getGamepads\?\.\(\) \|\| \[\]\)/);
});

test("Ch2S2 Play button routes directly into the 3D Apollo WASM match", async () => {
  const { readFile } = await import("node:fs/promises");
  const appSrc = await readFile(new URL("../ch2s2/app.js", import.meta.url), "utf8");
  const htmlSrc = await readFile(new URL("../ch2s2/index.html", import.meta.url), "utf8");
  assert.match(appSrc, /export function apolloMatchUrl\(/);
  assert.match(appSrc, /searchParams\.set\("release", "12\.00"\)/);
  assert.match(appSrc, /searchParams\.set\("play", "1"\)/);
  assert.match(appSrc, /if \(id === "Playlist_PlaygroundV2"\) target\.searchParams\.set\("bots", "0"\)/);
  assert.doesNotMatch(appSrc, /browser matches are not available yet/);
  assert.match(htmlSrc, /id="play-btn"[^>]*>(?:<span>)?Play(?:<\/span>)?<\/button>/);
});
