import assert from "node:assert/strict";
import { test } from "node:test";
import { Ch2s2Locker, ch2s2LockerData } from "../ch2s2/locker.js";
import { APOLLO_MODES, loadApolloMode, modeStorageKey, saveApolloMode } from "../ch2s2/modes.js";
import { ch2s2ShopCatalog, cosmeticIconUrl } from "../ch2s2/shop.js";

function memoryStorage() {
  const map = new Map();
  return {
    getItem: key => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => map.set(key, String(value)),
  };
}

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

test("Ch2S2 locker validator keeps valid owned items and loadout map", () => {
  const parsed = ch2s2LockerData({
    items: [
      { kind: "character", template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar", name: "Midas" },
      { kind: "character" },
    ],
    loadout: { character: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar" },
  });
  assert.equal(parsed.items.length, 1);
  assert.equal(parsed.loadout.character, "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar");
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
  locker.activeSlot = "character";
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
  assert.equal(request.url, "/api/v1/cosmetics/loadout?build=12.41");
  assert.deepEqual(JSON.parse(request.options.body), { slot: "character", template: "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar" });
  assert.equal(locker.data.loadout.character, "AthenaCharacter:CID_694_Athena_Commando_M_CatBurglar");
  assert.equal(locker.data.loadout.pickaxe, undefined);
  assert.equal(locker.statusEl.textContent, "Equipped Midas.");
  assert.equal(locker.previewMeta.textContent, "Unchanged");
  assert.equal(locker.equipBtn.disabled, false);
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
  assert.match(shopSrc, /purchase_id:\s*purchaseId/);
  assert.match(acctSrc, /purchase_id:\s*purchaseId/);
  assert.equal(/request_id|expected_price/.test(shopSrc), false);
  assert.equal(/request_id|expected_price/.test(acctSrc), false);
});
