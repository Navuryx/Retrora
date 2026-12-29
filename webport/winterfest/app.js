import { Auth, accountHome, apiBase, forget, readKey } from "./account.js?v=__BUILD__";
import { loadGroup, loadInterfaceFonts, loadManifest, restoreAccount, settleImage, withDeadline } from "./startup.js?v=__BUILD__";
import { FREE_PACKS, PurchaseStore, receiptDelay } from "./store.js?v=__BUILD__";
import { MenuControls } from "./controls.js?v=__BUILD__";
import { ModePanel } from "./modes.js?v=__BUILD__";
import { waitForLobbyFrame } from "./presentation.js?v=__BUILD__";
import { ItemShop } from "./shop.js?v=__BUILD__";
import { Locker, lockerData } from "./locker.js?v=__BUILD__";
import { SocialPanel } from "./social.js?v=__BUILD__";
import { bindMatchSettings, readMatchSettings } from "./match-settings.js?v=__BUILD__";
import { bindCareerReplays } from "./replays.js?v=__BUILD__";
import { GameAudio, readChapterReplays } from "../frontend.js?v=__BUILD__";

const element = id => document.getElementById(id);
const params = new URLSearchParams(location.search);
const local = ["localhost", "127.0.0.1"].includes(location.hostname);
const localPreview = local && params.get("auth") === "0";
element("locker-open").disabled = false;
const base = new URL("./", import.meta.url);
const lobbyAudio = new GameAudio();
lobbyAudio.base = new URL("../audio/", import.meta.url).href;
let attempt = 0;
let controller = null;
let renderer = null;
let artUrl = null;
let launch = null;
let auth = null;
let interfaceFonts = null;
let walletRequest = 0;
let walletIconUrl = null;
let wordmarkUrl = null;
let purchaseStore = null;
let purchaseBusy = false;
let storeFocus = null;
let storeRequest = 0;
let partyQueue = null;
let lobbyPartyRequest = null;
let careerRequest = 0;
let competeRequest = 0;
const storeArtUrls = new Map();
function updateLobbyStatus(state = modePanel?.state) {
  const node = element("lobby-status");
  if (!node || !state) return;
  const offline = !state.ranked && readMatchSettings().offline === true;
  node.textContent = `Helios Island · ${state.zeroBuild ? "Zero Build (Overshield)" : "Battle Royale"} · ${state.ranked ? "Ranked Solo" : state.label}${offline ? " · Offline" : ""}`;
}
function renderPartySlots(party) {
  const guests = (party?.members || []).filter(member => member.name?.toLowerCase() !== auth?.user?.toLowerCase());
  document.querySelectorAll("[data-party-slot]").forEach((slot, index) => {
    const guest = guests[index];
    slot.classList.toggle("occupied", Boolean(guest));
    slot.textContent = guest ? guest.name : "+";
    slot.setAttribute("aria-label", guest ? `${guest.name} in party. Open Social` : "Open Social");
  });
}
const modePanel = new ModePanel(state => updateLobbyStatus(state));
const itemShop = new ItemShop(() => auth, balance => {
  const wallet = element("wallet-balance");
  wallet.textContent = balance.toLocaleString();
  wallet.setAttribute("aria-label", `${balance.toLocaleString()} V-Bucks`);
});
const locker = new Locker(() => auth);
const social = new SocialPanel(() => auth, () => launch, party => renderPartySlots(party));

class StartupAuth extends Auth {
  constructor(api, signal) {
    super(api);
    this.signal = signal;
  }

  async call(path, options = {}) {
    return withDeadline(signal => super.call(path, { ...options, signal }), this.signal);
  }

  async authorized(path, options = {}) {
    if (localPreview) throw new Error("Sign in to use account services.");
    return super.authorized(path, options);
  }
}

element("home").href = localPreview ? new URL("./index.html?auth=0", base).href : accountHome();

async function loadWordmark(manifest, cache, generation) {
  if (!manifest.interface_wordmark) throw new Error("The original wordmark is unavailable in this release.");
  const url = URL.createObjectURL(new Blob([cache.get(manifest.interface_wordmark)], { type: "image/png" }));
  const images = [element("wordmark"), element("lobby-wordmark")];
  try {
    for (const image of images) image.src = url;
    await Promise.all(images.map(image => settleImage(image)));
    if (generation !== attempt) { URL.revokeObjectURL(url); return; }
    if (images.some(image => image.naturalWidth !== 1024 || image.naturalHeight !== 256)) throw new Error("The original wordmark has invalid dimensions.");
    wordmarkUrl = url;
    for (const image of images) image.hidden = false;
    element("wordmark-fallback").hidden = true;
    element("lobby-wordmark-fallback").hidden = true;
  } catch (error) {
    URL.revokeObjectURL(url);
    throw error;
  }
}

function status(state, message, detail, progress = null) {
  document.body.dataset.state = state;
  element("status").textContent = message;
  element("detail").textContent = detail;
  element("progress").hidden = ["error", "ready"].includes(state);
  if (progress === null) element("progress").removeAttribute("value");
  else {
    element("progress").max = 1;
    element("progress").value = Math.max(0, Math.min(1, progress));
  }
  element("continue").hidden = state !== "ready";
  element("continue").disabled = state !== "ready";
  element("retry").hidden = state !== "error";
}

function failed(error, generation) {
  if (generation !== attempt) return;
  controller?.abort(error);
  storeRequest++;
  modePanel.close(false);
  closeDiscover(false);
  itemShop.close(false);
  locker.close(false);
  closeCareer(false);
  element("winterfest-menu").close();
  element("lobby-emotes").close();
  element("winterfest-compete").close();
  element("winterfest-settings").close();
  element("winterfest-gifts")?.close();
  element("winterfest-battlepass")?.close();
  element("winterfest-chat")?.close();
  chatSocket?.close();
  chatSocket = null;
  element("vbucks-store").hidden = true;
  element("purchase-receipt").hidden = true;
  element("vbucks-store").inert = false;
  element("lobby").inert = false;
  renderer?.dispose();
  renderer = null;
  const canvas = element("scene");
  canvas.replaceWith(canvas.cloneNode(false));
  element("lobby").hidden = true;
  element("startup").hidden = false;
  status("error", "Winterfest couldn’t start", error.message || "Please try again.");
  element("retry").focus();
}

