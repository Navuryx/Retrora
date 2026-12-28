import { readKey } from "./account.js";
import { loadAsset, settleImage, withDeadline } from "./startup.js";

export const CHARACTER_SLOTS = Object.freeze([
  { id: "outfit", name: "Outfit", prefix: "AthenaCharacter" },
  { id: "backpack", name: "Back Bling", prefix: "AthenaBackpack" },
  { id: "pickaxe", name: "Pickaxe", prefix: "AthenaPickaxe" },
  { id: "glider", name: "Glider", prefix: "AthenaGlider" },
  { id: "contrail", name: "Contrail", prefix: "AthenaSkyDiveContrail" },
]);

export const LOCKER_CATEGORIES = Object.freeze([
  { id: "character", title: "CHARACTER", label: "Character loadout", slots: CHARACTER_SLOTS },
  { id: "emotes", title: "EMOTES", label: "Emote loadout", slots: Object.freeze([
    { id: "emote", name: "Emote", prefix: "AthenaDance" },
  ]) },
  { id: "wraps", title: "WRAPS", label: "Wrap loadout", slots: Object.freeze([
    { id: "wrap", name: "Wrap", prefix: "AthenaItemWrap" },
  ]) },
  { id: "lobby", title: "LOBBY", label: "Lobby loadout", slots: Object.freeze([
    { id: "music", name: "Lobby Music", prefix: "AthenaMusicPack" },
    { id: "loadingscreen", name: "Loading Screen", prefix: "AthenaLoadingScreen" },
    { id: "banner", name: "Banner Icon", prefix: "HomebaseBannerIcon" },
  ]) },
]);

export const LOCKER_SLOTS = Object.freeze(LOCKER_CATEGORIES.flatMap(category => category.slots));

export function lockerData(value) {
  if (!value || !Array.isArray(value.free) || !Array.isArray(value.owned) || !Array.isArray(value.granted)
      || !value.loadout || typeof value.loadout !== "object" || Array.isArray(value.loadout)
      || value.free.length + value.owned.length + value.granted.length > 16384) throw new Error("The Locker returned invalid account data.");
  const items = new Map();
  for (const item of [...value.free, ...value.owned]) {
    if (!item || typeof item.template !== "string" || !/^[A-Za-z]+:[A-Za-z0-9_-]{1,96}$/.test(item.template)
        || typeof item.kind !== "string" || typeof item.name !== "string" || !item.name.trim() || item.name.length > 128
        || /[\u0000-\u001f\u007f]/.test(item.name)) throw new Error("The Locker returned an invalid item.");
    const slot = LOCKER_SLOTS.find(slot => slot.id === item.kind);
    if (slot && !item.template.startsWith(slot.prefix + ":")) throw new Error("The Locker returned an item in the wrong slot.");
    if (slot) items.set(item.template, { template: item.template, kind: item.kind, name: item.name });
  }
  const loadout = {};
  for (const slot of LOCKER_SLOTS) {
    const template = value.loadout[slot.id] ?? "";
    if (typeof template !== "string" || (template && !new RegExp(`^${slot.prefix}:[A-Za-z0-9_-]{1,96}$`).test(template))) throw new Error("The saved Locker loadout is invalid.");
    loadout[slot.id] = template;
  }
  return { items: [...items.values()], loadout, customEquipped: value.equipped_custom != null };
}

export class Locker {
  constructor(getAuth) {
    this.getAuth = getAuth;
    this.root = document.getElementById("locker");
    this.status = document.getElementById("locker-status");
    this.slots = document.getElementById("locker-slots");
    this.choices = document.getElementById("locker-items");
    this.retry = document.getElementById("locker-retry");
    this.generation = 0;
    this.urls = [];
    this.font = null;
    this.controller = null;
    this.data = null;
    this.category = LOCKER_CATEGORIES[0];
    this.slot = null;
    this.saving = false;
    this.previewGeneration = 0;
    this.previewItem = null;
    this.previewUrl = null;
    this.lastActivation = null;
    document.getElementById("locker-open").addEventListener("click", () => this.open());
    document.getElementById("locker-back").addEventListener("click", () => this.back());
    document.getElementById("lobby-play-tab").addEventListener("click", () => this.close(false));
    for (const button of this.root.querySelectorAll("[data-locker-category]")) {
      button.addEventListener("click", () => {
        if (!this.saving) this.selectCategory(button.dataset.lockerCategory);
      });
    }
    this.retry.addEventListener("click", () => this.load());
    addEventListener("winterfest-page", event => { if (event.detail !== "locker" && !this.root.hidden) this.close(false); });
    addEventListener("storage", event => {
      if (!this.root.hidden && (event.key === null || ["retrora.access", "retrora.refresh", "retrora.user"].includes(event.key))) this.close(false);
    });
  }

