import { readKey } from "./account.js";
import { loadAsset, settleImage, withDeadline } from "./startup.js";

export function shopCatalog(value) {
  if (!value || !Array.isArray(value.storefronts) || value.storefronts.length > 32) throw new Error("The Item Shop returned an invalid catalog.");
  const ids = new Set();
  let total = 0;
  const unresolved = /\{[A-Za-z][A-Za-z0-9_]*\}/;
  const owned = new Set(Array.isArray(value.owned_templates) ? value.owned_templates.filter(item => typeof item === "string") : []);
  return value.storefronts.map(front => {
    if (!front || typeof front.name !== "string" || front.name.length > 128 || /[\u0000-\u001f\u007f]/.test(front.name) || !Array.isArray(front.catalogEntries) || (total += front.catalogEntries.length) > 120) throw new Error("The Item Shop returned an invalid section.");
    // V-Bucks packs are sold beside cosmetics in the same storefronts, with a `Currency:` grant
    // rather than an `Athena` one. They are not cosmetics and this shop only equips cosmetics, so
    // they are skipped rather than validated: one pack used to fail the whole screen with
    // "The Item Shop returned an invalid offer." and nothing rendered at all. Anything else that is
    // not an `Athena` cosmetic is still rejected below, so a malformed grant cannot slip through.
    const currencyPack = offer => {
      const template = offer?.itemGrants?.[0]?.templateId || offer?.itemGrants?.[0]?.id;
      return typeof template === "string" && /^Currency:/.test(template);
    };
    const offers = front.catalogEntries.filter(offer => !currencyPack(offer)).map(offer => {
      const price = offer?.prices?.[0]?.finalPrice;
      const template = offer?.itemGrants?.[0]?.templateId || offer?.itemGrants?.[0]?.id;
      if (typeof offer?.offerId !== "string" || !offer.offerId || offer.offerId.length > 256 || ids.has(offer.offerId)
          || typeof offer.title !== "string" || !offer.title.trim() || offer.title.length > 128 || /[\u0000-\u001f\u007f]/.test(offer.title)
          || !Number.isSafeInteger(price) || price < 0 || price > 1000000 || (offer.prices[0].currencyType && offer.prices[0].currencyType !== "MtxCurrency")
          || typeof template !== "string" || template.length > 256 || !/^Athena[A-Za-z]+:[A-Za-z0-9_\-]+$/.test(template))
        throw new Error("The Item Shop returned an invalid offer.");
      ids.add(offer.offerId);
      return { id: offer.offerId, title: unresolved.test(offer.title) ? "Cosmetic" : offer.title, price, template, owned: owned.has(template) };
    });
    return { name: front.name === "BRWeeklyStorefront" ? "Featured" : front.name === "BRDailyStorefront" ? "Daily" : unresolved.test(front.name) ? "Item Shop" : front.name, offers };
  });
}

export function shopArtEntry(art, offer) {
  if (!art || typeof art !== "object" || Array.isArray(art)) throw new Error("The Item Shop artwork index is invalid.");
  const key = Object.hasOwn(art, offer.id) ? offer.id : offer.template;
  return { key, entry: Object.hasOwn(art, key) ? art[key] : null };
}

function createShopPurchaseId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return "wfs-" + Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
}

export class ShopPurchaseJournal {
  constructor(getAuth, storage = undefined, createId = createShopPurchaseId) {
    this.getAuth = getAuth;
    this.createId = createId;
    this.busy = false;
    try { this.storage = storage === undefined ? globalThis.sessionStorage : storage; } catch { this.storage = null; }
  }

  async buy(offerId) {
    if (this.busy) throw new Error("An Item Shop purchase is already in progress.");
    const auth = this.getAuth();
    if (!auth?.user || typeof offerId !== "string" || !/^[A-Za-z0-9_-]{1,128}$/.test(offerId)) {
      throw new Error("Choose an available Item Shop offer.");
    }
    this.busy = true;
    const user = auth.user;
    const key = `retrora.winterfest.shop.${encodeURIComponent(user)}.${offerId}`;
    try {
      let id;
      try {
        id = this.storage.getItem(key);
        if (!/^wfs-[a-f0-9]{32}$/.test(id || "")) id = this.createId();
        if (!/^wfs-[a-f0-9]{32}$/.test(id || "")) throw new Error("Invalid purchase reference.");
        this.storage.setItem(key, id);
        if (this.storage.getItem(key) !== id) throw new Error("Purchase reference was not saved.");
      } catch {
        throw new Error("Your browser could not save the purchase reference. Enable site storage and try again.");
      }
      const balance = await auth.purchaseShopOffer(offerId, id);
      if (this.getAuth() !== auth || auth.user !== user) throw new Error("Your sign-in changed. Please try again.");
      try {
        if (this.storage.getItem(key) === id) this.storage.removeItem(key);
      } catch {}
      return { user, offerId, purchaseId: id, balance };
    } finally {
      this.busy = false;
    }
  }
}

