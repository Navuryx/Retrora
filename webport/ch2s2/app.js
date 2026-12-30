import { MenuPad, activate, moveFocus } from "../frontend.js?v=__BUILD__";
import { Auth, accountHome, apiBase, forget } from "./account.js?v=__BUILD__";
import { Ch2s2Locker } from "./locker.js?v=__BUILD__";
import { APOLLO_MODES, loadApolloMode, saveApolloMode } from "./modes.js?v=__BUILD__";
import { Ch2s2Shop } from "./shop.js?v=__BUILD__";

const statusEl = document.getElementById("startup-status");
const signinLink = document.getElementById("signin-link");
const retryBtn = document.getElementById("retry-btn");
const startupEl = document.getElementById("startup");
const lobbyEl = document.getElementById("lobby");
const walletEl = document.getElementById("wallet-balance");
const nameEl = document.getElementById("player-name");
const playStatus = document.getElementById("play-status");
const modeTitle = document.getElementById("selected-mode-title");
const modeSub = document.getElementById("selected-mode-sub");
const modeGrid = document.getElementById("mode-grid");

let auth = null;
let user = null;
let activeTab = "play";
let selectedMode = APOLLO_MODES[0];

const locker = new Ch2s2Locker(() => auth);
const shop = new Ch2s2Shop(() => auth, balance => {
  walletEl.textContent = `${balance.toLocaleString()} V`;
});

function renderModes() {
  modeTitle.textContent = selectedMode.title;
  modeSub.textContent = selectedMode.description;
  modeGrid.replaceChildren(...APOLLO_MODES.map(mode => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "mode-card";
    btn.setAttribute("aria-pressed", String(mode.id === selectedMode.id));
    const title = document.createElement("strong");
    title.textContent = mode.title;
    const sub = document.createElement("span");
    sub.textContent = mode.description;
    btn.append(title, sub);
    btn.addEventListener("click", () => {
      selectedMode = saveApolloMode(user?.account_id, mode.id);
      playStatus.textContent = "";
      renderModes();
    });
    return btn;
  }));
}

function selectTab(tab) {
  if (!["play", "agents", "locker", "shop"].includes(tab)) return;
  activeTab = tab;
  document.body.dataset.page = tab;
  document.querySelectorAll(".tabs [data-tab]").forEach(btn => {
    btn.setAttribute("aria-selected", String(btn.dataset.tab === tab));
  });
  document.querySelectorAll("[data-panel]").forEach(panel => {
    panel.hidden = panel.dataset.panel !== tab;
  });
  if (tab === "locker") void locker.load();
  if (tab === "shop") void shop.load();
}

document.querySelectorAll(".tabs [data-tab]").forEach(btn => {
  btn.addEventListener("click", () => selectTab(btn.dataset.tab));
});
document.getElementById("open-modes-btn").addEventListener("click", () => {
  modeGrid.scrollIntoView({ behavior: "smooth", block: "center" });
});
export function apolloMatchUrl(mode, pageLocation = globalThis.location || { protocol: "https:", hostname: "retrora.org", href: "https://retrora.org/play/12.00/", search: "" }) {
  const hosted = /^(?:www\.)?retrora\.(?:lol|org)$/i.test(pageLocation.hostname || "");
  const base = pageLocation.protocol === "file:" ? "https://retrora.org/play/" : hosted ? "/play/" : "../index.html";
  const target = new URL(base, pageLocation.href);
  const id = mode?.id || "Playlist_DefaultSolo";
  const size = id === "Playlist_DefaultDuo" ? "duo" : id === "Playlist_Trios" ? "trio" : (id === "Playlist_DefaultSquad" || id === "Playlist_Respawn_24") ? "squad" : "solo";
  target.searchParams.set("release", "12.00");
  target.searchParams.set("play", "1");
  target.searchParams.set("mode", size);
  target.searchParams.set("playlist", id);
  if (id === "Playlist_PlaygroundV2") target.searchParams.set("bots", "0");
  const current = new URLSearchParams(pageLocation.search || "");
  for (const key of ["auth", "api", "match", "bots", "data", "files", "gl", "touch", "anticheat_test"]) {
    const val = current.get(key);
    if (val !== null && !target.searchParams.has(key)) target.searchParams.set(key, val);
  }
  return target;
}

document.getElementById("play-btn").addEventListener("click", () => {
  playStatus.textContent = `Launching ${selectedMode.title} on Apollo Island…`;
  location.assign(apolloMatchUrl(selectedMode));
});
document.getElementById("signout-btn").addEventListener("click", () => {
  forget();
  location.assign(accountHome());
});
retryBtn.addEventListener("click", () => void boot());

const menuPad = new MenuPad();
let prevButtons = [];
function pollMenuPad(nowMs) {
  const pad = Array.from(navigator.getGamepads?.() || []).find(Boolean);
  if (pad) {
    const down = pad.buttons.map(button => Boolean(button?.pressed || button?.value > 0.5));
    const pressed = down.map((isDown, index) => isDown && !prevButtons[index]);
    prevButtons = down;
    const step = menuPad.step(pad.axes || [], down, pressed, nowMs / 1000);
    const scope = lobbyEl.hidden ? startupEl : document.querySelector(`[data-panel="${activeTab}"]`) || lobbyEl;
    if (step.move) moveFocus(scope, step.move[0], step.move[1]);
    if (step.tab && !lobbyEl.hidden) {
      const tabs = ["play", "agents", "locker", "shop"];
      const next = (tabs.indexOf(activeTab) + step.tab + tabs.length) % tabs.length;
      selectTab(tabs[next]);
    }
    if (step.accept) activate(document.activeElement);
    if (step.back && activeTab !== "play") selectTab("play");
  } else if (prevButtons.length) {
    prevButtons = [];
    menuPad.reset();
  }
  requestAnimationFrame(pollMenuPad);
}
requestAnimationFrame(pollMenuPad);

async function boot() {
  signinLink.hidden = true;
  retryBtn.hidden = true;
  statusEl.textContent = "Checking Retrora session…";
  try {
    auth = new Auth(apiBase());
    const me = await auth.me();
    user = me;
    nameEl.textContent = me?.display_name || me?.username || "Agent";
    selectedMode = loadApolloMode(me?.account_id);
    renderModes();
    startupEl.hidden = true;
    lobbyEl.hidden = false;
    selectTab("play");
    void auth.authorized("/api/v1/game/item-shop?build=12.00").then(data => {
      if (Number.isSafeInteger(data?.balance) && data.balance >= 0) walletEl.textContent = `${data.balance.toLocaleString()} V`;
    }).catch(() => {});
  } catch {
    statusEl.textContent = "Sign in to enter Chapter 2 Season 2 (12.00).";
    signinLink.href = accountHome();
    signinLink.hidden = false;
    retryBtn.hidden = false;
  }
}

void boot();