async function boot() {
  if (partyQueue) partyQueue.cancelled = true;
  partyQueue = null;
  playButton.textContent = "Play";
  playButton.disabled = false;
  element("lobby-mode").disabled = false;
  element("winterfest-gifts").close();
  closeCareer(false);
  element("winterfest-menu").close();
  element("lobby-emotes").close();
  element("winterfest-compete").close();
  element("winterfest-battlepass")?.close();
  element("winterfest-chat")?.close();
  element("winterfest-settings").close();
  if (chatSocket) { try { chatSocket.close(); } catch {} chatSocket = null; }
  const generation = ++attempt;
  controller?.abort();
  controller = new AbortController();
  auth = new StartupAuth(apiBase(params), controller.signal);
  renderer?.dispose();
  renderer = null;
  element("menu-outfit").src = "../cosmetics/CID_001_Athena_Commando_F_Default.png";
  launch = null;
  purchaseStore = null;
  purchaseBusy = false;
  storeRequest++;
  for (const url of storeArtUrls.values()) URL.revokeObjectURL(url);
  storeArtUrls.clear();
  element("vbucks-offers").replaceChildren();
  element("vbucks-store").hidden = true;
  element("purchase-receipt").hidden = true;
  modePanel.restore(null);
  closeDiscover(false);
  social.close(false);
  itemShop.close(false);
  locker.close(false);
  element("lobby").inert = false;
  element("vbucks-store").inert = false;
  interfaceFonts?.dispose();
  interfaceFonts = null;
  if (wordmarkUrl) URL.revokeObjectURL(wordmarkUrl);
  wordmarkUrl = null;
  for (const id of ["wordmark", "lobby-wordmark"]) { element(id).hidden = true; element(id).removeAttribute("src"); }
  element("wordmark-fallback").hidden = false;
  element("lobby-wordmark-fallback").hidden = false;
  if (walletIconUrl) URL.revokeObjectURL(walletIconUrl);
  walletIconUrl = null;
  element("wallet-icon").hidden = true;
  element("wallet-icon").removeAttribute("src");
  element("wallet-icon").style.maskImage = "";
  element("startup").hidden = false;
  element("lobby").hidden = true;
  status("account", "CONNECTING…", "");
  try {
    if (!await restoreAccount(auth, readKey, forget, localPreview)) {
      if (generation === attempt) location.replace(accountHome());
      return;
    }
    if (generation !== attempt) return;
    purchaseStore = new PurchaseStore(auth);
    status("loading", "LOADING…", "", 0);
    const manifest = await loadManifest(new URL("startup.json", base), controller.signal);
    const cache = new Map();
    await loadGroup(manifest, "startup_assets", base, cache, controller.signal,
      progress => { if (generation === attempt) status("loading", "LOADING…", "", progress); });
    if (generation !== attempt) return;
    const fonts = await loadInterfaceFonts(manifest, cache, controller.signal);
    if (generation !== attempt) { fonts.dispose(); return; }
    interfaceFonts = fonts;
    await loadWordmark(manifest, cache, generation);
    if (generation !== attempt) return;
    if (manifest.wallet_icon) {
      const icon = URL.createObjectURL(new Blob([cache.get(manifest.wallet_icon)], { type: "image/png" }));
      element("wallet-icon").src = icon;
      try { await settleImage(element("wallet-icon")); } catch (error) { URL.revokeObjectURL(icon); throw error; }
      if (generation !== attempt) { URL.revokeObjectURL(icon); return; }
      walletIconUrl = icon;
      element("wallet-icon").style.maskImage = `url("${icon}")`;
      document.documentElement.style.setProperty("--currency-icon", `url("${icon}")`);
      element("wallet-icon").hidden = false;
    }
    const url = URL.createObjectURL(new Blob([cache.get(manifest.startup_art)], { type: "image/png" }));
    const previous = artUrl;
    element("art").src = url;
    await settleImage(element("art"));
    if (generation !== attempt) {
      URL.revokeObjectURL(url);
      return;
    }
    artUrl = url;
    if (previous) URL.revokeObjectURL(previous);
    element("art").hidden = false;
    element("backdrop").style.backgroundImage = `url("${url}")`;
    launch = { generation, manifest, cache, signal: controller.signal, authenticated: !localPreview };
    status("ready", "", "", 1);
    element("continue").focus();
  } catch (error) {
    failed(error, generation);
  }
}

async function refreshWallet() {
  const generation = attempt, request = ++walletRequest, account = auth;
  const current = () => generation === attempt && request === walletRequest && auth === account && document.body.dataset.state === "lobby";
  const balance = element("wallet-balance"), retry = element("wallet-retry");
  balance.textContent = "…";
  balance.setAttribute("aria-label", "Loading V-Bucks balance");
  balance.removeAttribute("title");
  retry.hidden = true;
  try {
    const value = await account.wallet();
    if (!current()) return;
    balance.textContent = value.toLocaleString();
    balance.setAttribute("aria-label", `${value.toLocaleString()} V-Bucks`);
  } catch (error) {
    if (!current()) return;
    balance.textContent = "--";
    balance.setAttribute("aria-label", "V-Bucks balance unavailable");
    balance.title = error.message || "Your V-Bucks balance could not be loaded.";
    retry.hidden = !readKey("retrora.access");
  }
}

