import { fetchCh2s2Locker, saveCh2s2Favorite, saveCh2s2Loadout } from "./account.js?v=__BUILD__";
import { cosmeticIconUrl } from "./shop.js?v=__BUILD__";

export const CH2S2_SLOTS = [
  { id: "outfit", label: "Outfit" },
  { id: "backpack", label: "Back Bling" },
  { id: "pickaxe", label: "Pickaxe" },
  { id: "glider", label: "Glider" },
  { id: "contrail", label: "Contrail" },
  { id: "emote", label: "Emotes" },
  { id: "wrap", label: "Wraps" },
  { id: "music", label: "Music" },
  { id: "loadingscreen", label: "Loading" },
];

const SLOT_ALIASES = {
  character: "outfit",
  dance: "emote",
  loading: "loadingscreen",
};

function normalizeSlot(kind) {
  return SLOT_ALIASES[kind] || kind;
}

export function ch2s2AgentVariants(item) {
  if (!/^AthenaCharacter:CID_(?:690|691|692|693|694|695|701|705)(?:_|$)/.test(item?.template || "") || !Array.isArray(item.variants)) return [];
  const channels = new Set();
  return item.variants.slice(0, 16).flatMap(variant => {
    if (!variant || typeof variant.channel !== "string" || !/^[A-Za-z0-9_]{1,64}$/.test(variant.channel)
        || channels.has(variant.channel) || !Array.isArray(variant.owned)) return [];
    const owned = [...new Set(variant.owned.filter(style => typeof style === "string" && /^[A-Za-z0-9_]{1,64}$/.test(style)))].slice(0, 64);
    if (!owned.length) return [];
    channels.add(variant.channel);
    return [{ channel: variant.channel, active: owned.includes(variant.active) ? variant.active : owned[0], owned }];
  });
}

export function ch2s2LockerData(value) {
  const seen = new Set();
  const items = [];
  for (const list of [value?.items, value?.owned, value?.free]) {
    if (!Array.isArray(list)) continue;
    for (const item of list) {
      if (!item || typeof item.template !== "string" || typeof item.kind !== "string") continue;
      const key = item.template.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      items.push({ ...item, kind: normalizeSlot(item.kind) });
    }
  }
  const loadout = {};
  if (value?.loadout && typeof value.loadout === "object") {
    for (const [slot, template] of Object.entries(value.loadout)) {
      if (typeof template === "string") loadout[normalizeSlot(slot)] = template;
    }
  }
  return { items, loadout };
}

export class Ch2s2Locker {
  constructor(getAuth) {
    this.getAuth = getAuth;
    this.slotsEl = document.getElementById("locker-slots");
    this.gridEl = document.getElementById("locker-grid");
    this.statusEl = document.getElementById("locker-status");
    this.previewArt = document.getElementById("locker-preview-art");
    this.previewName = document.getElementById("locker-preview-name");
    this.previewMeta = document.getElementById("locker-preview-meta");
    this.equipBtn = document.getElementById("locker-equip-btn");
    this.favoriteBtn = document.getElementById("locker-favorite-btn");
    this.variantsEl = document.getElementById("locker-variants");
    this.data = { items: [], loadout: {} };
    this.activeSlot = CH2S2_SLOTS[0].id;
    this.selected = null;
    this.variantChoices = new Map();
    this.saving = false;
    this.loadGeneration = 0;
    this.equipBtn.addEventListener("click", () => this.equipSelected());
    this.favoriteBtn.addEventListener("click", () => this.toggleFavorite());
  }

  async load() {
    const auth = this.getAuth();
    if (!auth) return;
    const generation = this.loadGeneration = (this.loadGeneration || 0) + 1;
    this.statusEl.textContent = "Loading 12.41 locker…";
    try {
      const data = ch2s2LockerData(await fetchCh2s2Locker(auth));
      if (generation !== this.loadGeneration || auth !== this.getAuth()) return;
      this.data = data;
      this.renderSlots();
      this.renderItems();
      this.statusEl.textContent = `${this.data.items.length} items available for 12.41.`;
    } catch (error) {
      if (generation !== this.loadGeneration || auth !== this.getAuth()) return;
      this.statusEl.textContent = error.message || "Could not load 12.41 locker.";
    }
  }