  clear() {
    this.generation++;
    this.clearPreview();
    this.controller?.abort();
    this.controller = null;
    this.slots.replaceChildren();
    this.choices.replaceChildren();
    this.choices.hidden = true;
    this.slots.hidden = false;
    this.status.textContent = "";
    this.retry.hidden = true;
    this.data = null;
    this.slot = null;
    this.saving = false;
    for (const url of this.urls) URL.revokeObjectURL(url);
    this.urls = [];
    if (this.font) document.fonts.delete(this.font);
    this.font = null;
    for (const image of this.root.querySelectorAll("[data-locker-icon]")) {
      image.removeAttribute("src");
      image.parentElement.style.removeProperty("mask-image");
    }
  }

  selectCategory(id) {
    if (this.saving) return;
    this.category = LOCKER_CATEGORIES.find(entry => entry.id === id) || LOCKER_CATEGORIES[0];
    this.slot = null;
    this.clearPreview();
    this.choices.hidden = true;
    this.slots.hidden = false;
    this.slots.setAttribute("aria-label", this.category.label);
    document.getElementById("locker-heading").textContent = this.category.title;
    for (const button of this.root.querySelectorAll("[data-locker-category]")) {
      if (button.dataset.lockerCategory === this.category.id) button.setAttribute("aria-current", "page");
      else button.removeAttribute("aria-current");
    }
    if (this.data) this.renderSlots();
  }

  open() {
    if (document.body.dataset.state !== "lobby" || document.getElementById("lobby").inert || document.getElementById("locker-open").disabled) return;
    dispatchEvent(new CustomEvent("winterfest-page", { detail: "locker" }));
    this.root.hidden = false;
    document.body.dataset.page = "locker";
    for (const button of document.querySelectorAll(".lobby-navigation .lobby-tab")) {
      const selected = button.id === "locker-open";
      button.classList.toggle("selected", selected);
      if (selected) button.setAttribute("aria-current", "page"); else button.removeAttribute("aria-current");
    }
    this.selectCategory("character");
    document.getElementById("locker-back").focus();
    this.load();
  }

  close(restoreFocus = true) {
    const wasOpen = !this.root.hidden;
    this.clear();
    this.root.hidden = true;
    if (!wasOpen) return;
    delete document.body.dataset.page;
    document.getElementById("locker-open").classList.remove("selected");
    document.getElementById("locker-open").removeAttribute("aria-current");
    document.getElementById("lobby-play-tab").classList.add("selected");
    document.getElementById("lobby-play-tab").setAttribute("aria-current", "page");
    if (restoreFocus) document.getElementById("locker-open").focus();
  }

  back() {
    this.clearPreview();
    if (this.slot && !this.saving) {
      const slot = this.slot;
      this.slot = null;
      this.choices.hidden = true;
      this.slots.hidden = false;
      document.getElementById("locker-heading").textContent = this.category.title;
      this.slots.querySelector(`[data-slot="${slot.id}"]`)?.focus();
    } else this.close();
  }