async function openStore() {
  if (!purchaseStore || purchaseBusy || document.body.dataset.state !== "lobby") return;
  if (element("vbucks-store").hidden) storeFocus = document.activeElement;
  const currentLaunch = launch, request = ++storeRequest;
  const current = () => currentLaunch === launch && request === storeRequest && !element("vbucks-store").hidden;
  const offers = element("vbucks-offers");
  element("store-back").disabled = false;
  element("store-retry").hidden = true;
  element("lobby").inert = true;
  element("vbucks-store").hidden = false;
  if (offers.childElementCount) { element("store-status").textContent = ""; offers.querySelector("button")?.focus(); return; }
  element("store-status").textContent = "Loading the original store artwork…";
  element("store-back").focus();
  try {
    if (!currentLaunch?.manifest.store_art || !currentLaunch.manifest.store_presentation) throw new Error("The original store artwork is unavailable in this release.");
    await loadGroup(currentLaunch.manifest, "store_assets", base, currentLaunch.cache, currentLaunch.signal, () => {});
    if (!current()) return;
    const layout = currentLaunch.manifest.store_presentation;
    for (const name of ["base_color", "footer_color", "price_color"]) element("vbucks-store").style.setProperty(`--offer-${name.replaceAll("_", "-")}`, `#${layout[name]}`);
    for (const name of ["amount_size", "footer_height"]) element("vbucks-store").style.setProperty(`--offer-${name.replaceAll("_", "-")}`, `${layout[name]}px`);
    const images = [];
    const cards = FREE_PACKS.map(amount => {
      const asset = currentLaunch.manifest.store_art[String(amount)];
      if (!storeArtUrls.has(asset)) storeArtUrls.set(asset, URL.createObjectURL(new Blob([currentLaunch.cache.get(asset)], { type: "image/png" })));
      const image = document.createElement("img");
      image.alt = "";
      image.src = storeArtUrls.get(asset);
      image.dataset.source = asset;
      image.className = "offer-art";
      images.push(image);
      const button = document.createElement("button");
      button.type = "button";
      button.dataset.amount = String(amount);
      button.setAttribute("aria-label", `Purchase ${amount.toLocaleString()} free Retrora V-Bucks`);
      button.append(image);
      const details = document.createElement("span");
      details.className = "offer-details";
      button.append(details);
      for (const [name, text] of [["offer-amount", amount.toLocaleString()], ["offer-currency", "V-BUCKS"], ["offer-price", "Free"]]) {
        const label = document.createElement("span");
        label.className = name;
        label.textContent = text;
        (name === "offer-price" ? button : details).append(label);
      }
      return button;
    });
    await Promise.all(images.map(image => settleImage(image)));
    if (!current()) return;
    if (images.some(image => image.naturalWidth > 2048 || image.naturalHeight > 2048)) throw new Error("An original offer texture exceeds its size limit.");
    offers.replaceChildren(...cards);
    element("store-status").textContent = "";
    offers.querySelector("button")?.focus();
  } catch (error) {
    if (!current()) return;
    element("store-status").textContent = error.message || "The original store artwork could not be loaded.";
    element("store-retry").hidden = false;
    element("store-retry").focus();
  }
}

function closeStore() {
  if (purchaseBusy) return;
  storeRequest++;
  element("vbucks-store").hidden = true;
  element("lobby").inert = false;
  if (storeFocus?.isConnected) storeFocus.focus();
  refreshWallet();
}

async function purchasePack(amount, button) {
  if (purchaseBusy || !purchaseStore || !FREE_PACKS.includes(amount)) return;
  const generation = attempt, store = purchaseStore, owner = auth.user, signal = controller.signal;
  const current = () => generation === attempt && store === purchaseStore && !signal.aborted;
  const offers = element("vbucks-offers");
  purchaseBusy = true;
  walletRequest++;
  for (const offer of offers.querySelectorAll("button")) offer.disabled = true;
  element("store-back").disabled = true;
  element("store-status").textContent = "Processing…";
  try {
    const receipt = await store.purchase(amount);
    if (!current()) return;
    if (auth.user !== owner) throw new Error("Your sign-in changed. Please try again.");
    element("receipt-amount").textContent = `${receipt.amount.toLocaleString()} V-Bucks`;
    element("receipt-invoice").textContent = `Invoice ID: RTR-${receipt.purchaseId.slice(3).toUpperCase()}`;
    element("vbucks-store").inert = true;
    element("purchase-receipt").hidden = false;
    element("purchase-receipt").focus();
    await receiptDelay(signal);
    if (!current()) return;
    if (auth.user !== owner) throw new Error("Your sign-in changed. Please try again.");
    store.complete(receipt);
    element("wallet-balance").textContent = receipt.balance.toLocaleString();
    element("wallet-balance").setAttribute("aria-label", `${receipt.balance.toLocaleString()} V-Bucks`);
    element("purchase-receipt").hidden = true;
    element("vbucks-store").inert = false;
    element("store-status").textContent = `${receipt.amount.toLocaleString()} V-Bucks added.`;
    button.disabled = false;
    button.focus();
  } catch (error) {
    if (!current()) return;
    if (auth.user !== owner) { boot(); return; }
    element("purchase-receipt").hidden = true;
    element("vbucks-store").inert = false;
    element("store-status").textContent = error.message || "Purchasing Temporarily Unavailable";
  } finally {
    if (current()) {
      purchaseBusy = false;
      for (const offer of offers.querySelectorAll("button")) offer.disabled = false;
      element("store-back").disabled = false;
    }
  }
}

function lobbyInsets(rect) {
  if (rect.height > 550 || rect.width <= rect.height) return { top: 0, bottom: 0 };
  const header = element("lobby").querySelector(".lobby-header").getBoundingClientRect();
  const footer = element("lobby").querySelector(".lobby-actions").getBoundingClientRect();
  return { top: Math.max(0, header.bottom - rect.top) + 12, bottom: Math.max(0, rect.bottom - footer.top) + 12 };
}

function positionLobbyUI(layout) {
  const root = element("lobby"), player = root.querySelector(".lobby-player");
  player.hidden = !layout.character?.visible;
  if (layout.character) {
    player.style.left = `${layout.character.x}px`;
    player.style.top = `${layout.character.y - 12}px`;
  }
  root.querySelectorAll("[data-party-slot]").forEach((button, index) => {
    const point = layout.party[index];
    button.hidden = !point?.visible;
    if (point) { button.style.left = `${point.x}px`; button.style.top = `${point.y}px`; }
  });
  root.dataset.sceneLayout = JSON.stringify(layout);
}

