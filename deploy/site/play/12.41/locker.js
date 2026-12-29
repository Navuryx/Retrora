import { fetchCh2s2Locker, saveCh2s2Loadout } from "./account.js?v=85d261962d3f";
import { cosmeticIconUrl } from "./shop.js?v=85d261962d3f";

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
    this.data = { items: [], loadout: {} };
    this.activeSlot = CH2S2_SLOTS[0].id;
    this.selected = null;
    this.saving = false;
    this.loadGeneration = 0;
    this.equipBtn.addEventListener("click", () => this.equipSelected());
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
        this.equipBtn.disabled = true;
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

  async equipSelected() {
    const auth = this.getAuth();
    if (!auth || !this.selected || this.saving) return;
    const slot = this.activeSlot;
    const selected = this.selected;
    this.saving = true;
    this.equipBtn.disabled = true;
    this.statusEl.textContent = "Saving 12.41 loadout…";
    try {
      await saveCh2s2Loadout(auth, slot, selected.template);
      if (auth !== this.getAuth()) return;
      this.data.loadout[slot] = selected.template;
      if (this.activeSlot === slot && this.selected?.template === selected.template) {
        this.previewMeta.textContent = "Currently equipped for 12.41.";
      }
      this.statusEl.textContent = `Equipped ${selected.name || selected.template}.`;
      this.renderItems();
    } catch (error) {
      if (auth !== this.getAuth()) return;
      this.statusEl.textContent = error.message || "Could not save loadout.";
    } finally {
      this.saving = false;
      this.equipBtn.disabled = !this.selected || this.data.loadout[this.activeSlot] === this.selected.template;
    }
  }
}
