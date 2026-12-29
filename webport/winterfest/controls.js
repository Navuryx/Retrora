import { activate, connectedGamepad, focusables, MenuPad, moveFocus } from "../frontend.js?v=__BUILD__";

export function nextLobbyTab(tabs, selected, direction) {
  const enabled = tabs.filter(tab => !tab.disabled);
  if (!enabled.length || ![-1, 1].includes(direction)) return null;
  const current = enabled.indexOf(selected);
  if (current < 0) return direction > 0 ? enabled[0] : enabled.at(-1);
  return enabled[(current + direction + enabled.length) % enabled.length];
}

function cycleLobbyTab(direction) {
  const tabs = [...document.querySelectorAll(".lobby-navigation button.lobby-tab")];
  const selected = tabs.find(tab => tab.getAttribute("aria-current") === "page");
  const next = nextLobbyTab(tabs, selected, direction);
  if (!next || next === selected) return;
  next.click();
  next.focus({ preventScroll: true });
  next.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function activeLayer() {
  const dialog = document.querySelector("dialog[open]");
  if (dialog) return dialog;
  for (const id of ["purchase-receipt", "mode-selection", "party-finder", "vbucks-store", "item-shop", "locker", "winterfest-career", "discover", "lobby", "startup"]) {
    const node = document.getElementById(id);
    if (!node.hidden) return id === "purchase-receipt" ? null : node;
  }
  return null;
}

export class MenuControls {
  constructor(onInput = () => {}) {
    this.onInput = onInput;
    const ua = globalThis.navigator?.userAgent || "";
    const maxTouch = globalThis.navigator?.maxTouchPoints || 0;
    const coarse = matchMedia("(pointer: coarse)").matches || (/Macintosh/.test(ua) && maxTouch > 1) || matchMedia("(hover: none)").matches;
    this.onInput(coarse ? "touch" : "mouse");
    addEventListener("pointerdown", event => this.onInput(event.pointerType === "touch" ? "touch" : "mouse"));
    addEventListener("keydown", () => this.onInput("keyboard"));
    this.navigation = new MenuPad();
    this.previous = null;
    this.pad = null;
    this.frame = null;
    this.running = true;
    this.focused = true;
    addEventListener("blur", () => { this.focused = false; this.reset(); });
    addEventListener("focus", () => { this.focused = true; this.reset(); });
    this.tick = now => {
      if (!this.running) return;
      try { this.poll(now); } finally { this.frame = requestAnimationFrame(this.tick); }
    };
    addEventListener("pagehide", () => {
      this.running = false;
      cancelAnimationFrame(this.frame);
      this.reset();
    });
    addEventListener("pageshow", event => {
      if (!event.persisted || this.running) return;
      this.running = true;
      this.frame = requestAnimationFrame(this.tick);
    });
    this.frame = requestAnimationFrame(this.tick);
  }

  reset() {
    this.previous = null;
    this.pad = null;
    this.navigation.reset();
  }

  poll(now) {
    const pad = document.hidden || !this.focused ? null : connectedGamepad();
    if (!pad) { this.reset(); return; }
    const identity = `${pad.index || 0}:${pad.id || ""}`;
    if (this.pad !== identity) this.reset();
    this.pad = identity;
    const down = Array.from({ length: 17 }, (_, index) => Number.isFinite(pad.buttons[index]?.value) && pad.buttons[index].value >= 0.5);
    const pressed = down.map((value, index) => value && this.previous !== null && !this.previous[index]);
    this.previous = down;
    const axes = Array.from({ length: 4 }, (_, index) => Number.isFinite(pad.axes[index]) ? Math.max(-1, Math.min(1, pad.axes[index])) : 0);
    const action = this.navigation.step(axes, down, pressed, now / 1000);
    if (pressed.some(Boolean) || action.move) this.onInput("gamepad");
    const root = activeLayer();
    if (!root) return;
    if (!action.back && ["lobby", "item-shop", "locker", "winterfest-career"].includes(root.id) && pressed[4] !== pressed[5]) {
      cycleLobbyTab(pressed[5] ? 1 : -1);
      return;
    }
    if (action.back) {
      if (root.tagName === "DIALOG") root.close();
      if (root.id === "item-shop") document.getElementById("item-shop-back").click();
      if (root.id === "locker") document.getElementById("locker-back").click();
      if (root.id === "mode-selection") document.getElementById("mode-close").click();
      if (root.id === "party-finder") document.getElementById("party-close").click();
      if (root.id === "vbucks-store") document.getElementById("store-back").click();
      if (root.id === "discover") document.getElementById("discover-back").click();
      if (root.id === "winterfest-career") document.getElementById("career-back").click();
      if (root.id === "lobby") document.getElementById("lobby-menu-open").click();
      if (root.id === "startup") document.getElementById("home").click();
      return;
    }
    if (action.move) moveFocus(root, ...action.move);
    if (action.accept) {
      if (!focusables(root).includes(document.activeElement)) moveFocus(root, 0, 0);
      activate(document.activeElement);
    }
  }
}