  renderSlots() {
    this.slotsEl.replaceChildren(...CH2S2_SLOTS.map(slot => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.role = "tab";
      btn.textContent = slot.label;
      btn.setAttribute("aria-selected", String(slot.id === this.activeSlot));
      btn.addEventListener("click", () => {
        this.activeSlot = slot.id;
        this.selected = null;
        this.variantChoices.clear();
        this.variantsEl.replaceChildren();
        this.equipBtn.disabled = true;
        this.favoriteBtn.disabled = true;
        this.renderSlots();
        this.renderItems();
      });
      return btn;
    }));
  }

  renderItems() {
    const filtered = this.data.items.filter(item => item.kind === this.activeSlot);
    const equipped = this.data.loadout[this.activeSlot] || "";
    this.gridEl.replaceChildren(...filtered.map(item => {
      const tile = document.createElement("button");
      tile.type = "button";
      tile.className = "item-tile";
      tile.dataset.selected = String(this.selected?.template === item.template);
      tile.dataset.equipped = String(equipped === item.template);
      const placeholder = document.createElement("div");
      placeholder.className = "tile-placeholder";
      placeholder.textContent = item.name || item.template.split(":")[1];
      const url = cosmeticIconUrl(item.template);
      if (url) {
        const img = document.createElement("img");
        img.alt = item.name || item.template;
        img.loading = "lazy";
        img.src = url;
        img.addEventListener("error", () => img.replaceWith(placeholder), { once: true });
        tile.append(img);
      } else {
        tile.append(placeholder);
      }
      const name = document.createElement("strong");
      name.textContent = item.name || item.template.split(":")[1];
      const sub = document.createElement("span");
      sub.textContent = equipped === item.template ? "Equipped" : (item.rarity || "Standard");
      tile.append(name, sub);
      tile.addEventListener("click", () => {
        this.selected = item;
        this.previewName.textContent = item.name || item.template;
        this.previewMeta.textContent = equipped === item.template ? "Currently equipped for 12.41." : "Ready to equip for 12.41.";
        this.equipBtn.disabled = this.saving || equipped === item.template;
        this.favoriteBtn.disabled = false;
        this.favoriteBtn.textContent = item.favorite === true ? "Unfavorite" : "Favorite";
        this.favoriteBtn.setAttribute("aria-pressed", String(item.favorite === true));
        this.renderVariants(item);
        const previewUrl = cosmeticIconUrl(item.template);
        this.previewArt.replaceChildren();
        if (previewUrl) {
          const img = document.createElement("img");
          img.alt = item.name || item.template;
          img.src = previewUrl;
          img.addEventListener("error", () => { this.previewArt.textContent = item.name || "Preview unavailable"; }, { once: true });
          this.previewArt.append(img);
        } else {
          this.previewArt.textContent = "Preview unavailable";
        }
        this.renderItems();
      });
      return tile;
    }));
  }

  renderVariants(item) {
    this.variantChoices.clear();
    this.variantsEl.replaceChildren(...ch2s2AgentVariants(item).map(variant => {
      const label = document.createElement("label");
      label.textContent = variant.channel;
      const select = document.createElement("select");
      for (const style of variant.owned) {
        const option = document.createElement("option");
        option.value = style;
        option.textContent = style;
        select.append(option);
      }
      select.value = variant.active;
      select.addEventListener("change", () => {
        if (select.value === variant.active) this.variantChoices.delete(variant.channel);
        else this.variantChoices.set(variant.channel, select.value);
        this.equipBtn.disabled = this.saving || (this.data.loadout[this.activeSlot] === item.template && this.variantChoices.size === 0);
      });
      label.append(select);
      return label;
    }));
  }

  async equipSelected() {
    const auth = this.getAuth();
    if (!auth || !this.selected || this.saving) return;
    const slot = normalizeSlot(this.activeSlot);
    if (!CH2S2_SLOTS.some(entry => entry.id === slot)) return;
    const selected = this.selected;
    const variants = [...(this.variantChoices || new Map())].map(([channel, active]) => ({ channel, active }));
    this.saving = true;
    this.equipBtn.disabled = true;
    this.statusEl.textContent = "Saving 12.41 loadout…";
    try {
      const response = await saveCh2s2Loadout(auth, slot, selected.template, variants);
      if (auth !== this.getAuth()) return;
      const stylesSaved = variants.every(variant => response?.variants?.some(saved => saved.channel === variant.channel && saved.active === variant.active));
      this.data.loadout[slot] = selected.template;
      if (stylesSaved) {
        for (const variant of selected.variants || []) {
          const change = variants.find(update => update.channel === variant.channel);
          if (change) variant.active = change.active;
        }
        if (this.selected === selected) this.variantChoices?.clear();
      }
      if (this.activeSlot === slot && this.selected?.template === selected.template) {
        this.previewMeta.textContent = "Currently equipped for 12.41.";
      }
      this.statusEl.textContent = stylesSaved ? `Equipped ${selected.name || selected.template}.` : "Item equipped. Agent style saving is not available yet.";
      this.renderItems();
    } catch (error) {
      if (auth !== this.getAuth()) return;
      this.statusEl.textContent = error.message || "Could not save loadout.";
    } finally {
      this.saving = false;
      this.equipBtn.disabled = !this.selected || (this.data.loadout[this.activeSlot] === this.selected.template && !this.variantChoices?.size);
    }
  }

  async toggleFavorite() {
    const auth = this.getAuth();
    const item = this.selected;
    if (!auth || !item || this.favoriteBtn.disabled) return;
    this.favoriteBtn.disabled = true;
    try {
      const favorite = item.favorite !== true;
      const result = await saveCh2s2Favorite(auth, item.template, favorite);
      if (auth !== this.getAuth() || item !== this.selected) return;
      if (!result.supported) {
        this.statusEl.textContent = "Favorites are not available for this build yet.";
        return;
      }
      item.favorite = favorite;
      this.favoriteBtn.textContent = favorite ? "Unfavorite" : "Favorite";
      this.favoriteBtn.setAttribute("aria-pressed", String(favorite));
      this.statusEl.textContent = favorite ? "Added to Favorites." : "Removed from Favorites.";
    } catch (error) {
      if (auth === this.getAuth() && item === this.selected) this.statusEl.textContent = error.message || "Could not save Favorite.";
    } finally {
      if (auth === this.getAuth() && item === this.selected) this.favoriteBtn.disabled = false;
    }
  }
}
