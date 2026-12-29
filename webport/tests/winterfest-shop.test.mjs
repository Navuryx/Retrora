import assert from "node:assert/strict";
import { test } from "node:test";
import { ShopPurchaseJournal, shopArtEntry, shopCatalog } from "../winterfest/shop.js";

const offer = { offerId: "offer-test", title: "Original cosmetic", prices: [{ finalPrice: 800, currencyType: "MtxCurrency" }], itemGrants: [{ templateId: "AthenaPickaxe:Pickaxe_Flamingo" }] };
const catalog = value => ({ storefronts: [{ name: "BRWeeklyStorefront", catalogEntries: [value] }], owned_templates: [] });

test("Winterfest shop gives bundle offer artwork priority over shared outfit artwork", () => {
  const outfit = "AthenaCharacter:CID_Example";
  const art = { [outfit]: { file: "outfit.png" }, "offer-bundle": { file: "bundle.png" } };
  assert.deepEqual(shopArtEntry(art, { id: "offer-bundle", template: outfit }), { key: "offer-bundle", entry: art["offer-bundle"] });
  assert.deepEqual(shopArtEntry(art, { id: "offer-outfit", template: outfit }), { key: outfit, entry: art[outfit] });
  assert.deepEqual(shopArtEntry(art, { id: "missing", template: "AthenaPickaxe:Missing" }).entry, null);
  assert.throws(() => shopArtEntry(null, { id: "missing", template: outfit }), /invalid/);
});

test("Winterfest shop preserves real catalog prices, templates and ownership", () => {
  const value = catalog(offer);
  value.owned_templates.push(offer.itemGrants[0].templateId);
  assert.deepEqual(shopCatalog(value), [{ name: "Featured", offers: [{ id: "offer-test", title: "Original cosmetic", price: 800, template: "AthenaPickaxe:Pickaxe_Flamingo", owned: true }] }]);
  assert.deepEqual(shopCatalog({ storefronts: [] }), []);
});

test("Winterfest shop hides unresolved catalog labels without changing offers or prices", () => {
  const value = catalog({ ...offer, title: "Unlock {OPTION}" });
  value.storefronts[0].name = "Section {OPTION}";
  assert.deepEqual(shopCatalog(value), [{
    name: "Item Shop",
    offers: [{ id: "offer-test", title: "Cosmetic", price: 800, template: "AthenaPickaxe:Pickaxe_Flamingo", owned: false }],
  }]);
});

test("Winterfest shop skips V-Bucks packs sold beside cosmetics instead of failing the screen", () => {
  const pack = { offerId: "offer-vbucks-1000", title: "1,000 V-Bucks", prices: [{ finalPrice: 999, currencyType: "RealMoney" }], itemGrants: [{ templateId: "Currency:MtxPurchased" }] };
  const value = catalog(pack);
  value.storefronts[0].catalogEntries.push(offer);
  assert.deepEqual(shopCatalog(value), [{ name: "Featured", offers: [{ id: "offer-test", title: "Original cosmetic", price: 800, template: "AthenaPickaxe:Pickaxe_Flamingo", owned: false }] }]);
  assert.deepEqual(shopCatalog(catalog(pack)), [{ name: "Featured", offers: [] }]);
});

test("Winterfest shop rejects malformed, duplicate, oversized and wrong-currency offers", () => {
  for (const value of [null, {}, { storefronts: [{}] }, { storefronts: Array(33).fill({ name: "Shop", catalogEntries: [] }) }]) assert.throws(() => shopCatalog(value), /invalid/);
  for (const changed of [{ title: "" }, { title: "bad\u0000name" }, { offerId: "" }, { prices: [{ finalPrice: -1 }] }, { prices: [{ finalPrice: 1.5 }] }, { prices: [{ finalPrice: 20, currencyType: "RealMoney" }] }, { itemGrants: [{ templateId: "javascript:alert" }] }])
    assert.throws(() => shopCatalog(catalog({ ...offer, ...changed })), /invalid/);
  const duplicate = catalog(offer);
  duplicate.storefronts[0].catalogEntries.push(offer);
  assert.throws(() => shopCatalog(duplicate), /invalid/);
  assert.throws(() => shopCatalog({ storefronts: [{ name: "One", catalogEntries: Array.from({ length: 121 }, (_, index) => ({ ...offer, offerId: String(index) })) }] }), /invalid/);
});

test("Winterfest Item Shop purchase journal deduplicates retries and clears after confirmation", async () => {
  const values = new Map();
  const storage = { getItem: key => values.get(key) ?? null, setItem: (key, value) => values.set(key, value), removeItem: key => values.delete(key) };
  let calls = 0, seq = 0, balance = 2000;
  const seen = new Set();
  const auth = {
    user: "Alice",
    async purchaseShopOffer(offerId, id) {
      calls++;
      assert.equal(offerId, "offer-test");
      if (!seen.has(id)) { seen.add(id); balance -= 800; }
      if (calls === 1) throw new Error("Connection interrupted");
      return balance;
    },
  };
  const journal = new ShopPurchaseJournal(() => auth, storage, () => "wfs-" + (++seq).toString(16).padStart(32, "0"));
  await assert.rejects(journal.buy("offer-test"), /interrupted/);
  assert.equal(balance, 1200);
  const receipt = await journal.buy("offer-test");
  assert.equal(receipt.balance, 1200);
  assert.equal(seen.size, 1);
  assert.equal(values.size, 0);
});