async function enterLobby() {
  if (!launch || document.body.dataset.state !== "ready") return;
  const current = launch;
  status("lobby-loading", "CONNECTING…", "", 0);
  try {
    await loadGroup(current.manifest, "lobby_assets", base, current.cache, current.signal,
      progress => { if (current.generation === attempt) status("lobby-loading", "CONNECTING…", "", progress); });
    const { openLobby } = await import("./lobby.js?v=__BUILD__");
    if (current.generation !== attempt) return;
    let renderError = null;
    const view = await openLobby(element("scene"), current.manifest, current.cache, error => {
      renderError = error;
      if (renderer) failed(error, current.generation);
    }, {
      insets: lobbyInsets,
      onLayout: layout => { if (current.generation === attempt) positionLobbyUI(layout); },
      onEmoteFrame: (elapsed, name) => lobbyAudio.updateEmote(elapsed, name),
    });
    if (current.generation !== attempt || renderError) {
      view.dispose();
      if (renderError) throw renderError;
      return;
    }
    renderer = view;
    element("username").textContent = auth.user;
    modePanel.restore(auth.user);
    element("lobby").hidden = false;
    status("lobby-rendering", "CONNECTING…", "", 1);
    const frame = await waitForLobbyFrame(view, element("scene"), current.signal);
    if (current.generation !== attempt || renderError) return;
    element("scene").dataset.firstFrame = JSON.stringify(frame);
    element("startup").hidden = true;
    document.body.dataset.state = "lobby";
    updateLobbyStatus();
    void refreshLobbyParty(true);
    refreshWallet();
    void refreshProfile();
    void refreshMenuOutfit();
    renderer.resize();
    element("lobby-play-tab").focus();
  } catch (error) {
    failed(error, current.generation);
  }
}

let chatSocket = null;
let lobbyEmoteRequest = 0;

function matchSocketUrl() {
  if (params.get("match") === "off") return null;
  const asked = params.get("match");
  if (local && /^wss?:\/\/(127\.0\.0\.1|localhost)(:\d+)?\/?$/.test(asked || "")) return asked;
  if (/^(?:[a-z0-9-]+\.)*retrora\.(?:org|lol)$/i.test(location.hostname)) return `wss://${location.host}/match/`;
  return local ? "wss://retrora.org/match/" : null;
}

function appendChatLine(sender, message) {
  const log = element("winterfest-chat-log");
  if (!log) return;
  const row = document.createElement("div");
  const strong = document.createElement("strong");
  strong.textContent = `${sender}: `;
  row.append(strong, document.createTextNode(message));
  log.append(row);
  while (log.childElementCount > 80) log.firstElementChild.remove();
  log.scrollTop = log.scrollHeight;
}

async function openChat() {
  if (document.body.dataset.state !== "lobby") return;
  const dialog = element("winterfest-chat");
  if (!dialog.open) dialog.showModal();
  element("winterfest-chat-input").focus();
  if (chatSocket && [WebSocket.CONNECTING, WebSocket.OPEN].includes(chatSocket.readyState)) return;
  const url = matchSocketUrl();
  const statusNode = element("winterfest-chat-status");
  if (!url || !readKey("retrora.access")) {
    statusNode.textContent = localPreview ? "Local preview" : "Offline";
    return;
  }
  statusNode.textContent = "Connecting…";
  try {
    const socket = new WebSocket(url);
    chatSocket = socket;
    socket.addEventListener("open", () => {
      if (chatSocket !== socket) return;
      socket.send(JSON.stringify({ t: "chat_join", protocol: 2, token: readKey("retrora.access") || "" }));
    });
    socket.addEventListener("message", event => {
      if (chatSocket !== socket) return;
      try {
        const data = JSON.parse(event.data);
        if (data.t === "welcome") statusNode.textContent = "Connected";
        else if (data.t === "line") appendChatLine(data.user || "Player", data.text || "");
        else if (data.t === "error") statusNode.textContent = data.reason || "Unavailable";
      } catch {}
    });
    socket.addEventListener("close", () => {
      if (chatSocket === socket) { chatSocket = null; statusNode.textContent = "Offline"; }
    });
  } catch {
    statusNode.textContent = "Unavailable";
  }
}

async function playLobbyEmote(name) {
  if (document.body.dataset.state !== "lobby" || !renderer) return false;
  const request = ++lobbyEmoteRequest;
  const current = renderer;
  const status = element("lobby-emote-status");
  status.hidden = name === "stop";
  status.textContent = name === "stop" ? "" : "Loading emote…";
  lobbyAudio.setLevels(0, readMatchSettings().effects ?? 0.5);
  try {
    await current.playEmote(name, launch?.signal);
  } catch (error) {
    if (current === renderer && request === lobbyEmoteRequest) {
      status.textContent = error.message || "The emote could not play.";
      status.hidden = false;
    }
    return false;
  }
  if (current !== renderer || request !== lobbyEmoteRequest) return false;
  status.hidden = true;
  const pose = { stop: 0, dance: 12, pony: 38, hoppindih: 172 }[name];
  if (auth && readKey("retrora.access")) {
    void auth.authorized("/api/v1/party", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ action: "emote", pose }),
    }).catch(() => {});
  }
  return true;
}

async function refreshMenuOutfit() {
  const account = auth;
  if (!launch?.authenticated || !account) return;
  try {
    const { loadout } = lockerData(await account.authorized("/api/v1/cosmetics/locker?build=28.01"));
    if (account !== auth) return;
    const outfit = loadout.outfit.split(":")[1];
    const portrait = element("menu-outfit");
    const fallback = "../cosmetics/CID_001_Athena_Commando_F_Default.png";
    portrait.onerror = () => { portrait.onerror = null; portrait.src = fallback; };
    portrait.src = outfit ? `../cosmetics/${encodeURIComponent(outfit)}.png` : fallback;
  } catch {}
}

async function refreshProfile() {
  const levelText = element("lobby-level-value");
  const levelBox = element("lobby-level");
  const currentAuth = auth;
  if (!currentAuth || !readKey("retrora.access")) return null;
  try {
    const profile = await currentAuth.authorized("/api/v1/game/chapter5/progression");
    if (currentAuth !== auth || !Number.isSafeInteger(profile?.level) || profile.level < 1) return null;
    levelText.textContent = String(profile.level);
    levelBox.setAttribute("aria-label", `Chapter 5 level ${profile.level}`);
    return profile;
  } catch {
    return null;
  }
}