export class ItemShop {
  constructor(getAuth, onBalance = null) {
    this.getAuth = getAuth;
    this.onBalance = onBalance;
    this.journal = new ShopPurchaseJournal(getAuth);
    this.armedOffer = null;
    this.generation = 0;
    this.urls = new Set();
    this.images = new Map();
    this.controller = null;
    this.root = document.getElementById("item-shop");
    this.status = document.getElementById("item-shop-status");
    this.rows = document.getElementById("item-shop-rows");
    this.retry = document.getElementById("item-shop-retry");
    document.getElementById("item-shop-open").addEventListener("click", () => this.open());
    document.getElementById("item-shop-back").addEventListener("click", () => this.close());
    document.getElementById("lobby-play-tab").addEventListener("click", () => {
      this.close(false);
      document.getElementById("lobby-play-tab").focus({ preventScroll: true });
    });
    this.retry.addEventListener("click", () => this.load());
    addEventListener("winterfest-page", event => { if (event.detail !== "shop" && !this.root.hidden) this.close(false); });
  }

  clear() {
    this.generation++;
    this.armedOffer = null;
    this.controller?.abort();
    this.controller = null;
    for (const url of this.urls) URL.revokeObjectURL(url);
    this.urls.clear();
    this.images.clear();
    this.rows.replaceChildren();
    this.status.textContent = "";
    this.retry.hidden = true;
  }

  open() {
    if (document.body.dataset.state !== "lobby" || document.getElementById("lobby").inert) return;
    dispatchEvent(new CustomEvent("winterfest-page", { detail: "shop" }));
    this.root.hidden = false;
    document.body.dataset.page = "shop";
    for (const [id, selected] of [["item-shop-open", true], ["lobby-play-tab", false]]) {
      const button = document.getElementById(id);
      button.classList.toggle("selected", selected);
      if (selected) button.setAttribute("aria-current", "page"); else button.removeAttribute("aria-current");
    }
    document.getElementById("item-shop-back").focus();
    this.load();
  }

  close(restoreFocus = true) {
    if (this.journal.busy) return;
    const wasOpen = !this.root.hidden;
    this.clear();
    this.root.hidden = true;
    delete document.body.dataset.page;
    document.getElementById("item-shop-open").classList.remove("selected");
    document.getElementById("item-shop-open").removeAttribute("aria-current");
    document.getElementById("lobby-play-tab").classList.add("selected");
    document.getElementById("lobby-play-tab").setAttribute("aria-current", "page");
    if (wasOpen && restoreFocus) document.getElementById("item-shop-open").focus();
  }

  async buyOffer(offer, button, priceNode, current) {
    if (this.journal.busy || offer.owned) return;
    if (this.armedOffer !== offer.id) {
      this.armedOffer = offer.id;
      for (const other of this.rows.querySelectorAll("button.item-shop-buy")) {
        if (other !== button && !other.disabled) other.textContent = "Purchase";
      }
      button.textContent = `Confirm (${offer.price.toLocaleString()})`;
      this.status.textContent = `Select Confirm to buy ${offer.title} for ${offer.price.toLocaleString()} V-Bucks.`;
      return;
    }
    this.armedOffer = null;
    const buttons = [...this.rows.querySelectorAll("button.item-shop-buy")];
    for (const item of buttons) item.disabled = true;
    this.status.textContent = `Purchasing ${offer.title}…`;
    try {
      const receipt = await this.journal.buy(offer.id);
      if (!current()) return;
      offer.owned = true;
      priceNode.replaceChildren(document.createTextNode("Owned"));
      priceNode.setAttribute("aria-label", "Owned");
      button.textContent = "Owned";
      button.disabled = true;
      this.onBalance?.(receipt.balance);
      this.status.textContent = `${offer.title} added to your Locker.`;
    } catch (error) {
      if (!current()) return;
      this.status.textContent = error.message || "Purchase could not be completed.";
    } finally {
      if (current()) {
        for (const item of buttons) {
          if (item.dataset.owned !== "true" && item !== button) item.disabled = false;
          if (item === button && !offer.owned) {
            button.disabled = false;
            button.textContent = "Purchase";
          } else if (item === button && offer.owned) {
            button.dataset.owned = "true";
          }
        }
        button.focus();
      }
    }
  }