  async load() {
    this.clear();
    const generation = this.generation;
    const controller = new AbortController();
    this.controller = controller;
    const auth = this.getAuth(), user = auth?.user;
    const current = () => generation === this.generation && this.getAuth() === auth && auth?.user === user && !this.root.hidden && document.body.dataset.state === "lobby";
    this.current = current;
    this.status.textContent = "Loading Locker…";
    document.getElementById("locker-heading").textContent = this.category.title;
    try {
      const manifest = await withDeadline(async signal => {
        const response = await fetch(new URL("./ui/locker/assets.json", import.meta.url), { signal, cache: "no-store" });
        if (!response.ok) throw new Error("The original Locker assets are unavailable.");
        const text = await response.text();
        if (text.length > 8192) throw new Error("The Locker asset list exceeds its limit.");
        return JSON.parse(text);
      }, controller.signal);
      if (manifest.source_build !== "++Fortnite+Release-28.01-CL-30313795") throw new Error("The Locker assets belong to another build.");
      for (const name of ["Character", "Emote", "Wraps", "Lobby_Image", "Instruments", "Vehicle", "Music", "heading"]) {
        const asset = manifest.assets?.[name];
        if (!asset || !/^\.\/ui\/locker\/[a-z_.]+\.(png|otf)$/.test(asset.url) || !Number.isSafeInteger(asset.bytes) || asset.bytes < 12 || asset.bytes > 1024 * 1024 || !/^[a-f0-9]{64}$/.test(asset.sha256)) throw new Error("An original Locker asset is invalid.");
        const bytes = await loadAsset(asset, new URL("./", import.meta.url), controller.signal);
        if (!current()) return;
        if (name === "heading") {
          const font = new FontFace("Winterfest Heading Now", bytes.slice().buffer, { weight: "700", style: "italic" });
          await withDeadline(() => font.load(), controller.signal);
          if (!current()) return;
          document.fonts.add(font);
          this.font = font;
        } else {
          const url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
          this.urls.push(url);
          const image = this.root.querySelector(`[data-locker-icon="${name}"]`);
          image.src = url;
          await settleImage(image);
          if (!current()) return;
          if (image.naturalWidth !== asset.width || image.naturalHeight !== asset.height) throw new Error("An original Locker icon has invalid dimensions.");
          image.parentElement.style.maskImage = `url("${url}")`;
        }
      }
      if (!auth || !readKey("retrora.access")) { this.status.textContent = "Sign in to view your Locker."; this.retry.hidden = false; return; }
      const data = lockerData(await auth.authorized("/api/v1/cosmetics/locker?build=28.01", { signal: controller.signal }));
      if (!current()) return;
      this.data = data;
      this.renderSlots();
      this.status.textContent = data.customEquipped ? "A custom cosmetic is equipped. Custom cosmetic previews are not available here yet." : "";
    } catch (error) {
      if (!current()) return;
      this.status.textContent = error.message || "Your Locker could not be loaded.";
      this.retry.hidden = false;
    }
  }

  renderSlots() {
    this.slots.replaceChildren();
    this.slots.setAttribute("aria-label", this.category.label);
    for (const slot of this.category.slots) {
      const button = document.createElement("button");
      button.type = "button";
      button.dataset.slot = slot.id;
      const title = document.createElement("strong");
      title.textContent = slot.name;
      const selected = document.createElement("span");
      const template = this.data.loadout[slot.id];
      selected.textContent = this.data.items.find(item => item.template === template)?.name || (template ? "Saved item unavailable" : "None");
      button.append(title, selected);
      button.addEventListener("click", () => this.choose(slot));
      this.slots.append(button);
    }
  }

  clearPreview(clearActivation = true) {
    ++this.previewGeneration;
    this.previewItem = null;
    if (clearActivation) this.lastActivation = null;
    if (this.previewUrl) URL.revokeObjectURL(this.previewUrl);
    this.previewUrl = null;
    const image = document.getElementById("locker-preview-image");
    image.hidden = true;
    image.removeAttribute("src");
    image.alt = "";
    document.getElementById("locker-preview").hidden = true;
    document.getElementById("locker-preview-name").textContent = "";
    document.getElementById("locker-preview-status").textContent = "";
    this.choices.querySelectorAll("[data-previewed]").forEach(button => delete button.dataset.previewed);
  }