async function loadCareer() {
  const career = element("winterfest-career");
  const status = element("winterfest-career-status");
  const progress = element("winterfest-career-progress");
  const retry = element("career-retry");
  const request = ++careerRequest;
  const currentAuth = auth;
  progress.hidden = true;
  retry.hidden = true;
  if (!launch?.authenticated) {
    status.textContent = "Sign in to view your saved progression.";
    return;
  }
  status.textContent = "Loading your progression…";
  const profile = await refreshProfile();
  if (career.hidden || request !== careerRequest || currentAuth !== auth) return;
  if (!profile) {
    status.textContent = "Your progression could not be loaded.";
    retry.hidden = false;
    return;
  }
  for (const [id, value] of [["career-level", profile.level], ["career-xp", profile.xp], ["career-next-xp", profile.xp_to_next_level], ["career-matches", profile.completed_matches], ["career-victories", profile.victories]]) {
    element(id).textContent = Number.isSafeInteger(value) && value >= 0 ? value.toLocaleString() : "-";
  }
  const { victories, completed_matches: matches } = profile;
  element("career-win-rate").textContent = Number.isSafeInteger(matches) && matches > 0 && Number.isSafeInteger(victories) && victories >= 0 && victories <= matches ? `${(victories / matches * 100).toFixed(1)}%` : "-";
  status.textContent = "";
  progress.hidden = false;
}

const resetCareerReplays = bindCareerReplays(() => auth?.user, readChapterReplays);

function closeCareer(restoreFocus = true) {
  const career = element("winterfest-career");
  if (career.hidden) return;
  ++careerRequest;
  career.hidden = true;
  delete document.body.dataset.page;
  resetCareerReplays();
  const tab = element("career-open");
  tab.classList.remove("selected");
  tab.removeAttribute("aria-current");
  const playTab = element("lobby-play-tab");
  playTab.classList.add("selected");
  playTab.setAttribute("aria-current", "page");
  if (restoreFocus) playTab.focus();
}

element("career-open").addEventListener("click", () => {
  const career = element("winterfest-career");
  if (document.body.dataset.state !== "lobby" || element("lobby").inert || !career.hidden) return;
  dispatchEvent(new CustomEvent("winterfest-page", { detail: "career" }));
  for (const tab of document.querySelectorAll(".lobby-navigation .lobby-tab")) {
    const selected = tab.id === "career-open";
    tab.classList.toggle("selected", selected);
    if (selected) tab.setAttribute("aria-current", "page"); else tab.removeAttribute("aria-current");
  }
  document.body.dataset.page = "career";
  career.hidden = false;
  void loadCareer();
});
element("career-retry").addEventListener("click", () => void loadCareer());
element("career-back").addEventListener("click", () => closeCareer());
element("lobby-play-tab").addEventListener("click", () => closeCareer(false));
addEventListener("winterfest-page", event => { if (event.detail !== "career") closeCareer(false); });
async function loadStandings() {
  const dialog = element("winterfest-compete");
  const list = element("compete-standings");
  const status = element("compete-status");
  const request = ++competeRequest;
  const currentAuth = auth;
  list.replaceChildren();
  if (!launch?.authenticated) {
    status.textContent = "Sign in to view the standings.";
    return;
  }
  status.textContent = "Loading standings…";
  try {
    const zeroBuild = element("compete-mode").value === "true";
    const entries = await currentAuth.authorized(`/api/v1/game/chapter5/standings?zero_build=${zeroBuild}`);
    if (!dialog.open || request !== competeRequest || auth !== currentAuth) return;
    if (!Array.isArray(entries)) throw new Error("Invalid standings");
    for (const entry of entries) {
      if (typeof entry.username !== "string" || !Number.isSafeInteger(entry.points)) continue;
      const row = document.createElement("li");
      row.textContent = `${entry.username} · ${entry.points.toLocaleString()} points`;
      list.append(row);
    }
    status.textContent = list.childElementCount ? "" : "No completed matches in this queue yet.";
  } catch {
    if (dialog.open && request === competeRequest && auth === currentAuth) status.textContent = "The standings could not be loaded. Reopen Compete to retry.";
  }
}

element("compete-open").addEventListener("click", () => {
  if (document.body.dataset.state !== "lobby") return;
  element("compete-mode").value = String(modePanel.state.zeroBuild);
  element("winterfest-compete").showModal();
  void loadStandings();
});
element("compete-mode").addEventListener("change", () => void loadStandings());
let bpRequest = 0;
async function loadBattlePass(claimTier = null) {
  const dialog = element("winterfest-battlepass");
  const summary = element("winterfest-bp-summary");
  const list = element("winterfest-bp-list");
  const statusNode = element("winterfest-bp-status");
  const retry = element("winterfest-bp-retry");
  const request = ++bpRequest;
  const currentAuth = auth;
  retry.hidden = true;
  if (claimTier === null) list.replaceChildren();
  if (!launch?.authenticated) {
    summary.hidden = true;
    statusNode.textContent = "Sign in to view and claim Underground Battle Pass rewards.";
    return;
  }
  statusNode.textContent = claimTier === null ? "Loading Underground Battle Pass…" : "Claiming reward…";
  try {
    const path = claimTier === null ? "/api/v1/game/chapter5/battlepass" : `/api/v1/game/chapter5/battlepass/claim/${claimTier}`;
    const bp = await currentAuth.authorized(path, claimTier === null ? {} : { method: "POST" });
    if (!dialog.open || request !== bpRequest || auth !== currentAuth) return;
    if (!bp || !Array.isArray(bp.tiers)) throw new Error("Battle Pass unavailable.");
    element("bp-level").textContent = `Level ${Number(bp.level || 1).toLocaleString()}`;
    element("bp-stars").textContent = `${Number(bp.battle_stars || 0).toLocaleString()} Battle Stars`;
    summary.hidden = false;
    list.replaceChildren();
    for (const tier of bp.tiers) {
      const row = document.createElement("li");
      const label = document.createElement("span");
      label.textContent = `Page ${tier.page} · Lv.${tier.required_level} · ${tier.title}`;
      const action = document.createElement("button");
      action.type = "button";
      action.textContent = tier.status === "claimed" ? "Claimed" : tier.status === "available" ? `Claim (${tier.cost_stars} ★)` : `Locked (Lv.${tier.required_level})`;
      action.disabled = tier.status !== "available";
      action.addEventListener("click", () => void loadBattlePass(tier.tier));
      row.append(label, action);
      list.append(row);
    }
    if (claimTier !== null) {
      void refreshWallet();
      void refreshProfile();
      statusNode.textContent = "Reward claimed! V-Bucks and cosmetics are immediately available in your Wallet and Locker.";
    } else {
      statusNode.textContent = "Earn 5 Battle Stars per Chapter 5 level to unlock Underground rewards.";
    }
  } catch (error) {
    if (!dialog.open || request !== bpRequest || auth !== currentAuth) return;
    statusNode.textContent = error.message || "Could not load the Battle Pass.";
    retry.hidden = false;
  }
}
element("battlepass-open")?.addEventListener("click", () => {
  if (document.body.dataset.state !== "lobby") return;
  element("winterfest-battlepass").showModal();
  void loadBattlePass();
});
element("winterfest-bp-retry")?.addEventListener("click", () => void loadBattlePass());
element("continue").addEventListener("click", enterLobby);
const lobbyMenu = element("winterfest-menu");
const lobbyEmotes = element("lobby-emotes");
const menuButton = element("lobby-menu-open");