  async load() {
    this.clear();
    const generation = this.generation;
    const controller = new AbortController();
    this.controller = controller;
    const auth = this.getAuth();
    const user = auth?.user;
    const current = () => generation === this.generation && this.getAuth() === auth && auth?.user === user && document.body.dataset.state === "lobby" && !this.root.hidden;
    if (!auth || !readKey("retrora.access")) {
      this.status.textContent = "Sign in to view the Item Shop.";
      this.retry.hidden = false;
      return;
    }
    this.status.textContent = "Loading Item Shop…";
    try {
      const response = await auth.authorized("/api/v1/game/item-shop");
      if (!current()) return;
      if (Number.isSafeInteger(response?.balance) && response.balance >= 0) this.onBalance?.(response.balance);
      const catalog = shopCatalog(response);
      const art = await withDeadline(async signal => {
        const res = await fetch(new URL("./ui/shop/art.json", import.meta.url), { cache: "no-store", signal });
        if (!res.ok) throw new Error("The original Item Shop artwork is unavailable.");
        const text = await res.text();
        if (text.length > 131072) throw new Error("The Item Shop artwork index exceeds its size limit.");
        return JSON.parse(text);
      }, controller.signal);
      if (!current()) return;
      let count = 0;
      let missing = false;
      const canBuy = id => /^[A-Za-z0-9_-]{1,128}$/.test(id);
      for (const section of catalog) {
        if (!section.offers.length) continue;
        const row = document.createElement("section");
        const title = document.createElement("h3");
        title.textContent = section.name;
        const tiles = document.createElement("div");
        tiles.className = "item-shop-tiles";
        row.append(title, tiles);
        for (const offer of section.offers) {
          const tile = document.createElement("article");
          tile.className = "item-shop-tile";
          const name = document.createElement("h4");
          name.textContent = offer.title;
          const price = document.createElement("p");
          price.className = "item-shop-price";
          price.setAttribute("aria-label", offer.owned ? "Owned" : `${offer.price.toLocaleString()} V-Bucks`);
          if (offer.owned) price.textContent = "Owned";
          else {
            const currency = document.createElement("span");
            currency.className = "item-shop-currency";
            currency.setAttribute("aria-hidden", "true");
            price.append(currency, document.createTextNode(offer.price.toLocaleString()));
          }
          const { key, entry } = shopArtEntry(art, offer);
          if (!entry) {
            const rawId = typeof offer.template === "string" && offer.template.includes(":") ? offer.template.split(":")[1] : "";
            const fallbackEl = document.createElement("p");
            fallbackEl.className = "item-shop-art-missing";
            fallbackEl.textContent = "Artwork unavailable";
            if (/^[A-Za-z0-9_-]{1,128}$/.test(rawId)) {
              const img = document.createElement("img");
              img.alt = offer.title;
              img.loading = "lazy";
              img.src = `../cosmetics/${encodeURIComponent(rawId)}.png`;
              img.addEventListener("error", () => img.replaceWith(fallbackEl), { once: true });
              tile.append(img);
            } else {
              tile.append(fallbackEl);
            }
          } else {
            try {
              if (!/^[a-z0-9-]+\.png$/.test(entry.file) || !/^[a-f0-9]{64}$/.test(entry.sha256) || !Number.isSafeInteger(entry.bytes) || entry.bytes < 1 || entry.bytes > 4 * 1024 * 1024)
                throw new Error("Original artwork unavailable");
              let url = this.images.get(key);
              if (!url) {
                const bytes = await loadAsset({ ...entry, url: `./ui/shop/${entry.file}` }, new URL("./", import.meta.url), controller.signal);
                if (!current()) return;
                url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
                this.urls.add(url);
                this.images.set(key, url);
              }
              const image = document.createElement("img");
              image.alt = offer.title;
              image.src = url;
              await settleImage(image);
              if (!current()) return;
              if (image.naturalWidth !== 1024 || image.naturalHeight !== 1024) throw new Error("Original artwork has invalid dimensions");
              tile.append(image);
            } catch {
              if (!current()) return;
              missing = true;
              const unavailable = document.createElement("p");
              unavailable.className = "item-shop-art-missing";
              unavailable.textContent = "Original artwork unavailable";
              tile.append(unavailable);
            }
          }
          const buy = document.createElement("button");
          buy.type = "button";
          buy.className = "item-shop-buy";
          buy.textContent = offer.owned ? "Owned" : "Purchase";
          buy.disabled = offer.owned || !canBuy(offer.id);
          if (offer.owned) buy.dataset.owned = "true";
          buy.setAttribute("aria-label", offer.owned ? `${offer.title}, Owned` : `Purchase ${offer.title} for ${offer.price.toLocaleString()} V-Bucks`);
          buy.addEventListener("click", () => this.buyOffer(offer, buy, price, current));
          tile.append(name, price, buy);
          tiles.append(tile);
          count++;
        }
        if (!current()) return;
        this.rows.append(row);
      }
      this.status.textContent = !count ? "No Offers Available" : missing ? "Some original artwork could not be loaded. Try again." : "";
      this.retry.hidden = !missing;
    } catch (error) {
      if (!current()) return;
      this.rows.replaceChildren();
      this.status.textContent = error.message || "Item Shop could not be loaded. Try again.";
      this.retry.hidden = false;
    }
  }
}