  async preview(slot, item) {
    if (!this.current?.() || this.saving || this.slot !== slot) return;
    if (item.template && !this.data.items.some(owned => owned.kind === slot.id && owned.template === item.template)) return;
    this.clearPreview(false);
    const generation = this.previewGeneration, currentAccount = this.current;
    const current = () => generation === this.previewGeneration && currentAccount() && this.slot === slot;
    this.previewItem = { ...item, slot: slot.id };
    document.getElementById("locker-preview").hidden = false;
    document.getElementById("locker-preview-name").textContent = item.name;
    this.choices.querySelectorAll("button").forEach(button => { if (button.dataset.template === item.template) button.dataset.previewed = "true"; });
    const status = document.getElementById("locker-preview-status");
    if (!item.template) { status.textContent = "No cosmetic selected. Double-click to confirm."; return; }
    status.textContent = "Loading original preview…";
    let url = null;
    try {
      const art = await withDeadline(async signal => {
        const response = await fetch(new URL("./ui/shop/art.json", import.meta.url), { signal, cache: "no-store" });
        if (!response.ok) throw new Error("Original preview unavailable for this item.");
        const text = await response.text();
        if (text.length > 131072) throw new Error("The preview asset index exceeds its limit.");
        return JSON.parse(text);
      }, this.controller.signal);
      if (!current()) return;
      const asset = art[item.template];
      if (!asset) {
        status.textContent = this.data.loadout[slot.id] === item.template ? "Equipped" : "Double-click to equip.";
        return;
      }
      if (!/^[a-z0-9-]+\.png$/.test(asset.file) || !/^[a-f0-9]{64}$/.test(asset.sha256)
          || !Number.isSafeInteger(asset.bytes) || asset.bytes < 1 || asset.bytes > 4 * 1024 * 1024) throw new Error("Original preview unavailable for this item.");
      const bytes = await loadAsset({ ...asset, url: `./ui/shop/${asset.file}` }, new URL("./", import.meta.url), this.controller.signal);
      if (!current()) return;
      url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
      const decoded = new Image();
      decoded.src = url;
      await settleImage(decoded);
      if (!current()) return;
      if (decoded.naturalWidth !== 1024 || decoded.naturalHeight !== 1024) throw new Error("The original preview has invalid dimensions.");
      this.previewUrl = url;
      url = null;
      const image = document.getElementById("locker-preview-image");
      image.src = this.previewUrl;
      image.alt = item.name;
      image.hidden = false;
      status.textContent = this.data.loadout[slot.id] === item.template ? "Equipped" : "Preview only. Double-click to equip.";
    } catch (error) {
      if (current()) status.textContent = error.message || "The original preview could not load.";
    } finally {
      if (url) URL.revokeObjectURL(url);
    }
  }

  choose(slot) {
    if (!this.data || this.saving) return;
    this.slot = slot;
    this.clearPreview();
    this.slots.hidden = true;
    this.choices.hidden = false;
    this.choices.replaceChildren();
    this.status.textContent = "";
    document.getElementById("locker-heading").textContent = slot.name.toUpperCase();
    const items = [{ template: "", name: "None" }, ...this.data.items.filter(item => item.kind === slot.id)];
    for (const item of items) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = item.name;
      button.setAttribute("aria-pressed", String(this.data.loadout[slot.id] === item.template));
      button.dataset.template = item.template;
      button.addEventListener("click", event => {
        if (this.saving) return;
        this.preview(slot, item);
        const now = performance.now(), previous = this.lastActivation;
        const repeatedActivation = event.detail === 0 || event.pointerType === "touch";
        this.lastActivation = repeatedActivation ? { template: item.template, slot: slot.id, time: now } : null;
        if (repeatedActivation && previous?.template === item.template && previous.slot === slot.id && now - previous.time < 500) {
          this.lastActivation = null;
          this.save(slot, item);
        }
      });
      button.addEventListener("dblclick", event => { event.preventDefault(); this.save(slot, item); });
      this.choices.append(button);
    }
    this.choices.querySelector('[aria-pressed="true"]')?.focus();
    if (!this.choices.contains(document.activeElement)) this.choices.firstElementChild.focus();
  }

  async save(slot, item) {
    if (!this.current?.() || this.saving || this.slot !== slot || this.data.loadout[slot.id] === item.template) return;
    if (this.previewItem?.slot !== slot.id || this.previewItem.template !== item.template) return;
    if (item.template && !this.data.items.some(owned => owned.kind === slot.id && owned.template === item.template)) return;
    const current = this.current;
    this.saving = true;
    this.status.textContent = "Saving…";
    for (const button of this.choices.querySelectorAll("button")) button.disabled = true;
    try {
      await this.getAuth().authorized("/api/v1/cosmetics/loadout?build=28.01", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ slot: slot.id, template: item.template }), signal: this.controller.signal });
      if (!current()) return;
      const data = lockerData(await this.getAuth().authorized("/api/v1/cosmetics/locker?build=28.01", { signal: this.controller.signal }));
      if (!current()) return;
      this.data = data;
      if (data.loadout[slot.id] !== item.template) throw new Error("The account did not confirm this loadout. Reload your Locker before trying again.");
      this.saving = false;
      this.renderSlots();
      this.back();
      this.status.textContent = "Loadout saved to your account.";
    } catch (error) {
      if (!current()) return;
      this.status.textContent = error.message || "The save could not be confirmed. Reload your Locker before trying again.";
      this.retry.hidden = false;
      this.saving = false;
    }
  }
}