function canOpenLobbyOverlay() {
  return document.body.dataset.state === "lobby" && !element("lobby").inert && !document.querySelector("dialog[open]");
}

function openLobbyEmotes() {
  if (!canOpenLobbyOverlay() || document.body.dataset.page) return;
  element("lobby-emote-status").hidden = true;
  lobbyEmotes.showModal();
}

element("lobby-friends-open").addEventListener("click", () => { if (canOpenLobbyOverlay()) void social.open(); });
menuButton.addEventListener("click", () => { if (canOpenLobbyOverlay()) lobbyMenu.showModal(); });
element("lobby-settings-open").addEventListener("click", () => lobbyMenu.close());
element("lobby-chat-open").addEventListener("click", () => { lobbyMenu.close(); void openChat(); });
for (const id of ["winterfest-chat", "winterfest-settings"]) {
  element(id).addEventListener("close", () => { if (canOpenLobbyOverlay()) menuButton.focus(); });
}
element("lobby-emote").addEventListener("click", openLobbyEmotes);
for (const button of lobbyEmotes.querySelectorAll("[data-lobby-emote]")) {
  button.addEventListener("click", async () => {
    if (await playLobbyEmote(button.dataset.lobbyEmote)) lobbyEmotes.close();
  });
}
lobbyEmotes.addEventListener("close", () => { if (canOpenLobbyOverlay()) element("lobby-emote").focus(); });
element("winterfest-chat-form")?.addEventListener("submit", event => {
  event.preventDefault();
  const input = element("winterfest-chat-input");
  const text = input.value.trim();
  if (!text) return;
  input.value = "";
  if (text === "/clear") { element("winterfest-chat-log").replaceChildren(); return; }
  const emote = { "/dance": "dance", "/ridethepony": "pony", "/hoppindih": "hoppindih" }[text];
  if (typeof emote === "string") {
    void playLobbyEmote(emote).then(playing => {
      if (!playing) appendChatLine("System", "The emote could not play.");
    });
    return;
  }
  if (text === "/stopdance") { void playLobbyEmote("stop"); return; }
  if (chatSocket?.readyState === WebSocket.OPEN) {
    chatSocket.send(JSON.stringify({ t: "chat_send", text }));
  } else {
    appendChatLine(auth?.user || "You", text);
  }
});
function playWinterfest(mode, party = null) {
  const hosted = /^(?:www\.)?retrora\.(?:lol|org)$/i.test(location.hostname);
  const target = new URL(hosted ? "/play/" : "../index.html", hosted ? location.origin : location.href);
  target.searchParams.set("release", "28.01");
  target.searchParams.set("play", "1");
  target.searchParams.set("mode", mode.size);
  target.searchParams.set("fill", mode.fill ? "1" : "0");
  if (mode.zeroBuild) target.searchParams.set("zb", "1");
  if (mode.ranked) target.searchParams.set("ranked", "1");
  if (mode.creativePractice) target.searchParams.set("experience", "creative");
  if (mode.buildfight) target.searchParams.set("experience", "buildfight");
  if (party) target.searchParams.set("party", party);
  for (const key of ["auth", "match", "api", "anticheat_test", "bots", "data", "files", "gl", "touch"]) {
    const value = params.get(key);
    if (value != null && value !== "") target.searchParams.set(key, value);
  }
  location.assign(target);
}

function openDiscover() {
  if (!canOpenLobbyOverlay() || document.body.dataset.page || partyQueue) return;
  document.body.dataset.page = "discover";
  const panel = element("discover");
  panel.hidden = false;
  panel.scrollTop = 0;
  element("discover-back").focus();
}

function closeDiscover(restoreFocus = true) {
  const panel = element("discover");
  if (panel.hidden) return;
  panel.hidden = true;
  delete document.body.dataset.page;
  if (restoreFocus) element("discover-open").focus();
}

element("discover-open").addEventListener("click", openDiscover);
element("discover-back").addEventListener("click", () => closeDiscover());
element("lobby-play-tab").addEventListener("click", () => { closeDiscover(false); void refreshMenuOutfit(); });
element("locker-back").addEventListener("click", () => void refreshMenuOutfit());
addEventListener("winterfest-page", () => closeDiscover(false));
element("lobby").addEventListener("wheel", event => {
  if (event.deltaY > 24 && !event.ctrlKey && !event.target.closest(".lobby-header")) openDiscover();
}, { passive: true });
let discoverTouchStart = null;
element("lobby").addEventListener("touchstart", event => {
  discoverTouchStart = event.target.id === "scene" && event.touches.length === 1 ? event.touches[0].clientY : null;
}, { passive: true });
element("lobby").addEventListener("touchend", event => {
  if (discoverTouchStart !== null && event.changedTouches.length === 1
      && discoverTouchStart - event.changedTouches[0].clientY > 56) openDiscover();
  discoverTouchStart = null;
}, { passive: true });
element("lobby").addEventListener("touchcancel", () => { discoverTouchStart = null; });
for (const button of element("discover").querySelectorAll("[data-experience]")) {
  button.addEventListener("click", () => {
    const experience = button.dataset.experience;
    if (experience === "creative") {
      playWinterfest({ size: "solo", fill: false, creativePractice: true });
      return;
    }
    if (experience === "buildfight") {
      playWinterfest({ size: "solo", fill: false, buildfight: true });
      return;
    }
    modePanel.selectExperience(experience === "zero" || experience === "ranked-zero", experience.startsWith("ranked"));
    closeDiscover();
  });
}

async function refreshLobbyParty(resetReady = false) {
  if (!launch?.authenticated || document.body.dataset.state !== "lobby" || partyQueue || lobbyPartyRequest) return;
  const account = auth;
  const request = (async () => {
    try {
      const { party } = await account.authorized("/api/v1/party");
      if (account !== auth || partyQueue || document.body.dataset.state !== "lobby") return;
      renderPartySlots(party);
      const member = party?.members.find(member => member.name.toLowerCase() === account.user.toLowerCase());
      if (resetReady && member?.ready) await account.authorized("/api/v1/party", partyUpdate({ action: "ready", ready: false, party_id: party.id }));
    } catch {}
  })();
  lobbyPartyRequest = request;
  await request;
  if (lobbyPartyRequest === request) lobbyPartyRequest = null;
}

function partyUpdate(payload) {
  return { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload) };
}

const playButton = document.querySelector(".lobby-play");
async function queueWinterfest() {
  if (document.body.dataset.state !== "lobby") return;
  if (partyQueue) {
    partyQueue.cancelled = true;
    playButton.disabled = true;
    return;
  }
  const { size, fill, zeroBuild, ranked } = modePanel.state;
  const mode = { size, fill, zeroBuild, ranked };
  if (!launch?.authenticated) {
    if (ranked) {
      element("lobby-readiness").textContent = "Sign in to play Ranked Solo.";
      return;
    }
    playWinterfest(mode);
    return;
  }
  const account = auth;
  const queue = { cancelled: false, party: null, entered: false };
  const readiness = element("lobby-readiness");
  partyQueue = queue;
  playButton.textContent = "Cancel";
  element("lobby-mode").disabled = true;
  readiness.textContent = "Checking party…";
  const current = () => !queue.cancelled && account === auth && document.body.dataset.state === "lobby";
  const request = async (payload = null) => (await account.authorized("/api/v1/party", payload ? partyUpdate(payload) : {})).party;
  let statusText = "Not Ready";
  try {
    await lobbyPartyRequest;
    let party = await request();
    if (!current()) return;
    if (!party || party.members.length <= 1) {
      queue.entered = true;
      playWinterfest(mode);
      return;
    }
    if (ranked) throw new Error("Leave your party before joining Ranked Solo.");
    if (readMatchSettings().offline === true) throw new Error("Turn off Offline Mode to play with your party.");
    const partyId = party.id;
    const member = party.members.find(member => member.name.toLowerCase() === account.user.toLowerCase());
    const leader = member?.account_id === party.owner_id;
    const deadline = Date.now() + 90000;
    if (leader) {
      if (party.build !== "28.01" || party.mode !== size || party.fill !== fill || party.zero_build !== zeroBuild) {
        party = await request({ action: "settings", mode: size, fill, build: "28.01", zero_build: zeroBuild });
      }
    } else {
      while (current() && party?.id === partyId && party.build !== "28.01" && Date.now() < deadline) {
        readiness.textContent = "Waiting for the party leader…";
        await new Promise(resolve => setTimeout(resolve, 1200));
        if (current()) party = await request();
      }
    }
    if (!current()) return;
    if (party?.id !== partyId) throw new Error("Your party changed. Ready up again.");
    if (party.build !== "28.01") throw new Error("The party leader has not selected Chapter 5.");
    queue.party = partyId;
    party = await request({ action: "ready", ready: true, party_id: queue.party });
    while (current() && party?.id === queue.party && party.build === "28.01" && Date.now() < deadline) {
      const self = party.members.find(member => member.name.toLowerCase() === account.user.toLowerCase());
      if (!self?.ready) throw new Error("The party playlist changed. Ready up again.");
      if (party.members.every(member => member.ready)) {
        queue.entered = true;
        playWinterfest({ size: party.mode, fill: party.fill, zeroBuild: party.zero_build }, party.id);
        return;
      }
      readiness.textContent = "Waiting for party members…";
      await new Promise(resolve => setTimeout(resolve, 1200));
      if (current()) party = await request();
    }
    if (current()) throw new Error(party?.id !== queue.party || party?.build !== "28.01" ? "Your party changed. Ready up again." : "Party ready-up timed out. Try again.");
  } catch (error) {
    if (current()) statusText = error.message || "Party matchmaking could not start.";
  } finally {
    if (queue.party && !queue.entered && account === auth) {
      try { await request({ action: "ready", ready: false, party_id: queue.party }); } catch {}
    }
    if (!queue.entered && partyQueue === queue) {
      partyQueue = null;
      playButton.textContent = "Play";
      playButton.disabled = false;
      element("lobby-mode").disabled = false;
      if (account === auth) readiness.textContent = statusText;
    }
  }
}

playButton.addEventListener("click", () => void queueWinterfest());
setInterval(() => void refreshLobbyParty(), 15000);
element("retry").addEventListener("click", boot);
let giftRequest = 0;

async function loadWinterfestGifts(day = null) {
  const dialog = element("winterfest-gifts");
  const list = element("winterfest-gifts-list");
  const questsSection = element("winterfest-quests-section");
  const questsList = element("winterfest-quests-list");
  const status = element("winterfest-gifts-status");
  const retry = element("winterfest-gifts-retry");
  const account = auth;
  const generation = ++giftRequest;
  const current = () => dialog.open && generation === giftRequest && auth === account;
  retry.hidden = true;
  list.replaceChildren();
  if (questsList) questsList.replaceChildren();
  if (questsSection) questsSection.hidden = true;
  status.textContent = day === null ? "Loading Winterfest quests & gifts…" : "Claiming gift…";
  try {
    const url = "/api/v1/game/winterfest/gifts" + (day === null ? "" : "/" + day);
    const [result, profile] = await Promise.all([
      account.authorized(url, { method: day === null ? "GET" : "POST" }),
      account.authorized("/api/v1/game/profile").catch(() => null),
    ]);
    if (!current()) return;
    if (Array.isArray(profile?.challenges) && profile.challenges.length && questsList && questsSection) {
      for (const quest of profile.challenges.slice(0, 6)) {
        if (!quest || typeof quest.title !== "string") continue;
        const item = document.createElement("li");
        const title = document.createElement("span");
        title.textContent = quest.title;
        const progress = document.createElement("strong");
        progress.textContent = `${quest.progress ?? 0} / ${quest.target ?? 1}`;
        item.append(title, progress);
        questsList.append(item);
      }
      questsSection.hidden = !questsList.childElementCount;
    }
    if (!Array.isArray(result?.gifts) || result.gifts.length !== 14 || result.gifts.some((gift, index) =>
      gift?.day !== index + 1 || !["available", "claimed", "locked"].includes(gift.status))) {
      throw new Error("The gift list could not be read.");
    }
    for (const gift of result.gifts) {
      const row = document.createElement("li");
      const label = document.createElement("span");
      label.textContent = gift.title ? `Day ${gift.day} · ${gift.title}` : `Day ${gift.day}`;
      const action = document.createElement("button");
      action.type = "button";
      action.textContent = { available: "Claim gift", claimed: "Claimed", locked: "Locked" }[gift.status];
      action.disabled = gift.status !== "available";
      action.setAttribute("aria-label", `${action.textContent}, day ${gift.day}`);
      action.addEventListener("click", () => loadWinterfestGifts(gift.day));
      row.append(label, action);
      list.append(row);
    }
    if (day !== null) void refreshWallet();
    status.textContent = day === null ? "" : `Day ${day} gift claimed! Check your Locker.`;
  } catch (error) {
    if (!current()) return;
    status.textContent = error.message || "Could not load gifts.";
    retry.hidden = false;
  }
}

element("winterfest-gifts-open").addEventListener("click", () => {
  if (document.body.dataset.state !== "lobby") return;
  element("winterfest-gifts").showModal();
  loadWinterfestGifts();
});
element("winterfest-gifts-retry").addEventListener("click", () => loadWinterfestGifts());
element("wallet-retry").addEventListener("click", refreshWallet);
bindMatchSettings(() => document.body.dataset.state === "lobby" && !element("lobby").inert && !partyQueue, updateLobbyStatus);
element("wallet").addEventListener("click", openStore);
element("store-back").addEventListener("click", closeStore);
element("store-retry").addEventListener("click", openStore);
element("vbucks-offers").addEventListener("click", event => {
  const button = event.target.closest("button[data-amount]");
  if (button && element("vbucks-offers").contains(button)) purchasePack(Number(button.dataset.amount), button);
});
addEventListener("keydown", event => {
  if (!element("mode-selection").hidden) {
    if (event.key === "Escape") {
      event.preventDefault();
      if (!event.repeat) modePanel.close();
    } else if (event.key === "Tab") {
      const controls = [...element("mode-selection").querySelectorAll("button:not(:disabled):not([tabindex='-1'])")];
      const first = controls[0], last = controls.at(-1);
      if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
    }
    return;
  }
  if (event.key === "Tab" && !element("vbucks-store").hidden) {
    if (purchaseBusy) { event.preventDefault(); return; }
    const controls = [...element("vbucks-store").querySelectorAll("button:not(:disabled)")].filter(button => !button.hidden && button.getClientRects().length);
    const first = controls[0], last = controls.at(-1);
    if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
    else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
  }
  if (event.defaultPrevented) return;
  if (lobbyEmotes.open) {
    const direction = { ArrowUp: "dance", ArrowRight: "pony", ArrowDown: "stop", ArrowLeft: "hoppindih" }[event.code];
    if (direction) {
      event.preventDefault();
      lobbyEmotes.querySelector(`[data-lobby-emote="${direction}"]`).focus();
    } else if (event.code === "KeyB") {
      event.preventDefault();
      if (!event.repeat) lobbyEmotes.close();
    }
    return;
  }
  if (event.code === "KeyB" && !event.repeat && !event.ctrlKey && !event.metaKey && !event.altKey
      && !event.target.closest("input, textarea, select, [contenteditable=true]") && canOpenLobbyOverlay() && !document.body.dataset.page) {
    event.preventDefault();
    openLobbyEmotes();
    return;
  }
  if (event.key === "Escape" && element("purchase-receipt").hidden) {
    if (document.querySelector("dialog[open]")) return;
    event.preventDefault();
    if (event.repeat) return;
    if (!element("vbucks-store").hidden) closeStore();
    else if (!element("item-shop").hidden) itemShop.close();
    else if (!element("locker").hidden) locker.back();
    else if (!element("winterfest-career").hidden) closeCareer();
    else if (!element("discover").hidden) closeDiscover();
    else if (!element("lobby").hidden) menuButton.click();
    else element("home").click();
  }
});
element("exit").addEventListener("click", () => {
  if (localPreview) boot();
  else location.assign(accountHome());
});
addEventListener("pagehide", () => {
  if (chatSocket) { try { chatSocket.close(); } catch {} chatSocket = null; }
  social.close(false);
  itemShop.close(false);
  locker.close(false);
  closeCareer(false);
  attempt++;
  controller?.abort();
  renderer?.dispose();
  interfaceFonts?.dispose();
  interfaceFonts = null;
  for (const url of storeArtUrls.values()) URL.revokeObjectURL(url);
  storeArtUrls.clear();
  if (artUrl) URL.revokeObjectURL(artUrl);
  artUrl = null;
  if (wordmarkUrl) URL.revokeObjectURL(wordmarkUrl);
  wordmarkUrl = null;
  if (walletIconUrl) URL.revokeObjectURL(walletIconUrl);
  walletIconUrl = null;
});
addEventListener("pageshow", event => { if (event.persisted) boot(); });
addEventListener("storage", event => {
  if (event.key === null || ["retrora.access", "retrora.refresh", "retrora.user"].includes(event.key)) boot();
});
new MenuControls(input => {
  element("continue").textContent = input === "touch" ? "Touch to Start" : input === "mouse" ? "Click to Start" : "Press to Start";
});
boot();
