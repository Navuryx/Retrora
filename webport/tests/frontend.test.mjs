import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { createContext, runInContext } from "node:vm";
import { spawnSync } from "node:child_process";
import { ART, loadArt } from "../frontend.js";
import { friendNotification } from "../frontend.js";
import { TeamVoice, connectedGamepad, MenuPad, BotPolicyGpu } from "../frontend.js";
import { onlineMatchUrl } from "../frontend.js";
import { weaponAmmoHud, visibleEliminations } from "../frontend.js";
import { seasonDailyChallenges } from "../frontend.js";
import { worldBundleManifest } from "../frontend.js";
import { defaultGraphicsQuality } from "../frontend.js";
import { lowMemory, renderBudget } from "../frontend.js";
import { shopRotationLabels } from "../frontend.js";
import { anticheatTestEnabled, projectAnticheatTestEsp } from "../frontend.js";
import { ChapterReplay, readChapterReplays } from "../frontend.js";

const qaFixturesAvailable = (...paths) => paths.every(path => existsSync(new URL(`../../qa/${path}`, import.meta.url)));

test("Chapter 5 records completed match routes without exposing another account's replays", () => {
  const entries = new Map();
  const storage = { getItem: key => entries.get(key), setItem: (key, value) => entries.set(key, value) };
  const map = { xTop: 100, yLeft: -100, size: 200 };
  const capture = new ChapterReplay("PlayerOne", "Battle Royale · Solo");
  capture.sample(1000, { pos: [100, -100], health: 100, shield: 50 }, map);
  capture.sample(1800, { pos: [80, -80], health: 100, shield: 50 }, map);
  capture.sample(3000, { pos: [0, 0], health: 75, shield: 25 }, map);
  assert.equal(capture.finish({ lost: "Disconnected" }, storage), false);
  assert.equal(capture.finish({ won: false, place: 4, kills: 2 }, storage), true);
  assert.deepEqual(readChapterReplays("playerone", storage)[0].frames, [[0, 0, 0, 100, 50], [2, 500, 500, 75, 25]]);
  assert.deepEqual(readChapterReplays("PlayerTwo", storage), []);
  entries.set("retrora.chapter5.replays.playerone", "{garbled");
  assert.deepEqual(readChapterReplays("PlayerOne", storage), []);
});

test("anticheat QA helpers gate ESP projection and the anticheat_test query", () => {
  assert.equal(anticheatTestEnabled(new URLSearchParams("")), false);
  assert.equal(anticheatTestEnabled(new URLSearchParams("anticheat_test=1")), true);
  assert.equal(anticheatTestEnabled(new URLSearchParams("anticheat_test=off")), false);
  const ahead = projectAnticheatTestEsp({ pos: [0, 0, 100], yaw: 0, pitch: 0 }, [2000, 0, 100], 800, 600);
  assert.ok(ahead && ahead.distance > 1900);
  assert.ok(ahead.x > 350 && ahead.x < 450);
  assert.equal(projectAnticheatTestEsp({ pos: [0, 0, 100], yaw: 0, pitch: 0 }, [-2000, 0, 100], 800, 600), null);
});

test("shop reset labels follow the UTC daily and weekly rotation boundaries", () => {
  assert.deepEqual(shopRotationLabels(Date.UTC(1970, 0, 1)), { daily: "24:00:00", weekly: "7 Days" });
  assert.deepEqual(shopRotationLabels(Date.UTC(1970, 0, 7, 23, 59, 59)), { daily: "00:00:01", weekly: "1 Day" });
  assert.deepEqual(shopRotationLabels(Date.UTC(1970, 0, 8)), { daily: "24:00:00", weekly: "7 Days" });
});

test("graphics defaults use available device limits without overriding a saved quality", () => {
  assert.equal(defaultGraphicsQuality(true, { deviceMemory: 16, hardwareConcurrency: 16 }), "low");
  assert.equal(defaultGraphicsQuality(false, { deviceMemory: 4, hardwareConcurrency: 8 }), "low");
  assert.equal(defaultGraphicsQuality(false, { deviceMemory: 8, hardwareConcurrency: 2 }), "low");
  assert.equal(defaultGraphicsQuality(false, { deviceMemory: 8, hardwareConcurrency: 8 }), "low");
  assert.equal(defaultGraphicsQuality(false, { deviceMemory: 16, hardwareConcurrency: 8 }), "medium");
  assert.equal(defaultGraphicsQuality(false, {}), "medium");
  assert.equal(defaultGraphicsQuality(false, { deviceMemory: "2", hardwareConcurrency: -1 }), "medium");
  const saved = {};
  const context = createContext({ touch: false, fe: { defaultGraphicsQuality: () => "low" }, localStorage: { getItem: key => key === "test.settings" ? JSON.stringify(saved) : null }, SETTINGS_KEY: "test.settings", selectedRelease: { build: "1.8.1" }, standalone: false });
  runInContext(functionSource("loadSettings"), context);
  assert.equal(context.loadSettings().quality, "low");
  saved.quality = "high";
  assert.equal(context.loadSettings().quality, "high");
  saved.quality = "invalid";
  assert.equal(context.loadSettings().quality, "low");
});

test("startup manifests reject foreign releases, arbitrary URLs and oversized payloads", () => {
  const manifest = { release: "1.8.1", format: 1, file: "world-1.8.1.bin", sha256: "a".repeat(64), bytes: 1024, packages: 12, textures: 6 };
  assert.deepEqual(worldBundleManifest(manifest), { file: manifest.file, sha256: manifest.sha256, bytes: 1024, packages: 12, textures: 6 });
  for (const changed of [{ release: "28.01" }, { file: "https://example.com/assets" }, { bytes: 0 }, { bytes: 2 ** 30 }, { packages: 0 }, { textures: 5000 }, { sha256: "invalid" }]) {
    assert.throws(() => worldBundleManifest({ ...manifest, ...changed }));
  }
});

test("daily challenges reject malformed, duplicate and foreign-season profile rows", () => {
  const quest = { id: "daily-outlive", title: "Outlive Opponents", progress: 75, target: 200, reward_xp: 500 };
  const profile = { available: true, season: 1, challenges: [quest] };
  assert.deepEqual(seasonDailyChallenges(profile), [{ id: quest.id, title: quest.title, progress: 75, target: 200, rewardXp: 500 }]);
  assert.deepEqual(seasonDailyChallenges({ ...profile, challenges: [] }), []);
  assert.equal(seasonDailyChallenges({ ...profile, season: 2 }), null);
  assert.equal(seasonDailyChallenges({ ...profile, available: false }), null);
  assert.equal(seasonDailyChallenges({ ...profile, challenges: null }), null);
  assert.equal(seasonDailyChallenges({ ...profile, challenges: [quest, quest] }), null);
  for (const invalid of [{ progress: -1 }, { progress: 201 }, { progress: "1" }, { target: 0 }, { target: Infinity }, { title: "" }, { reward_xp: 999 }, { id: "" }]) {
    assert.equal(seasonDailyChallenges({ ...profile, challenges: [{ ...quest, ...invalid }] }), null);
  }
});

test("elimination notices expire independently and preserve safe styled names", () => {
  const event = { id: 1, at: 4, parts: [{ text: "<img onerror=alert(1)>", role: "local-killer" }, { text: " eliminated ", role: "default" }, { text: "Opponent", role: "victim" }] };
  assert.deepEqual(visibleEliminations({ feed_time: 5, feed_events: [event] })[0].parts, event.parts);
  assert.equal(visibleEliminations({ feed_time: 14, feed_events: [event] }).length, 0);
  const events = [event, { ...event, id: 2, at: 10 }];
  assert.deepEqual(visibleEliminations({ feed_time: 14, feed_events: events }).map(item => item.id), [2]);
  assert.equal(visibleEliminations({ feed_time: 3, feed_events: events }).length, 0);
});

test("backpack capacity excludes the pickaxe and counts occupied item slots", () => {
  const nodes = new Map();
  const get = id => {
    if (!nodes.has(id)) nodes.set(id, { textContent: "", attributes: {}, setAttribute(key, value) { this.attributes[key] = value; } });
    return nodes.get(id);
  };
  const context = createContext({ $: get });
  runInContext(functionSource("renderBackpack"), context);
  context.renderBackpack({ slots: [{ name: "Pickaxe" }, { name: "Assault Rifle" }, { name: "Med Kit" }, {}, {}, {}] });
  assert.equal(get("backpack-count").textContent, "2 | 5");
  context.renderBackpack({ slots: [{ name: "Pickaxe" }, { name: "Med Kit", quantity: 3 }, { name: "Rifle" }, { name: "Pistol" }, { name: "Shotgun" }, { name: "Bandages", quantity: 5 }], materials: [999, 999, 999], ammo: 999 });
  assert.equal(get("backpack-count").textContent, "5 | 5");
  context.renderBackpack({ slots: [{ name: "Pickaxe" }, {}, { name: "Rifle" }, {}, {}, { name: "Bandages", quantity: 4 }] });
  assert.equal(get("backpack-count").textContent, "2 | 5");
  context.renderBackpack({ slots: [{ name: "Pickaxe" }, {}, {}, {}, {}, {}] });
  assert.equal(get("backpack-count").textContent, "0 | 5");
  assert.equal(get("inventory-shortcut").attributes["aria-label"], "Inventory, 0 of 5 slots occupied");
});

test("ammo readout follows the held gun and clears for pickaxe, healing, building and flight", () => {
  const gun = { phase: "ground", slot: 1, magazine: 30, loaded: 23, reserve: 20, slots: [null, {}] };
  assert.deepEqual(weaponAmmoHud(gun), { visible: true, rounds: true, text: "23 | 20" });
  assert.equal(weaponAmmoHud({ ...gun, loaded: 0, reserve: 0 }).text, "0 | 0");
  assert.deepEqual(weaponAmmoHud({ ...gun, reloading: true }), { visible: true, rounds: false, text: "Reloading" });
  for (const changed of [{ slot: 0 }, { magazine: 0 }, { slots: [null, { healing: true }] }, { building: {} }, { editing: true }, { phase: "bus" }, { phase: "skydive" }, { phase: "glide" }]) {
    assert.deepEqual(weaponAmmoHud({ ...gun, ...changed }), { visible: false, rounds: false, text: "" });
  }
  assert.equal(weaponAmmoHud({ ...gun, phase: "warmup" }).visible, true);
});
import { accountHome, canUseMatchTools, danceAudioVariant, audioFilesBase, Auth, chatCommand, chatSuggestions, SEASON_XP_THRESHOLDS, cosmeticMedia, friendsRequest, partyRequest, GameAudio, keepTypingFromTheGame, numericOption, mapMarker, pakFilesBase, restorePlayAccount, selectedWebRelease, terrainDataUrls, webportSettingsKey } from "../frontend.js";

test("controller discovery tolerates blocked APIs and prefers standard mappings", () => {
  assert.equal(connectedGamepad({ getGamepads() { throw new Error("Permission denied"); } }), null);
  assert.equal(connectedGamepad({}), null);
  const standard = { connected: true, mapping: "standard" };
  assert.equal(connectedGamepad({ getGamepads: () => [null, { connected: true }, standard] }), standard);
  const menu = new MenuPad();
  assert.deepEqual(menu.step([1, 0], [], [], 0).move, [1, 0]);
  menu.reset();
  assert.deepEqual(menu.step([1, 0], [], [], 0.1).move, [1, 0]);
});

test("the shoulder buttons page tabs and the face buttons still accept and go back", () => {
  const menu = new MenuPad();
  const none = new Array(16).fill(false);
  const withButton = index => none.map((value, at) => at === index);
  assert.equal(menu.step([0, 0], none, none, 0).tab, 0);
  assert.equal(menu.step([0, 0], none, withButton(5), 0).tab, 1);
  assert.equal(menu.step([0, 0], none, withButton(4), 0).tab, -1);
  const accept = menu.step([0, 0], none, withButton(0), 0);
  assert.equal(accept.accept, true);
  assert.equal(accept.tab, 0);
  const back = menu.step([0, 0], none, withButton(1), 0);
  assert.equal(back.back, true);
});

test("shoulder paging walks the 1.8.1 tabs and the Ch5S1 navigation", () => {
  const make = (selector, className, at, count) => {
    const tabs = Array.from({ length: count }, (_, index) => {
      const classes = new Set(index === at ? [className] : []);
      return { classList: { contains: name => classes.has(name) }, disabled: false, clicked: 0, focused: 0, getClientRects: () => [{}], click() { this.clicked += 1; }, focus() { this.focused += 1; } };
    });
    return { selector, tabs };
  };
  const page = (selector, className, at, dir) => {
    const group = make(selector, className, at, 3);
    const context = createContext({ document: { querySelectorAll: asked => asked === selector ? group.tabs : [] } });
    runInContext(functionSource("pageTab"), context);
    return { moved: context.pageTab(dir), tabs: group.tabs };
  };
  const forward = page("#lobby .tabs .tab", "on", 0, 1);
  assert.equal(forward.moved, true);
  assert.equal(forward.tabs[1].clicked, 1);
  assert.equal(forward.tabs[1].focused, 1);
  const back = page("#lobby .tabs .tab", "on", 1, -1);
  assert.equal(back.moved, true);
  assert.equal(back.tabs[0].clicked, 1);
  const winter = page(".lobby-navigation .lobby-tab", "selected", 1, 1);
  assert.equal(winter.moved, true);
  assert.equal(winter.tabs[2].clicked, 1);
  const edge = page(".lobby-navigation .lobby-tab", "selected", 2, 1);
  assert.equal(edge.moved, false);
  assert.equal(edge.tabs[2].clicked, 0);
});

test("a 4 GB machine halves the minimap and the 3D pixel budget", () => {
  assert.equal(lowMemory({ deviceMemory: 4, hardwareConcurrency: 8 }), true);
  assert.equal(lowMemory({ deviceMemory: 8, hardwareConcurrency: 8 }), false);
  assert.equal(lowMemory({ deviceMemory: 16, hardwareConcurrency: 2 }), true);
  assert.equal(lowMemory({ deviceMemory: 16, hardwareConcurrency: 16 }), false);
  assert.deepEqual(renderBudget({ deviceMemory: 4, hardwareConcurrency: 8 }), { minimap: 512, pixels: 1280000, dpr: 1 });
  assert.deepEqual(renderBudget({ deviceMemory: 16, hardwareConcurrency: 16 }), { minimap: 1024, pixels: 2073600, dpr: 1.5 });
});

test("controller focus follows the open overlay instead of the lobby behind it", () => {
  const panels = new Map();
  for (const id of ["purchase-receipt", "store-confirm", "global-chat-panel", "friends-modal", "news-modal", "admin", "menu", "end", "spectator-panel", "stw", "edit-tools", "lobby"]) panels.set(id, { id, hidden: true, classList: { contains: () => panels.get(id).hidden } });
  const context = createContext({ state: { screen: "lobby", input: "pad" }, $: id => panels.get(id) });
  runInContext(functionSource("activeLayer"), context);
  panels.get("friends-modal").hidden = false;
  assert.equal(context.activeLayer().id, "friends-modal");
  panels.get("store-confirm").hidden = false;
  assert.equal(context.activeLayer().id, "store-confirm");
  panels.get("store-confirm").hidden = true;
  panels.get("friends-modal").hidden = true;
  assert.equal(context.activeLayer().id, "lobby");
});

test("leaving voice during microphone permission releases a late capture", async () => {
  const navigatorDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const originalPeerConnection = globalThis.RTCPeerConnection;
  let finishCapture;
  let stopped = 0;
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { mediaDevices: { getUserMedia: () => new Promise(resolve => { finishCapture = resolve; }) } } });
  globalThis.RTCPeerConnection = class {};
  const voice = new TeamVoice();
  try {
    const pending = voice.enable({ url: "ws://localhost/", token: "test", match: "test", player: 1 });
    assert.equal(voice.connecting, true);
    voice.stop();
    finishCapture({ getTracks: () => [{ stop() { stopped++; } }] });
    assert.equal(await pending, false);
    assert.equal(stopped, 1);
    assert.equal(voice.stream, null);
    assert.equal(voice.ready, false);
  } finally {
    voice.stop();
    if (navigatorDescriptor) Object.defineProperty(globalThis, "navigator", navigatorDescriptor);
    else delete globalThis.navigator;
    if (originalPeerConnection === undefined) delete globalThis.RTCPeerConnection;
    else globalThis.RTCPeerConnection = originalPeerConnection;
  }
});

test("a reconnected teammate gets a fresh voice connection and stale signals are discarded", async () => {
  const voice = new TeamVoice();
  const offered = [];
  const closed = [];
  voice.you = 1;
  voice.ready = true;
  voice.addPeer = (id, name) => {
    const peer = { name, pc: { close: () => closed.push(id) } };
    voice.peers.set(id, peer);
    return peer;
  };
  voice.offer = async (id, peer) => offered.push([id, peer.generation]);
  const join = generation => voice.receive({ t: "voice_peers", peers: [{ id: 2, name: "Teammate", generation }] });
  await join(3);
  const first = voice.peers.get(2);
  await join(3);
  assert.equal(voice.peers.get(2), first);
  await join(4);
  const reconnected = voice.peers.get(2);
  assert.notEqual(reconnected, first);
  await voice.receive({ t: "voice_signal", from: 2, generation: 3, payload: { kind: "candidate" } });
  assert.equal(voice.peers.get(2), reconnected);
  assert.deepEqual(closed, [2]);
  assert.deepEqual(offered, [[2, 3], [2, 4]]);
});

test("voice drops late ICE, offers, and answers from a replaced peer connection", async () => {
  const previousPeerConnection = globalThis.RTCPeerConnection;
  let finishOffer;
  let finishAnswer;
  globalThis.RTCPeerConnection = class extends EventTarget {
    signalingState = "stable";
    createOffer() { return new Promise(resolve => { finishOffer = resolve; }); }
    createAnswer() { return new Promise(resolve => { finishAnswer = resolve; }); }
    async setRemoteDescription() {}
    setLocalDescription() { assert.fail("The replaced connection received an SDP description"); }
    close() {}
  };
  const voice = new TeamVoice();
  voice.stream = { getAudioTracks: () => [], getTracks: () => [] };
  const signals = [];
  voice.send = (id, payload) => signals.push([id, payload.candidate]);
  const emitCandidate = (peer, value) => {
    const event = new Event("icecandidate");
    event.candidate = { candidate: value };
    peer.pc.dispatchEvent(event);
  };
  try {
    const oldPeer = voice.peerFor(2, 1, "Teammate");
    const pending = voice.offer(2, oldPeer);
    const currentPeer = voice.peerFor(2, 2, "Teammate");
    emitCandidate(oldPeer, "stale");
    emitCandidate(currentPeer, "current");
    finishOffer({ type: "offer", sdp: "old" });
    await pending;
    voice.you = 1;
    voice.ready = true;
    const answer = voice.receive({ t: "voice_signal", from: 2, generation: 2, payload: { kind: "description", type: "offer", sdp: "incoming" } });
    await Promise.resolve();
    voice.peerFor(2, 3, "Teammate");
    finishAnswer({ type: "answer", sdp: "old" });
    await answer;
    assert.deepEqual(signals, [[2, "current"]]);
  } finally {
    voice.stop();
    if (previousPeerConnection === undefined) delete globalThis.RTCPeerConnection;
    else globalThis.RTCPeerConnection = previousPeerConnection;
  }
});

test("every complete page script passes the JavaScript syntax check", () => {
  const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  const scripts = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)];
  assert.ok(scripts.length > 0);
  for (const [, attributes, source] of scripts) {
    const args = attributes.includes('type="module"') ? ["--input-type=module", "--check"] : ["--check"];
    const result = spawnSync(process.execPath, args, {input: source, encoding: "utf8"});
    assert.equal(result.status, 0, result.stderr);
  }
});

test("slow front end assets do not block mode selection or room streaming", async () => {
  let finishAssets;
  const assets = new Promise(resolve => { finishAssets = resolve; });
  const calls = [];
  const source = { cosmetic_items: () => "[]" };
  const state = {};
  const context = createContext({
    state, engine: { open_paks: async () => source }, files: "/gamefiles/1.8.1/", useCache: true,
    LOCKER_ITEMS: [], streamWorld: true, flyMode: false,
    settings: { quality: "low" }, QUALITY: { low: { budget: 256, radius: 1000 } },
    params: new URLSearchParams(), performance: { now: () => 0 }, URL,
    fe: { loadArt: () => assets, loadFonts: () => assets },
    flushLog() {}, log: text => calls.push(text), summary() {}, bootProgress() {}, setInterval() {},
    message: error => error.message,
  });
  runInContext(functionSource("loadHostedFiles"), context);
  let complete = false;
  const loading = context.loadHostedFiles({ stream: () => calls.push("stream") }).then(() => { complete = true; });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(complete, true);
  assert.ok(calls.includes("stream"));
  assert.equal(state.source, source);
  finishAssets();
  await loading;
  await state.frontendArt;
});

test("startup artwork excludes unused screens and reuses already decoded icons", async () => {
  const previousDocument = globalThis.document;
  const previousImageData = globalThis.ImageData;
  const previousObjectUrl = URL.createObjectURL;
  const classes = new Set();
  const calls = [];
  let active = 0;
  let maximum = 0;
  globalThis.document = { documentElement: { classList: { contains: name => classes.has(name), add: name => classes.add(name) }, style: { setProperty() {} } }, createElement: () => ({ getContext: () => ({ putImageData() {} }), toBlob: done => done(new Blob(["test"])) }) };
  globalThis.ImageData = class {};
  URL.createObjectURL = () => "blob:test-artwork";
  const source = { async package(path) {
    calls.push(path);
    maximum = Math.max(maximum, ++active);
    await new Promise(done => setTimeout(done, 1));
    active--;
    return [new Uint8Array([1]), new Uint8Array(), new Uint8Array()];
  } };
  const engine = { texture_rgba_max() {
    const data = new Uint8Array(12);
    const view = new DataView(data.buffer);
    view.setUint32(0, 1, true);
    view.setUint32(4, 1, true);
    return data;
  } };
  try {
    await loadArt(engine, source, null, ["wordmark", "friends"]);
    assert.deepEqual(calls, [ART.wordmark, ART.friends]);
    assert.ok(!calls.includes(ART.stw) && !calls.includes(ART.loading));
    await loadArt(engine, source, null, ["wordmark", "friends"]);
    assert.equal(calls.length, 2);
    await loadArt(engine, source);
    assert.equal(calls.length, Object.keys(ART).length);
    assert.ok(maximum <= 6);
  } finally {
    globalThis.document = previousDocument;
    globalThis.ImageData = previousImageData;
    URL.createObjectURL = previousObjectUrl;
  }
});

test("the map cannot steal focus from match results but remains available while spectating", () => {
  let open = false;
  let focused = false;
  let typing = false;
  const state = { screen: "match", ended: true, spectating: false, view: { text_input(value) { typing = value; } } };
  const MAP = { xTop: 141114, yLeft: -135613, size: 266240 };
  const context = createContext({ state, MAP, touch: false, $: id => id === "minimap-box" ? { classList: { contains: () => open, toggle: (_, value) => { open = value; } }, setAttribute() {}, removeAttribute() {} } : { focus() { focused = true; }, setAttribute() {}, removeAttribute() {} }, closeInventory() {}, document: {}, lockPointer() {} });
  runInContext(functionSource("setMapOpen"), context);
  runInContext(functionSource("toggleMap"), context);
  context.toggleMap();
  assert.equal(open, false);
  assert.equal(focused, false);
  assert.equal(typing, false);
  state.spectating = true;
  context.toggleMap();
  assert.equal(open, true);
  assert.equal(focused, true);
  assert.equal(typing, true);
});

test("cosmetic media accepts mounted audio and rejects remote paths and malformed images", async () => {
  const source = { sound: async () => new Uint8Array([79,103,103,83,1]), package: async () => [new Uint8Array([1]),new Uint8Array(),new Uint8Array()] };
  const audio = await cosmeticMedia("music", "/game/custom/theme", {}, source);
  assert.equal(audio.type, "audio/ogg");
  assert.equal(audio.size, 5);
  await assert.rejects(cosmeticMedia("music", "https://example.com/theme.ogg", {}, source));
  await assert.rejects(cosmeticMedia("banner", "/game/../banner", {}, source));
  await assert.rejects(cosmeticMedia("script", "/game/custom/theme", {}, source));
  await assert.rejects(cosmeticMedia("music", "/game/custom/theme", {}, {sound: async () => new Uint8Array([1,2,3,4])}));
  let limit = null;
  const engine = { texture_rgba_max: (...args) => { limit = args[3]; return new Uint8Array(8); } };
  await assert.rejects(cosmeticMedia("banner", "/game/custom/banner", engine, source));
  assert.equal(limit, 128);
});

test("equipped lobby music replaces only lobby playback and preserves volume and stopping", () => {
  const originalAudio = globalThis.Audio;
  const played = [];
  globalThis.Audio = class {
    constructor(url) { this.url=url; played.push(this); }
    play() { return Promise.resolve(); }
    pause() { this.paused=true; }
  };
  try {
    const audio = new GameAudio();
    audio.setLevels(0.5,0.25);
    audio.setAmbience(true);
    audio.setLobbyTrack("blob:custom-theme");
    assert.equal(played[1].url,"blob:custom-theme");
    assert.equal(played[1].volume,0.14);
    assert.equal(played[0].paused,true);
    audio.play("ui");
    assert.match(played[2].url,/ui\.ogg$/);
    audio.setAmbience(false);
    assert.equal(played[1].paused,true);
    assert.throws(()=>audio.setLobbyTrack("https://example.com/theme.ogg"));
    audio.setLobbyTrack(null);
    audio.setAmbience(true);
    assert.match(played[3].url,/lobby\.ogg$/);
  } finally { globalThis.Audio=originalAudio; }
});

test("dance audio follows its original notify times once and stops with the emote", () => {
  const originalAudio = globalThis.Audio;
  const played = [];
  globalThis.Audio = class {
    constructor(url) { this.url = url; played.push(this); }
    play() { return Promise.resolve(); }
    pause() { this.paused = true; }
  };
  try {
    const audio = new GameAudio();
    audio.updateEmote(0);
    assert.equal(played.length, 0);
    audio.updateEmote(0.1);
    assert.match(played[0].url, /dance_(soldier|outlander|ninja)\.ogg$/);
    assert.ok(Math.abs(played[0].currentTime - 0.057509566) < 0.0001);
    audio.updateEmote(0.41);
    assert.match(played[1].url, /dance_clap\.ogg$/);
    audio.updateEmote(0.4);
    audio.updateEmote(2.5);
    assert.equal(played.length, 3);
    assert.ok(played.every(source => source.loop === false));
    audio.setLevels(1, 0.2);
    assert.ok(played.every(source => Math.abs(source.volume - 0.09) < 0.0001));
    audio.updateEmote(undefined);
    assert.ok(played.every(source => source.paused));
    audio.updateEmote(0.1);
    assert.equal(played.length, 4);
  } finally {
    globalThis.Audio = originalAudio;
  }
});

test("public play returns signed-out users to the account home on their own site", async () => {
  assert.equal(accountHome({ hostname: "retrora.lol" }), "/portal/");
  assert.equal(accountHome({ hostname: "www.retrora.lol" }), "/portal/");
  assert.equal(accountHome({ hostname: "retrora.org" }), "/portal/");
  assert.equal(accountHome({ hostname: "retrora.lol.attacker.example" }), "/portal/");
  const script = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  assert.ok(script.indexOf("await fe.restorePlayAccount(auth, params)") < script.indexOf("state.view = await startTerrain()"));
  assert.match(script, /if \(session.redirect\) \{\s*location.replace\(session.redirect\)/);
  const params = new URLSearchParams("release=1.8.1&auth=0");
  const publicPage = { hostname: "retrora.lol", protocol: "https:" };
  assert.equal((await restorePlayAccount({ restore: async () => false }, params, publicPage)).redirect, "/portal/");
  assert.equal((await restorePlayAccount({ restore: async () => true }, params, publicPage)).redirect, null);
  assert.equal((await restorePlayAccount({ restore: async () => false }, params, { hostname: "localhost", protocol: "http:" })).redirect, null);
});

test("offline mode bypasses matchmaking and bot controls are website only", async () => {
  const { context, calls, timers, state } = setup();
  Object.assign(context.settings, { offline: true, bots: true, botCount: 8, region: "asia" });
  context.auth.token = () => { throw new Error("Offline mode must not authenticate a match socket"); };
  const pending = context.readyUp();
  await new Promise(setImmediate);
  for (let i = 0; state.screen !== "match" && i < 30; i++) await tick(timers);
  await pending;
  assert.equal(calls.filter(([name]) => name === "start_online").length, 0);
  assert.equal(calls.find(([name]) => name === "start_solo")[3], 8);
  assert.doesNotMatch(page, /id="s-(offline|bots|bot-count|bot-difficulty)"/);
});

test("compass wraps the map bearing and retains nearby cardinal directions", () => {
  const context = createContext({});
  runInContext(functionSource("compassBearing"), context);
  assert.equal(context.compassBearing(-90).bearing, 270);
  assert.equal(context.compassBearing(720).bearing, 0);
  assert.equal(context.compassBearing(NaN).bearing, 0);
  const heading = context.compassBearing(359);
  assert.equal(heading.base, 345);
  assert.equal(heading.ticks.find(tick => tick.offset === 15).label, "N");
  assert.equal(context.compassBearing(180).ticks.find(tick => tick.offset === 0).label, "S");
});

test("chat commands validate locally and keep ordinary chat separate", () => {
  assert.deepEqual(chatCommand(" /DANCE "), { type: "emote", command: "dance" });
  assert.deepEqual(chatCommand("/stopdance"), { type: "emote", command: "stop" });
  assert.deepEqual(chatCommand("/hoppindih"), { type: "emote", command: "hoppindih" });
  assert.deepEqual(chatCommand(" /Hoppin Dih "), { type: "emote", command: "hoppindih" });
  assert.equal(chatCommand("/hoppin dih extra").type, "error");
  assert.equal(chatCommand("/hoppindih somebody").type, "error");
  assert.deepEqual(chatCommand("/clear"), { type: "clear" });
  assert.equal(chatCommand("/clear everyone").type, "error");
  assert.equal(chatCommand("/commands").type, "help");
  assert.equal(chatCommand("/help").type, "help");
  assert.equal(chatCommand("/dance somebody").type, "error");
  assert.equal(chatCommand("/unknown").type, "error");
  assert.equal(chatCommand(" ").type, "empty");
  assert.deepEqual(chatCommand(" hello /dance "), { type: "message", text: "hello /dance" });
  assert.equal(chatCommand("a".repeat(300)).text.length, 240);
});

test("inventory keeps touch targets stable and shows the equipped pickaxe icon", () => {
  const commands = [];
  const create = tag => ({ tag, style: { setProperty() {} }, dataset: {}, attributes: {}, children: [], events: {}, classList: { toggle() {} },
    append(...children) { this.children.push(...children); }, replaceChildren(...children) { this.children = children; },
    querySelectorAll() { return []; }, addEventListener(name, callback) { this.events[name] = callback; }, setAttribute(name, value) { this.attributes[name] = value; }, remove() { this.removed = true; } });
  const slots = create("div");
  const materials = create("div");
  const buildings = create("div");
  const context = createContext({
    touch: false,
    state: { loadout: { pickaxe: "AthenaPickaxe:HalloweenScythe" }, view: { key() {} } },
    $: id => id === "slots" ? slots : id === "build-slots" ? buildings : materials,
    element: create, art: name => name ? `var(--art-${name})` : "", triggerKey: code => commands.push(code),
    lockerIcon: template => `/cosmetics/${template.split(":")[1]}.png`,
    selectedRelease: { build: "1.8.1" },
    RARITY_COLORS: { Common: "#818b99", Rare: "#2c88c9" },
    WEAPON_ART: { Pickaxe: "w_pickaxe" }, PIECE_ART: { Wall: "b_wall" }, MATERIALS: [["Wood", "wood"], ["Stone", "stone"], ["Metal", "metal"]],
  });
  runInContext(functionSource("renderSlots"), context);
  const hud = { building: null, slots: [{ name: "Pickaxe" }], slot: 0, materials: [10, 20, 30] };
  context.renderSlots(hud);
  const first = slots.children[0];
  const icon = first.children.find(child => child.tag === "img");
  assert.equal(icon.src, "/cosmetics/HalloweenScythe.png");
  const wood = materials.children[0];
  context.renderSlots({ ...hud, health: 50 });
  assert.equal(slots.children[0], first);
  assert.equal(materials.children[0], wood);
  icon.events.load();
  assert.equal(first.style.backgroundImage, "");
  context.state.loadout.pickaxe = "AthenaPickaxe:Pickaxe_Flamingo";
  context.renderSlots(hud);
  assert.notEqual(slots.children[0], first);
  assert.equal(slots.children[0].children[0].src, "/cosmetics/Pickaxe_Flamingo.png");
  context.renderSlots({ ...hud, building: { pieces: ["Wall"], piece: "Wall", material: "Wood" } });
  assert.equal(buildings.children[1].style.backgroundImage, "var(--native-b_wall)");
  assert.equal(buildings.children[1].tag, "button");
  assert.equal(buildings.children[1].attributes["aria-pressed"], "true");
  assert.equal(buildings.children.at(-1).attributes["aria-label"], "Traps, empty");
  assert.equal(buildings.children.at(-1).disabled, true);
  buildings.children[0].events.click();
  buildings.children[1].events.click();
  assert.deepEqual(commands, ["KeyQ", "F1"]);
  let stopped = 0;
  let prevented = 0;
  const keyEvent = { code: "Enter", repeat: false, stopPropagation() { stopped++; }, preventDefault() { prevented++; } };
  buildings.children[1].events.keydown(keyEvent);
  assert.equal(stopped, 1);
  assert.equal(prevented, 0);
  buildings.children[0].events.keydown({ ...keyEvent, repeat: true });
  assert.equal(stopped, 2);
  assert.equal(prevented, 1);
  context.renderSlots({ ...hud, editing: true });
  assert.ok(buildings.children.every(button => button.disabled));
  assert.equal(slots.children[0].children[0].src, "/cosmetics/Pickaxe_Flamingo.png");
  context.art = () => "";
  context.renderSlots(hud);
  assert.equal(materials.children[0].children[0].style.backgroundImage, "var(--native-resource-wood)");
  const rifleHud = {...hud, slots:[{name:"Pickaxe"},{name:"Assault Rifle",loaded:23},{name:"Pistol",loaded:16},{name:"Med Kit",loaded:1,healing:true}],slot:1,ammo:[12,20,0]};
  context.renderSlots(rifleHud);
  const rifleBox = slots.children[1];
  assert.equal(rifleBox.ammoCounter.textContent,"43");
  assert.equal(slots.children[2].ammoCounter.textContent,"28");
  assert.equal(slots.children[3].ammoCounter.textContent,"1");
  context.renderSlots({...rifleHud,ammo:[12,40,0]});
  assert.equal(slots.children[1],rifleBox);
  assert.equal(rifleBox.ammoCounter.textContent,"63");
  context.renderSlots({...rifleHud,slot:2,slots:rifleHud.slots.map((slot,index)=>index===1?{...slot,loaded:22}:slot)});
  assert.equal(slots.children[1],rifleBox);
  assert.equal(rifleBox.ammoCounter.textContent,"42");
  context.art = name => `var(--art-${name})`;
  context.renderSlots(hud);
  assert.equal(materials.children[0].children[0].style.backgroundImage, "var(--native-resource-wood)");
});

test("squad bars update replicated health and shield without treating names as markup", () => {
  const create = (tag, text, className) => ({ tag, textContent: text, className, dataset: {}, style: {}, attributes: {}, children: [], classList: { toggle() {} },
    append(...children) { this.children.push(...children); }, replaceChildren(...children) { this.children = children; }, setAttribute(name, value) { this.attributes[name] = value; } });
  const roster = create("div");
  const context = createContext({ $: () => roster, element: create });
  runInContext(functionSource("renderTeamRoster"), context);
  const h = { online: true, mode: "duo", team_members: [{ name: "<Player>", health: 75, shield: 30, alive: true }] };
  context.renderTeamRoster(h);
  assert.equal(roster.children[0].children[0].textContent, "<Player>");
  assert.equal(roster.children[0].children[1].children[0].style.width, "30%");
  assert.equal(roster.children[0].children[2].children[0].style.width, "75%");
  h.team_members[0].health = 25;
  context.renderTeamRoster(h);
  assert.equal(roster.children[0].children[2].attributes["aria-valuenow"], "25");
  context.renderTeamRoster({ ...h, mode: "solo" });
  assert.equal(roster.children.length, 0);
});

test("inventory retains selection and swap targets while live item counts change", () => {
  const create = () => ({ children: [], style: { setProperty() {} }, classes: new Set(), attributes: {}, events: {},
    classList: { toggle(name, enabled) { this[name] = enabled; } },
    append(...children) { this.children.push(...children); }, replaceChildren(...children) { this.children = children; },
    setAttribute(name, value) { this.attributes[name] = value; }, addEventListener(name, action) { this.events[name] = action; } });
  const nodes = new Map();
  const swaps = [];
  const hud = { phase: "ground", slots: [{ name: "Pickaxe" }, { name: "Rifle", rarity: "Rare", loaded: 12, damage: 33, reload: 2.3 }, {}, {}, {}, {}], materials: [10, 0, 0], ammo: [0, 30, 0] };
  const state = { inventoryOpen: true, inventorySlot: 1, hud, view: { inventory_action: (...args) => swaps.push(args) } };
  const context = createContext({ state, $: id => { if (!nodes.has(id)) nodes.set(id, create()); return nodes.get(id); }, element: create, art: name => name || "", WEAPON_ART: { Rifle: "w_rifle" }, RARITY_COLORS: { Rare: "#2c88c9" } });
  runInContext(functionSource("renderInventory"), context);
  context.renderInventory(hud);
  const buttons = [...nodes.get("inventory-slots").children];
  assert.equal(nodes.get("inventory-count").textContent, "1 / 5");
  assert.equal(buttons[1].classList.empty, true);
  assert.equal(nodes.get("inventory-drop").disabled, false);
  state.inventoryMoveFrom = 1;
  buttons[2].events.click();
  assert.deepEqual(swaps, [[1, 3]]);
  assert.equal(state.inventorySlot, 3);
  assert.equal(nodes.get("inventory-slots").children[2], buttons[2]);
  assert.equal(nodes.get("inventory-actions").classList.hidden, true);
  assert.equal(nodes.get("inventory-drop").disabled, true);
  hud.slots[3] = hud.slots[1];
  hud.slots[1] = {};
  hud.phase = "bus";
  context.renderInventory(hud);
  assert.equal(buttons[2].classList.empty, false);
  assert.equal(buttons[2].attributes["aria-pressed"], "true");
  assert.equal(nodes.get("inventory-drop").disabled, true);
  hud.slots[3] = {};
  hud.materials = [0, 0, 0];
  hud.ammo = [0, 0, 0];
  context.renderInventory(hud);
  assert.equal(nodes.get("inventory-count").textContent, "0 / 5");
  assert.equal(nodes.get("inventory-resources").classList.hidden, true);
  assert.equal(nodes.get("inventory-details").textContent, "");
});

test("web releases require explicit selection and preserve published cache-hash links", () => {
  for (const query of ["", "release=", "release=1.8", "release=unknown"]) {
    assert.equal(selectedWebRelease(new URLSearchParams(query)).available, false, query);
  }
  for (const release of ["1.8.1", "870e0bd1d8cb", "52e51827c791"]) {
    assert.deepEqual(selectedWebRelease(new URLSearchParams({ release })), { requested: release, available: true, build: "1.8.1" });
  }
  for (const release of ["28.01", "winterfest-2023"]) {
    assert.deepEqual(selectedWebRelease(new URLSearchParams({ release })), { requested: release, available: false, build: "28.01", entry: "winterfest", match: "28.01" });
    assert.deepEqual(selectedWebRelease(new URLSearchParams({ release, play: "1" })), { requested: release, available: true, build: "28.01", entry: "winterfest", match: "28.01" });
  }
});

test("Winterfest development uses separate assets and settings without enabling the old match service", () => {
  const params = new URLSearchParams("release=winterfest-2023");
  const pageLocation = { protocol: "https:", hostname: "retrora.lol", href: "https://retrora.lol/play/?release=winterfest-2023" };
  assert.equal(pakFilesBase(params, pageLocation), "/gamefiles/28.01/");
  assert.deepEqual(terrainDataUrls(params, "/gamefiles/28.01/", "test", pageLocation), ["https://retrora.lol/gamefiles/28.01/heights-28.01.bin?v=test"]);
  assert.notEqual(webportSettingsKey(selectedWebRelease(params).build), webportSettingsKey("1.8.1"));
  assert.equal(onlineMatchUrl(params, "28.01", pageLocation), null);

  const playParams = new URLSearchParams("release=28.01&play=1&zb=1&mode=trio&fill=1");
  const playLocation = { protocol: "https:", hostname: "retrora.lol", host: "retrora.lol", href: "https://retrora.lol/play/?release=28.01&play=1&zb=1&mode=trio&fill=1" };
  assert.equal(pakFilesBase(playParams, playLocation), "/gamefiles/1.8.1/");
  assert.deepEqual(terrainDataUrls(playParams, "/gamefiles/1.8.1/", "test", playLocation), ["https://retrora.lol/play/heights-28.01.bin?v=test", "https://retrora.lol/gamefiles/28.01/heights-28.01.bin?v=test"]);
  assert.equal(onlineMatchUrl(playParams, "28.01", playLocation), "wss://retrora.lol/match/");
});

test("friends use the signed-in API session and validate actions and responses", async () => {
  const calls = [];
  const friend = { account_id: "00000000000000000000000000000002", username: "Bob", display_name: "Bob", status: "incoming", online: false };
  const auth = { token: async () => "test-session", call: async (path, options) => { calls.push({ path, options }); return { friends: [friend] }; } };
  assert.deepEqual(await friendsRequest(auth), [friend]);
  assert.equal(calls[0].path, "/api/v1/friends");
  assert.equal(calls[0].options.headers.authorization, "Bearer test-session");
  await friendsRequest(auth, friend.account_id, "accept");
  assert.equal(calls[1].options.method, "POST");
  assert.deepEqual(JSON.parse(calls[1].options.body), { action: "accept" });
  await friendsRequest(auth, "Bob/Other", "request");
  assert.equal(calls[2].path, "/api/v1/friends/Bob%2FOther");
  await assert.rejects(friendsRequest(auth, "Bob", "admin"), /Unknown friend action/);
  await assert.rejects(friendsRequest(auth, "\n", "request"), /valid player name/);
  assert.equal(calls.length, 3);
  auth.call = async () => ({ friends: [{ ...friend, status: "unknown" }] });
  await assert.rejects(friendsRequest(auth), /invalid list/);
  auth.call = async () => { throw new Error("Sign in again"); };
  await assert.rejects(friendsRequest(auth), /Sign in again/);
});

test("party requests preserve account authentication and reject invalid rosters", async () => {
  const calls = [];
  const member = { account_id: "00000000000000000000000000000001", name: "Alice", ready: false, emote_pose: 38, emote_at: 100, outfit: null };
  const party = { id: "a".repeat(32), owner_id: member.account_id, mode: "duo", fill: false, members: [member] };
  const auth = { token: async () => "session", call: async (path, options) => { calls.push({ path, options }); return { party, invites: [], server_time_ms: 200 }; } };
  assert.equal((await partyRequest(auth)).party.members[0].name, "Alice");
  await partyRequest(auth, { action: "ready", ready: true });
  assert.equal(calls[1].path, "/api/v1/party");
  assert.equal(calls[1].options.headers.authorization, "Bearer session");
  assert.deepEqual(JSON.parse(calls[1].options.body), { action: "ready", ready: true });
  await assert.rejects(partyRequest(auth, { action: "grant_admin" }), /valid party action/);
  party.members.push(member);
  await assert.rejects(partyRequest(auth), /invalid roster/);
  auth.call = async () => null;
  await assert.rejects(partyRequest(auth), /invalid roster/);
});

test("Hoppin Dih plays its complete audio once while the animation remains active", () => {
  const previous = globalThis.Audio;
  const played = [];
  globalThis.Audio = class {
    constructor(url) { this.url = url; played.push(this); }
    play() { return Promise.resolve(); }
    pause() { this.paused = true; }
    addEventListener(name, callback) { if (name === "ended") this.finish = callback; }
  };
  try {
    const audio = new GameAudio();
    const finished = [];
    audio.onEmoteEnd = kind => finished.push(kind);
    audio.updateEmote(0, "hoppindih");
    audio.updateEmote(1, "hoppindih");
    audio.updateEmote(5.7, "hoppindih");
    assert.equal(played.length, 1);
    assert.match(played[0].url, /hoppindih\.mp3$/);
    assert.equal(played[0].loop, false);
    assert.notEqual(played[0].paused, true);
    played[0].finish();
    assert.deepEqual(finished, ["hoppindih"]);
    audio.updateEmote(5.784, "hoppindih");
    assert.notEqual(played[0].paused, true);
    audio.updateEmote(7, "hoppindih");
    assert.equal(played[0].paused, true);
    audio.updateEmote(0, "hoppindih");
    assert.equal(played.length, 2);
    played[0].finish();
    assert.deepEqual(finished, ["hoppindih"]);
    played[1].finish();
    assert.deepEqual(finished, ["hoppindih", "hoppindih"]);
  } finally { globalThis.Audio = previous; }
});

test("the end of Hoppin Dih audio stops the active emote and party preview only", () => {
  const calls = [];
  let kind = "hoppindih";
  let elapsed = 5.7;
  const context = createContext({
    state: { view: { emote_name: () => kind, emote_elapsed: () => elapsed, emote(command) { calls.push(command); return true; } } },
    gameAudio: { updateEmote: () => calls.push("audio-stop") },
    sendPartyEmote: command => calls.push("party-" + command),
  });
  runInContext(functionSource("finishEmoteAudio"), context);
  context.finishEmoteAudio("hoppindih");
  assert.deepEqual(calls, ["stop", "audio-stop", "party-stop"]);
  elapsed = undefined;
  context.finishEmoteAudio("hoppindih");
  elapsed = 1;
  kind = "dance";
  context.finishEmoteAudio("hoppindih");
  context.finishEmoteAudio("dance");
  assert.equal(calls.length, 3);
});

test("Ride the Pony uses original music once and stops it when playback ends", () => {
  const previous = globalThis.Audio;
  const played = [];
  globalThis.Audio = class {
    constructor(url) { this.url = url; played.push(this); }
    play() { return Promise.resolve(); }
    pause() { this.paused = true; }
  };
  try {
    const audio = new GameAudio();
    audio.updateEmote(0, "pony");
    assert.equal(played.length, 0);
    audio.updateEmote(0.1, "pony");
    audio.updateEmote(2, "pony");
    assert.equal(played.length, 1);
    assert.match(played[0].url, /pony_[ab]\.ogg$/);
    assert.equal(played[0].loop, false);
    assert.ok(Math.abs(played[0].currentTime - 0.0982514667) < 0.0001);
    audio.updateEmote(undefined, "pony");
    assert.equal(played[0].paused, true);
    audio.updateEmote(0.1, "dance");
    assert.match(played[1].url, /dance_(soldier|outlander|ninja)\.ogg$/);
  } finally { globalThis.Audio = previous; }
});

const page = readFileSync(new URL("../index.html", import.meta.url), "utf8");
const script = page.match(/<script type="module">([\s\S]*?)<\/script>/)[1];
test("unselected and unavailable releases never enter engine or account startup", async () => {
  const startup = script.slice(script.lastIndexOf("\nwireViewport();"));
  for (const release of [null, "", "unknown-release", "1.8"]) {
    const params = new URLSearchParams({ match: "off", gl: "1" });
    if (release !== null) params.set("release", release);
    const redirects = [];
    const selectedRelease = selectedWebRelease(params);
    const context = createContext({ params, selectedRelease, fe: { selectedWebRelease }, wireViewport() {}, location: { protocol: "https:", replace: url => redirects.push(url) } });
    await runInContext(`(async () => {${startup}\n})()`, context);
    assert.deepEqual(redirects, ["/portal/"]);
  }
});

test("bare play URLs redirect before loading frontend modules", () => {
  const redirectScript = page.match(/<script>([\s\S]*?)<\/script>/)[1];
  for (const protocol of ["https:", "file:"]) {
    for (const search of ["", "?release=", "?release=%20"]) {
      const redirects = [];
      runInContext(redirectScript, createContext({ URLSearchParams, location: { protocol, search, pathname: "/play/", replace: url => redirects.push(url) } }));
      assert.deepEqual(redirects, [protocol === "file:" ? "https://retrora.org/portal/" : "/portal/"]);
    }
    const redirects = [];
    runInContext(redirectScript, createContext({ URLSearchParams, location: { protocol, search: "?release=1.8.1", pathname: "/play/", replace: url => redirects.push(url) } }));
    assert.deepEqual(redirects, []);
  }
});

test("world editing gives device controls without creating a numbered menu", () => {
  for (const [input, touch, expected] of [["kbm", false, "Drag to select"], ["pad", false, "RT select"], ["touch", true, "Drag to select"]]) {
    const nodes = new Map();
    const context = createContext({ touch, state: { input }, $: id => {
      if (!nodes.has(id)) nodes.set(id, { textContent: "", classList: { toggle() {} } });
      return nodes.get(id);
    } });
    runInContext(functionSource("renderEditTools"), context);
    context.renderEditTools({ phase: "ground", editing: true, edit_piece: "Wall" });
    assert.ok(nodes.get("edit-hint").textContent.includes(expected));
    assert.equal(nodes.has("edit-grid"), false);
    assert.equal(nodes.get("t-build").textContent, "Cancel");
    assert.equal(nodes.get("t-edit").textContent, "Confirm");
    assert.equal(nodes.get("t-aim").textContent, "Reset");
    context.renderEditTools({ phase: "ground", editing: false });
    assert.equal(nodes.get("t-build").textContent, "Build");
    assert.equal(nodes.get("t-edit").textContent, "Edit");
    assert.equal(nodes.get("t-aim").textContent, "Aim");
  }
});

test("the first mouse press requests capture without firing and retains the unavailable-browser fallback", () => {
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) nodes.set(id, { listeners: {}, classList: { contains: () => true }, addEventListener(name, fn) { (this.listeners[name] ||= []).push(fn); } });
    return nodes.get(id);
  };
  const window = node("window"), document = node("document"), canvas = node("view");
  const state = { screen: "match" };
  const calls = [];
  canvas.requestPointerLock = () => {};
  const context = createContext({ $: node, document, window, state, flyMode: false, lockPointer: () => calls.push(["capture"]), activeLayer: () => state.menu ? {} : null });
  runInContext(functionSource("wireMouseFallback"), context);
  context.wireMouseFallback({ set_fire: value => calls.push(["fire", value]), cancel_fire: () => calls.push(["cancel"]), set_aim: value => calls.push(["aim", value]), look: (x, y) => calls.push(["look", x, y]) });
  const emit = (target, name, values = {}) => target.listeners[name].forEach(fn => fn({ pointerType: "mouse", clientX: 100, clientY: 100, button: 0, buttons: 1, preventDefault() {}, ...values }));
  emit(document, "pointerlockerror");
  emit(canvas, "pointerdown");
  assert.deepEqual(calls, [["capture"]]);
  calls.length = 0;
  emit(document, "pointerlockerror");
  emit(canvas, "pointerdown");
  emit(window, "pointermove", { clientX: 120, clientY: 135 });
  assert.deepEqual(calls.slice(-2), [["fire", true], ["look", 20, 35]]);
  emit(window, "pointerup", { buttons: 0 });
  assert.deepEqual(calls.at(-1), ["fire", false]);
  const afterTap = calls.length;
  emit(window, "pointermove", { clientX: 300, buttons: 0 });
  assert.equal(calls.length, afterTap);
  emit(canvas, "pointerdown", { button: 2, buttons: 2 });
  emit(window, "blur");
  assert.deepEqual(calls.slice(-2), [["cancel"], ["aim", false]]);
  state.menu = true;
  const beforeMenu = calls.length;
  emit(canvas, "pointerdown");
  assert.equal(calls.length, beforeMenu);
  state.menu = false;
  emit(canvas, "pointerdown", { pointerType: "touch" });
  assert.equal(calls.length, beforeMenu);
  document.pointerLockElement = canvas;
  emit(canvas, "pointerdown");
  assert.equal(calls.length, beforeMenu);
  document.pointerLockElement = null;
  emit(document, "pointerlockerror");
  let blockedCapture = false;
  emit(canvas, "click", { stopImmediatePropagation() { blockedCapture = true; } });
  assert.equal(blockedCapture, true);
  emit(canvas, "pointerdown");
  document.hidden = true;
  emit(document, "visibilitychange");
  assert.deepEqual(calls.slice(-2), [["cancel"], ["aim", false]]);
});

test("touch actions release when capture or page focus is lost", () => {
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) nodes.set(id, { style: {}, attributes: {}, listeners: {}, classList: { add() {} }, querySelectorAll: () => [], setAttribute(name, value) { this.attributes[name] = value; }, addEventListener(name, fn) { (this.listeners[name] ||= []).push(fn); }, setPointerCapture() {} });
    return nodes.get(id);
  };
  const window = node("window");
  const document = node("document");
  document.body = node("body");
  document.hidden = true;
  const calls = [];
  const context = createContext({ $: node, document, window, innerWidth: 390, state: { screen: "match" }, flyMode: false, setTimeout, triggerKey() {}, toggleMap() {} });
  runInContext(functionSource("wireTouch"), context);
  context.wireTouch({ set_fire: value => calls.push(["fire", value]), cancel_fire: () => calls.push(["cancel_fire"]), set_aim: value => calls.push(["aim", value]), key: (key, value) => calls.push([key, value]), set_stick: (x, y) => calls.push(["stick", x, y]), set_lift: value => calls.push(["lift", value]) });
  node("t-fire").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 1 });
  node("t-fire").listeners.pointerup[0]({ pointerId: 9 });
  assert.deepEqual(calls.at(-1), ["fire", true]);
  node("t-fire").listeners.lostpointercapture[0]({ pointerId: 1 });
  assert.deepEqual(calls.slice(-2), [["fire", true], ["cancel_fire"]]);
  node("t-fire").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 6 });
  node("t-fire").listeners.pointerup[0]({ pointerId: 6 });
  assert.deepEqual(calls.slice(-2), [["fire", true], ["fire", false]]);
  node("t-aim").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 2 });
  node("t-aim").listeners.pointercancel[0]({ pointerId: 2 });
  assert.deepEqual(calls.slice(-2), [["aim", true], ["aim", false]]);
  context.state.menu = true;
  const beforeMenuTouch = calls.length;
  node("t-fire").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 3 });
  assert.equal(calls.length, beforeMenuTouch);
  context.state.menu = false;
  context.state.screen = "lobby";
  node("t-aim").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 4 });
  assert.equal(calls.length, beforeMenuTouch);
  context.state.screen = "match";
  node("t-fire").listeners.pointerdown[0]({ preventDefault() {}, pointerId: 5 });
  for (const fn of window.listeners.blur) fn();
  assert.equal(calls.filter(call => call[0] === "cancel_fire").length, 2);
  context.state.resetTouch();
  assert.ok(calls.some(call => call[0] === "stick" && call[1] === 0 && call[2] === 0));
  assert.ok(calls.some(call => call[0] === "Space" && call[1] === false));
  for (const fn of document.listeners.visibilitychange) fn();
  assert.equal(node("stick").style.display, "none");
  document.hidden = false;
  node("t-crouch").listeners.click[0]();
  assert.equal(node("t-crouch").attributes["aria-pressed"], "true");
  assert.deepEqual(calls.at(-1), ["ControlLeft", true]);
  node("t-sprint").listeners.click[0]();
  assert.equal(node("t-crouch").attributes["aria-pressed"], "false");
  assert.equal(node("t-sprint").attributes["aria-pressed"], "true");
  context.state.resetTouch();
  assert.equal(node("t-sprint").attributes["aria-pressed"], "false");
});
const portal = readFileSync(new URL("../../deploy/site/portal/index.html", import.meta.url), "utf8");
const downloads = readFileSync(new URL("../../deploy/site/windows-downloads.html", import.meta.url), "utf8");
const downloadHub = readFileSync(new URL("../../deploy/site/downloads.html", import.meta.url), "utf8");
const home = readFileSync(new URL("../../deploy/site/index.html", import.meta.url), "utf8");
const status = readFileSync(new URL("../../deploy/site/status.html", import.meta.url), "utf8");
const versions = readFileSync(new URL("../../deploy/site/versions.html", import.meta.url), "utf8");
const builds = readFileSync(new URL("../../deploy/site/builds.html", import.meta.url), "utf8");
const xboxDownloads = readFileSync(new URL("../../deploy/site/xbox-downloads.html", import.meta.url), "utf8");
const nginx = readFileSync(new URL("../../deploy/nginx-retrora.conf", import.meta.url), "utf8");
const launcher = readFileSync(new URL("../../src/main.rs", import.meta.url), "utf8");

test("lobby matchmaking offers separate online solo, duo, and squad queues", () => {
  const matchType = page.match(/<select id="match-type"[^>]*>([\s\S]*?)<\/select>/)?.[1];
  assert.ok(matchType, "match type control should be present");
  assert.match(matchType, /<option value="solo">Solo<\/option>/);
  assert.match(matchType, /<option value="duo">Duos<\/option>/);
  assert.match(matchType, /<option value="squad">Squads<\/option>/);
  assert.match(page, /start_online\((?:matchUrl|queueUrl), token, auth\.user \|\| "Player", \$\("match-type"\)\.value, \$\("squad-fill"\)\.value === "on"\)/);
  assert.match(page, /Fill pairs you with queued players/);
  assert.match(page, /id="team-roster"/);
  assert.match(page, /teams left/);
});

test("the Locker enables catalog outfits reported by the renderer", () => {
  const source = page.match(/function hasRenderableCosmetic\(slot, template\) \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(source);
  const supported = "AthenaCharacter:CID_029_Athena_Commando_F_Halloween";
  const state = { view: { supports_outfit: (template) => template === supported } };
  const known = { pickaxe: new Set(["AthenaPickaxe:DefaultPickaxe"]) };
  const available = new Function("state", "RENDERABLE_COSMETICS", "slot", "template", source).bind(null, state, known);
  assert.equal(available("outfit", supported), true);
  assert.equal(available("outfit", "AthenaCharacter:unknown"), false);
  assert.equal(available("outfit", undefined), false);
  assert.equal(available("outfit", null), false);
  assert.equal(available("outfit", ""), false);
  assert.equal(available("pickaxe", supported), false);
  assert.equal(available("pickaxe", "AthenaPickaxe:DefaultPickaxe"), true);
});

test("lobby Global chat has an authenticated connection and safe message rendering", () => {
  assert.match(page, /id="chat-toggle"[^>]*aria-controls="global-chat-panel"/);
  assert.match(page, /id="global-chat-log"[^>]*role="log"/);
  assert.match(page, /id="global-chat-input"[^>]*aria-label="Message">/);
  assert.doesNotMatch(page.match(/<input id="global-chat-input"[^>]*>/)?.[0] || "", /\sdisabled(?:\s|>)/);
  assert.match(script, /function setGlobalChatStatus\(text, connected = false\)[\s\S]*?\$\("global-chat-send"\)\.disabled = false/);
  assert.doesNotMatch(script.match(/function setGlobalChatStatus\(text, connected = false\) \{[\s\S]*?\n\}/)?.[0] || "", /global-chat-input.*disabled/);
  assert.match(script, /await auth\.token\(\)/);
  assert.match(script, /t: "chat_join", protocol: 2, token/);
  assert.match(script, /t: "chat_send", text: command.text/);
  assert.match(script, /message\.textContent = text/);
  assert.match(script, /e.code === "Enter" && !e.repeat && \["lobby", "match"\].includes\(state.screen\) && !state.menu/);
});

test("site and launcher sign-in ask for a username without requiring an email", () => {
  assert.match(page, /id="l-user" aria-label="Username" placeholder="Username"/);
  assert.match(page, /Use your 3 to 24 character Retrora username/);
  assert.doesNotMatch(page, /Email or username|placeholder="Email"|@retrora\.(?:org|local) address/);
  assert.match(portal, /<label for="username">Username<\/label>/);
  assert.match(portal, /id="username"[^>]*autocapitalize="none"[^>]*autocorrect="off"[^>]*spellcheck="false"/);
  assert.match(portal, /const validName = \/\^\[A-Za-z0-9_\-\]\{3,24\}\$\//);
  assert.doesNotMatch(portal, /Username or Retrora email|name@retrora\.(?:org|local)/i);
  assert.match(portal, /body: JSON\.stringify\(\{ username, password \}\)/);
  assert.match(launcher, /theme::label\("USERNAME"\)/);
  assert.match(launcher, /hint_text\("Your Retrora username"\)/);
  assert.doesNotMatch(launcher, /USERNAME OR RETRORA EMAIL|Username or name@retrora\.org/);
});

test("the site keeps launcher packages and Xbox build downloads separate", () => {
  assert.match(home, /href="\/downloads">Downloads<\/a>/);
  assert.match(portal, /href="\/downloads">Download<\/a>/);
  assert.match(downloadHub, /href="\/windows-downloads">Windows downloads<\/a>/);
  assert.match(downloadHub, /href="\/xbox-downloads"/);
  assert.ok(nginx.includes("location = /downloads { rewrite ^ /downloads.html last; }"));
  assert.ok(nginx.includes("location = /windows-downloads { rewrite ^ /windows-downloads.html last; }"));
  assert.ok(nginx.includes("location = /xbox-downloads { rewrite ^ /xbox-downloads.html last; }"));
  assert.ok(downloads.includes("RetroraSetup.exe"));
  assert.doesNotMatch(downloads, /href=["'][^"']*Retrora\.msi["']/);
  // No portable launcher (2026-10-16, owner): it cannot update itself, the installed one does (src/update.rs).
  assert.ok(!downloads.includes("Retrora-Portable"));
  const xboxVersion = xboxDownloads.match(/Retrora for Xbox (\d+\.\d+\.\d+\.0):/)?.[1];
  if (xboxVersion) {
    for (const url of [`/downloads/xbox/Retrora-Xbox_${xboxVersion}_x64.msix`, `/downloads/xbox/Retrora-Xbox_${xboxVersion}_x64.msixbundle`, "/downloads/xbox/Microsoft.VCLibs.x64.14.00.appx", "/downloads/xbox/Microsoft.UI.Xaml.2.8.appx"]) assert.ok(xboxDownloads.includes(`href="${url}"`), `Missing Xbox package: ${url}`);
    assert.match(xboxDownloads, /Downloading an archive does not install or launch the game/);
  } else {
    assert.match(xboxDownloads, /In progress/);
    assert.doesNotMatch(xboxDownloads, /href="\/downloads\/xbox\//);
  }
  const xboxApp = readFileSync(new URL("../../xbox/RetroraXbox/App.cpp", import.meta.url), "utf8");
  assert.match(xboxApp, /make_page\(L"Browse",/);
  assert.ok(xboxApp.includes('ms-appx:///xbox-builds.json'));
  const xboxCatalog = JSON.parse(readFileSync(new URL("../../xbox/RetroraXbox/xbox-builds.json", import.meta.url), "utf8"));
  assert.ok(xboxCatalog.length > 0);
  assert.ok(xboxCatalog.some(build => build.game === "Fortnite"));
  for (const build of xboxCatalog) {
    assert.ok(["Fortnite", "Roblox"].includes(build.game), `Unsupported Xbox game: ${build.game}`);
    assert.ok(["xbox_360", "xbox_one", "xbox_series"].includes(build.platform), `Non-Xbox build in the Xbox catalog: ${build.name}`);
    assert.ok(Array.isArray(build.mirrors) && build.mirrors.length > 0);
  }
  assert.doesNotMatch(xboxApp, /0\.6\.5     Coming soon|Version 1\.8\.1/);
});

test("touch controls activate on iPadOS Safari and respect the explicit override", () => {
  const declaration = script.match(/const ipadTouch = [^;]+;\s*const touch = [^;]+;/)?.[0];
  assert.ok(declaration, "touch detection should include the iPadOS desktop user agent");
  const detect = (agent, points, query = "") => new Function(
    "navigator", "params", "matchMedia", `${declaration}; return touch;`
  )({ userAgent: agent, maxTouchPoints: points }, new URLSearchParams(query), (feature) => ({
    matches: feature === "(hover: none)" && points > 0,
  }));
  assert.equal(detect("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15)", 5), true);
  assert.equal(detect("Mozilla/5.0 (iPad; CPU OS 17_0)", 5), true);
  assert.equal(detect("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15)", 0), false);
  assert.equal(detect("Mozilla/5.0 (iPad; CPU OS 17_0)", 5, "touch=0"), false);
  assert.match(page, /viewport-fit=cover/);
  assert.match(page, /env\(safe-area-inset-(?:top|right|bottom|left)\)/);
});

test("a stale match server cannot silently put Duo or Squad players into Solo", async () => {
  const { context, calls } = setup();
  context.$("match-type").value = "duo";
  context.state.view.online_status = () => JSON.stringify({ state: "open", welcomed: true, mode: "solo" });
  const mm = { cancelled: false };
  assert.equal(await context.findOnlineMatch(mm), false);
  assert.match(mm.why, /returned solo, not duo/);
  assert.equal(calls.filter(([name]) => name === "leave_online").length, 1);
});

test("season reward previews use verified assets without inventing account data or granting items", () => {
  assert.match(page, /Account progression is unavailable\./);
  const lobbySeason = page.match(/<aside class="season-panel"[\s\S]*?<\/aside>/)?.[0];
  assert.ok(lobbySeason);
  assert.match(lobbySeason, /Season 1 reward previews/);
  assert.match(lobbySeason, /cosmetics\/BRSeason01\.png/);
  assert.match(lobbySeason, /cosmetics\/Glider_Warthog\.png/);
  assert.match(lobbySeason, /<b>10<\/b>/);
  assert.match(lobbySeason, /<b>25<\/b>/);
  assert.doesNotMatch(lobbySeason, /data-purchase|data-offer|Next Reward/);
  assert.deepEqual([...lobbySeason.matchAll(/<button[^>]*id="([^"]+)"/g)].map(match => match[1]), ["daily-retry"]);
  const season = page.match(/<section id="season-card"[\s\S]*?<\/section>/)?.[0];
  assert.ok(season);
  assert.match(season, /Season Progress/);
  assert.match(season, /Season Store Coming Soon/);
  assert.equal((season.match(/New Item!/g) || []).length, 4);
  assert.equal((season.match(/class="locked-reward season-tall"/g) || []).length, 2);
  assert.doesNotMatch(season, /<button|data-offer|data-purchase/);
  assert.doesNotMatch(page.replace(season, ""), /New Item!|Unable to retrieve leaderboard/);
  assert.match(page, /Leaderboard data is not available in Webport yet/);
});

test("opening the source page as a file routes to hosted Play", () => {
  const redirect = page.match(/<script>[\s\S]*?<\/script>/)?.[0];
  assert.ok(redirect);
  assert.match(redirect, /https:\/\/retrora\.org\/play\//);
  assert.match(redirect, /location\.search \+ location\.hash/);
});

test("edit mode retains mouse capture and long menus can scroll", () => {
  const gamePage = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  assert.doesNotMatch(readFileSync(new URL("../index.html", import.meta.url), "utf8"), /if \(h\.editing[^}]*exitPointerLock/);
  assert.match(gamePage, /\.screen \{[^}]*overflow-y: auto/);
  assert.match(gamePage, /\.menu-box \{[^}]*max-height: calc\(100dvh - 24px\);[^}]*overflow-y: auto/);
  assert.match(gamePage, /data-build-key="F2">Floor/);
  assert.match(gamePage, /<kbd>F2<\/kbd> floor/);
  assert.match(gamePage, /<kbd>Enter<\/kbd> confirm, <kbd>0<\/kbd> reset/);
});

test("a downloaded single-file page uses the public pak host", () => {
  assert.equal(pakFilesBase(new URLSearchParams(), { protocol: "file:" }), "https://retrora.org/gamefiles/1.8.1/");
  assert.equal(audioFilesBase({ protocol: "file:" }), "https://retrora.org/play/audio/");
  assert.equal(audioFilesBase({ protocol: "https:", href: "https://retrora.org/play/" }), "https://retrora.org/play/audio/");
});

test("Store confirms account purchases and reuses the same receipt after a network failure", async () => {
  const blocks = new Map();
  for (const id of ["store-confirm-description", "store-confirm-detail", "store-confirm-error", "store-status", "wallet-value", "store-confirm-buy", "store-confirm-cancel", "store-confirm", "purchase-receipt", "receipt-amount", "receipt-invoice", "lobby"]) {
    const classes = new Set(["store-confirm", "purchase-receipt"].includes(id) ? ["hidden"] : []);
    blocks.set(id, {
      textContent: id === "wallet-value" ? "--" : "",
      attributes: {},
      setAttribute(name, value) { this.attributes[name] = value; },
      disabled: false,
      inert: false,
      classList: { add: name => classes.add(name), remove: name => classes.delete(name), contains: name => classes.has(name) },
      addEventListener() {},
      focus() {},
    });
  }
  const calls = [];
  const receipts = new Map();
  let finishReceipt;
  const auth = {
    user: "player",
    token: async () => "account-token",
    call: async (path, options) => {
      calls.push({ path, options });
      if (calls.length === 1) throw new Error("Connection lost");
      return { balance: 2800, credited: true };
    },
  };
  const context = createContext({
    $: id => blocks.get(id), auth,
    setTimeout: (callback, delay) => { assert.equal(delay, 3000); finishReceipt = callback; },
    crypto: { getRandomValues(bytes) { bytes.fill(7); return bytes; } },
    sessionStorage: {
      getItem: key => receipts.get(key) || null,
      setItem: (key, value) => receipts.set(key, value),
      removeItem: key => receipts.delete(key),
    },
  });
  const start = script.indexOf("const STORE_PACKS =");
  const end = script.indexOf("const LOCKER_SLOTS =", start);
  assert.ok(start >= 0 && end > start, "Store purchase flow should exist");
  runInContext(script.slice(start, end), context);
  context.openStorePurchase(1000, { focus() {} });
  await context.confirmStorePurchase();
  assert.equal(blocks.get("wallet-value").textContent, "--");
  assert.equal(blocks.get("store-confirm-error").textContent, "Connection lost");
  assert.equal(receipts.size, 1);
  const confirmation = context.confirmStorePurchase();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(blocks.get("purchase-receipt").classList.contains("hidden"), false);
  assert.equal(blocks.get("lobby").inert, true);
  assert.equal(blocks.get("wallet-value").textContent, "--");
  assert.equal(blocks.get("receipt-amount").textContent, "1,000 V-Bucks");
  assert.equal(blocks.get("receipt-invoice").textContent, "RTR-" + JSON.parse(calls[1].options.body).purchase_id.slice(4).toUpperCase());
  await context.confirmStorePurchase();
  assert.equal(calls.length, 2);
  finishReceipt();
  await confirmation;
  assert.equal(blocks.get("purchase-receipt").classList.contains("hidden"), true);
  assert.equal(blocks.get("lobby").inert, false);
  assert.equal(calls[0].path, "/api/v1/game/vbucks/purchase");
  assert.equal(calls[0].options.headers.authorization, "Bearer account-token");
  assert.equal(JSON.parse(calls[0].options.body).amount, 1000);
  assert.equal(JSON.parse(calls[0].options.body).purchase_id, JSON.parse(calls[1].options.body).purchase_id);
  assert.equal(blocks.get("wallet-value").textContent, "2,800");
  assert.equal(blocks.get("wallet-value").attributes["aria-label"], "2,800 V-Bucks");
  assert.equal(blocks.get("store-confirm").classList.contains("hidden"), true);
  assert.equal(receipts.size, 0);
});

test("lobby wallet loads on sign-in and retries transient account-service failures", async () => {
  const hidden = new Set(["hidden"]);
  const attributes = {};
  const wallet = {
    textContent: "--",
    title: "",
    setAttribute(name, value) { attributes[name] = value; },
    removeAttribute(name) { delete attributes[name]; },
  };
  const storeStatus = { textContent: "" };
  const storeCard = { classList: { contains: name => hidden.has(name) } };
  const calls = [];
  const context = createContext({
    $: id => ({ "wallet-value": wallet, "store-card": storeCard, "store-status": storeStatus })[id],
    auth: {
      user: "player",
      token: async () => "account-token",
      call: async path => {
        calls.push(path);
        if (calls.length === 1) throw new Error("Temporary service error");
        return { balance: 17500 };
      },
    },
    setTimeout: callback => { callback(); return 0; },
    Promise,
  });
  runInContext(functionSource("refreshWallet"), context);
  await context.refreshWallet();
  assert.equal(calls.length, 2);
  assert.deepEqual(calls, ["/api/v1/game/item-shop", "/api/v1/game/item-shop"]);
  assert.equal(wallet.textContent, "17,500");
  assert.equal(attributes["aria-label"], "17,500 V-Bucks");
  assert.equal(wallet.title, "");
});

test("late wallet responses cannot replace a newer balance or another account", async () => {
  const requests = [];
  const wallet = { textContent: "--", title: "", setAttribute() {}, removeAttribute() {} };
  const context = createContext({
    $: id => id === "wallet-value" ? wallet : { classList: { contains: () => true } },
    auth: { user: "Alice", token: async () => "token", call: () => new Promise(resolve => requests.push(resolve)) },
  });
  runInContext(functionSource("refreshWallet"), context);
  const old = context.refreshWallet();
  await new Promise(setImmediate);
  const latest = context.refreshWallet();
  await new Promise(setImmediate);
  requests[1]({ balance: 2300 });
  await latest;
  requests[0]({ balance: 1300 });
  await old;
  assert.equal(wallet.textContent, "2,300");
  const alice = context.refreshWallet();
  await new Promise(setImmediate);
  context.auth.user = "Bob";
  const bob = context.refreshWallet();
  await new Promise(setImmediate);
  requests[3]({ balance: 0 });
  await bob;
  requests[2]({ balance: 99999 });
  await alice;
  assert.equal(wallet.textContent, "0");
});

test("purchase retries stay with their account and stale purchases cannot change the current wallet", async () => {
  const nodes = new Map();
  const calls = [];
  let sequence = 0;
  const context = createContext({
    $: id => {
      if (!nodes.has(id)) nodes.set(id, { textContent: "unchanged", classList: { add() {}, remove() {} }, setAttribute() {}, addEventListener() {}, focus() {} });
      return nodes.get(id);
    },
    auth: { user: "Alice", token: async () => "token", call: async (path, options) => { calls.push(JSON.parse(options.body)); throw new Error("Response lost"); } },
    crypto: { getRandomValues(bytes) { bytes.fill(++sequence); return bytes; } },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  });
  runInContext(script.slice(script.indexOf("const STORE_PACKS ="), script.indexOf("const LOCKER_SLOTS =")), context);
  for (const user of ["Alice", "Bob", "Alice"]) {
    context.auth.user = user;
    context.openStorePurchase(1000, { focus() {} });
    await context.confirmStorePurchase();
  }
  assert.equal(calls[0].purchase_id, calls[2].purchase_id);
  assert.notEqual(calls[0].purchase_id, calls[1].purchase_id);
  let finish;
  context.auth.call = () => new Promise(resolve => { finish = resolve; });
  context.openStorePurchase(1000, { focus() {} });
  const purchase = context.confirmStorePurchase();
  await new Promise(setImmediate);
  context.auth.user = "Bob";
  finish({ balance: 99999 });
  await purchase;
  assert.equal(nodes.get("wallet-value")?.textContent, undefined);
});

test("Item Shop retry keeps one purchase ID and refreshes wallet and Locker after confirmation", async () => {
  const blocks = new Map();
  for (const id of ["store-confirm-description", "store-confirm-detail", "store-confirm-error", "store-status", "shop-status", "wallet-value", "store-confirm-buy", "store-confirm-cancel", "store-confirm"]) {
    const classes = new Set(id === "store-confirm" ? ["hidden"] : []);
    blocks.set(id, {
      textContent: "",
      disabled: false,
      attributes: {},
      setAttribute(name, value) { this.attributes[name] = value; },
      classList: { add: name => classes.add(name), remove: name => classes.delete(name), contains: name => classes.has(name) },
      addEventListener() {},
      focus() {},
    });
  }
  const calls = [];
  const receipts = new Map();
  const auth = {
    user: "player",
    token: async () => "account-token",
    call: async (path, options) => {
      calls.push({ path, options });
      if (calls.length === 1) throw new Error("Response was lost");
      return { balance: 1300, replayed: true };
    },
  };
  let lockerRefreshes = 0;
  let shopRefreshes = 0;
  const state = { locker: { owned: [] } };
  const context = createContext({
    $: id => blocks.get(id), auth, state,
    crypto: { getRandomValues(bytes) { bytes.fill(9); return bytes; } },
    sessionStorage: {
      getItem: key => receipts.get(key) || null,
      setItem: (key, value) => receipts.set(key, value),
      removeItem: key => receipts.delete(key),
    },
    loadLocker: async () => { lockerRefreshes++; },
    renderShop: async () => { shopRefreshes++; },
  });
  const start = script.indexOf("const STORE_PACKS =");
  const end = script.indexOf("const LOCKER_SLOTS =", start);
  runInContext(script.slice(start, end), context);
  context.openShopPurchase({ offerId: "offer-flamingo", title: "Flamingo", price: 1500, template: "AthenaPickaxe:Pickaxe_Flamingo" }, { focus() {} });
  await context.confirmStorePurchase();
  assert.equal(blocks.get("store-confirm-error").textContent, "Response was lost");
  assert.equal(receipts.size, 1);
  await context.confirmStorePurchase();
  assert.equal(calls.length, 2);
  assert.equal(calls[0].path, "/api/v1/game/item-shop/purchase");
  assert.equal(calls[0].options.headers.authorization, "Bearer account-token");
  assert.equal(JSON.parse(calls[0].options.body).offer_id, "offer-flamingo");
  assert.equal(JSON.parse(calls[0].options.body).purchase_id, JSON.parse(calls[1].options.body).purchase_id);
  assert.equal(blocks.get("wallet-value").textContent, "1,300");
  assert.equal(blocks.get("shop-status").textContent, "Flamingo added to your Locker. Balance: 1,300 V-Bucks.");
  assert.equal(state.locker, null);
  assert.equal(lockerRefreshes, 1);
  assert.equal(shopRefreshes, 1);
  assert.equal(receipts.size, 0);
});

test("the in-game sign-in password has an accessible Show and Hide control", () => {
  const gamePage = readFileSync(new URL("../../deploy/site/play/index.html", import.meta.url), "utf8");
  const passwordRow = /<div class="login-password-row"><input id="l-pass"[^>]*type="password"[^>]*><button id="l-pass-toggle" type="button" aria-controls="l-pass" aria-pressed="false" aria-label="Show password">Show<\/button><\/div>/;
  assert.match(gamePage, passwordRow);
  assert.match(page, passwordRow);
  const elements = new Map([
    ["l-pass", { type: "password" }],
    ["l-pass-toggle", { textContent: "Show", attributes: {}, setAttribute(name, value) { this.attributes[name] = value; } }],
  ]);
  const context = createContext({ $: id => elements.get(id) });
  runInContext(functionSource("toggleLoginPassword"), context);
  context.toggleLoginPassword();
  assert.equal(elements.get("l-pass").type, "text");
  assert.equal(elements.get("l-pass-toggle").attributes["aria-label"], "Hide password");
  assert.equal(elements.get("l-pass-toggle").textContent, "Hide");
  context.toggleLoginPassword();
  assert.equal(elements.get("l-pass").type, "password");
  assert.equal(elements.get("l-pass-toggle").attributes["aria-label"], "Show password");
});

test("portal password visibility controls reveal and hide each password field", () => {
  const portal = readFileSync(new URL("../../deploy/site/portal/index.html", import.meta.url), "utf8");
  const portalScript = portal.match(/<script>([\s\S]*?)<\/script>/)[1];
  const toggleCode = portalScript.match(/document\.querySelectorAll\("\[data-toggle-password\]"\)[\s\S]*?\n\}\);/)?.[0];
  assert.ok(toggleCode, "password visibility handlers should exist");
  const inputs = new Map([["password", { type: "password" }], ["confirm", { type: "password" }]]);
  const buttons = ["password", "confirm"].map(id => {
    const attributes = { "aria-controls": id, "aria-pressed": "false", "aria-label": "Show password" };
    return {
      textContent: "Show",
      getAttribute: name => attributes[name],
      setAttribute: (name, value) => { attributes[name] = value; },
      addEventListener: (_, handler) => { buttonsById.set(id, handler); },
      attributes,
    };
  });
  const buttonsById = new Map();
  runInContext(toggleCode, createContext({
    document: { querySelectorAll: () => buttons },
    $: id => inputs.get(id),
  }));
  for (const id of ["password", "confirm"]) {
    const button = buttons.find(candidate => candidate.attributes["aria-controls"] === id);
    buttonsById.get(id)();
    assert.equal(inputs.get(id).type, "text");
    assert.equal(button.attributes["aria-pressed"], "true");
    assert.equal(button.attributes["aria-label"], "Hide password");
    assert.equal(button.textContent, "Hide");
    buttonsById.get(id)();
    assert.equal(inputs.get(id).type, "password");
    assert.equal(button.attributes["aria-pressed"], "false");
    assert.equal(button.attributes["aria-label"], "Show password");
  }
});

test("invalid match options cannot introduce nonfinite simulation values", () => {
  for (const value of ["invalid", "NaN", "Infinity", "-Infinity", "", "   "]) {
    assert.equal(numericOption(new URLSearchParams({ storm: value }), "storm", 1, 0.1, 20), 1);
    assert.equal(numericOption(new URLSearchParams({ bots: value }), "bots", 24, 0, 99), 24);
  }
  assert.equal(numericOption(new URLSearchParams("bots=0"), "bots", 24, 0, 99), 0);
  assert.equal(numericOption(new URLSearchParams("bots=500"), "bots", 24, 0, 99), 99);
  assert.equal(numericOption(new URLSearchParams("storm=-3"), "storm", 1, 0.1, 20), 0.1);
});

test("quality changes apply the texture budget immediately and keep desktop rendering native", () => {
  const declaration = script.match(/const QUALITY = [^;]+;/)[0];
  const calls = new Map();
  const view = Object.fromEntries(["set_sensitivity", "set_invert_y", "set_fov", "set_render_scale", "set_stream_budget", "set_view_distance", "set_pad_settings"].map(name => [name, value => calls.set(name, value)]));
  const context = createContext({ settings: { quality: "medium", brightness: 1 }, $: () => ({ style: {} }) });
  runInContext(declaration + functionSource("applySettings"), context);
  context.applySettings(view);
  assert.equal(calls.get("set_render_scale"), 1);
  assert.equal(calls.get("set_stream_budget"), 1024);
  context.settings.quality = "high";
  context.applySettings(view);
  assert.equal(calls.get("set_stream_budget"), 1536);
  context.settings.quality = "low";
  context.applySettings(view);
  assert.equal(calls.get("set_stream_budget"), 512);
});

test("game settings reject invalid saved values and clamp values to supported ranges", () => {
  const declaration = script.match(/function loadSettings\(\) \{[\s\S]*?\n\}/)?.[0];
  assert.ok(declaration, "settings loader should exist in the game page");
  const load = (stored, mobile = false) => {
    const storage = { getItem: () => stored };
    return new Function("localStorage", "touch", "SETTINGS_KEY", "selectedRelease", "standalone", "bundledMatchSettings", "fe", `${declaration}; return loadSettings;`)(storage, mobile, "retrora.settings.1.8.1", {build: "1.8.1"}, false, null, { defaultGraphicsQuality: value => defaultGraphicsQuality(value, {}) })();
  };
  const settings = load(JSON.stringify({ sens: 99, fov: 10, quality: "ultra", padDeadzone: -1, invert: "yes", debug: true }));
  assert.equal(settings.sens, 3);
  assert.equal(settings.fov, 55);
  assert.equal(settings.quality, "medium");
  assert.equal(settings.padDeadzone, 0.05);
  assert.equal(settings.invert, false);
  assert.equal(settings.debug, true);
  assert.equal(settings.region, "europe");
  assert.equal(load(JSON.stringify({ region: "europe" })).region, "europe");
  assert.equal(load(JSON.stringify({ region: "north-america" })).region, "europe");
  assert.equal(load(JSON.stringify({ region: "asia" })).region, "europe");
  assert.equal(load(JSON.stringify({ region: "auto" })).region, "europe");
  assert.equal(load(JSON.stringify({ region: "unexpected" })).region, "europe");
  assert.equal(load(JSON.stringify({ sens: "2", fov: null })).sens, 1);
  assert.equal(load(JSON.stringify({ sens: "2", fov: null })).fov, 70);
  assert.equal(load("not json", true).quality, "low");
  assert.equal(load(JSON.stringify({ music: 9, effects: -2 })).music, 1);
  assert.equal(load(JSON.stringify({ music: 9, effects: -2 })).effects, 0);
  assert.equal(settings.brightness, 1);
  assert.equal(load(JSON.stringify({ brightness: 4 })).brightness, 1.5);
  assert.equal(load(JSON.stringify({ brightness: 0 })).brightness, 0.5);
  assert.equal(load(JSON.stringify({ voiceMode: "open", voiceVolume: 0.25 })).voiceMode, "open");
  assert.equal(load(JSON.stringify({ voiceMode: "invalid" })).voiceMode, "push");
  assert.equal(load(JSON.stringify({ voiceVolume: 8 })).voiceVolume, 1);
  assert.equal(load(JSON.stringify({ voiceVolume: -1 })).voiceVolume, 0);
  assert.equal(load(JSON.stringify({ voiceVolume: "0.5" })).voiceVolume, 1);
});

test("settings include desktop brightness and streaming tabs, with working browser brightness", () => {
  for (const name of ["video", "game", "brightness", "audio", "input", "controller", "streaming"]) {
    assert.match(page, new RegExp(`data-settings-tab="${name}"`));
    assert.match(page, new RegExp(`data-settings-group="${name}"`));
  }
  assert.match(page, /Live-streaming controls are not available in the browser version/);
  assert.match(script, /view"\)\.style\.filter = `brightness\(\$\{settings\.brightness\}\)`/);
  assert.match(page, /id="restore-settings"><kbd>R<\/kbd>Restore<\/button>/);
});

test("Restore returns browser settings and visible controls to their defaults", () => {
  const ids = ["s-sens", "s-fov", "s-pad-sens", "s-pad-dz", "s-music", "s-effects", "s-brightness", "s-invert", "s-pad-invert", "s-rumble", "s-debug", "s-lowmem", "s-region", "view", "s-brightness-label", "s-resolution-label", "s-distance-label", "menu-settings", "s-region-status", "voice-mode", "voice-volume"];
  const elements = new Map(ids.map(id => [id, { value: "", checked: false, textContent: "", style: {}, classList: { toggle() {} }, querySelectorAll: () => [] }]));
  elements.get("menu-settings").querySelectorAll = () => [];
  let saved = false;
  let audioLevels;
  const voice = {};
  const settings = { sens: 2, fov: 99, quality: "high", padSens: 2, padDeadzone: 0.3, music: 0, effects: 0, brightness: 1.4, debug: true };
  const context = createContext({
    $: id => elements.get(id), settings, touch: false, state: { view: null }, QUALITY: { low: {}, medium: {}, high: {} }, fe: { defaultGraphicsQuality: value => defaultGraphicsQuality(value, {}), setLowMemory: value => { settings.lowMemory = value; } },
    gameAudio: { setLevels: (...levels) => { audioLevels = levels; } },
    teamVoice: { setMode: value => { voice.mode = value; }, setVolume: value => { voice.volume = value; } },
    document: { body: { classList: { toggle() {} } } },
    saveSettings: () => { saved = true; }, refreshQualityLabels() {}, refreshRegionStatus() {}, refreshBotSettings() {}, applySettings() {},
  });
  runInContext(functionSource("restoreSettings"), context);
  context.restoreSettings();
  assert.equal(settings.sens, 1);
  assert.equal(settings.fov, 70);
  assert.equal(settings.quality, "medium");
  assert.equal(settings.region, "europe");
  assert.equal(settings.brightness, 1);
  assert.deepEqual(audioLevels, [0.5, 0.5]);
  assert.equal(elements.get("s-region").value, "europe");
  assert.equal(elements.get("view").style.filter, "brightness(1)");
  assert.equal(saved, true);
  assert.equal(voice.mode, "push");
  assert.equal(voice.volume, 1);
  assert.equal(elements.get("voice-mode").value, "push");
  assert.equal(elements.get("voice-volume").value, 1);
});

test("audio settings change lobby and effect playback independently", () => {
  const originalAudio = globalThis.Audio;
  const played = [];
  globalThis.Audio = class {
    constructor(url) { this.url = url; played.push(this); }
    play() { return Promise.resolve(); }
    pause() {}
  };
  try {
    const audio = new GameAudio();
    audio.setLevels(0.5, 0.25);
    audio.play("lobby", true, 0.4);
    audio.play("ui", false, 0.4);
    assert.equal(played[0].volume, 0.2);
    assert.equal(played[1].volume, 0.1);
    audio.setLevels(0, 1);
    assert.equal(played[0].volume, 0);
  } finally {
    globalThis.Audio = originalAudio;
  }
});

test("Fortnite settings follow the desktop blue screen on desktop and mobile", () => {
  const regionOptions = page.match(/<select id="s-region">[\s\S]*?<\/select>/)?.[0];
  assert.ok(regionOptions);
  assert.match(regionOptions, /value="europe">Europe<\/option>/);
  assert.doesNotMatch(regionOptions, /north-america|asia|Auto/);
  assert.match(page, /data-settings-tab="audio">Audio<\/button>/);
  assert.match(page, /data-settings-group="audio"[^>]*><label class="row">Music Volume/);
  assert.match(page, /#menu-settings \{[^}]*background: radial-gradient\(ellipse at 18% 15%, #d9eaf5/);
  assert.match(page, /\.settings-tabs button\.on \{ background: #8898bd/);
  assert.match(page, /\.settings-group \{[^}]*box-sizing: border-box/);
  assert.match(page, /@media \(max-width: 760px\)/);
  assert.match(page, /\.settings-tabs button \{ flex: 1 1 22%; min-height: 42px/);
  assert.match(script, /view\.set_view_distance\(\(QUALITY\[settings\.quality\] \|\| QUALITY\.medium\)\.radius\)/);
});

test("local URL flags cannot grant admin access, while the account profile can", async () => {
  const previousLocation = globalThis.location;
  const previousFetch = globalThis.fetch;
  globalThis.location = { hostname: "localhost" };
  try {
    const local = new Auth("http://localhost");
    assert.equal(await local.restore(new URLSearchParams("auth=0&admin=1")), true);
    assert.equal(local.admin, false);

    globalThis.fetch = async () => ({ ok: true, json: async () => ({ username: "Owner", is_admin: true }) });
    const account = new Auth("https://api.retrora.org");
    assert.equal(await account.me("signed-account-token"), "Owner");
    assert.equal(account.admin, true);
  } finally {
    if (previousLocation === undefined) delete globalThis.location;
    else globalThis.location = previousLocation;
    if (previousFetch === undefined) delete globalThis.fetch;
    else globalThis.fetch = previousFetch;
  }
});

test("portal keeps Play and Settings without a standalone HTML download", () => {
  const portal = readFileSync(new URL("../../deploy/site/portal/index.html", import.meta.url), "utf8");
  assert.match(portal, /body \{ min-height: 100vh; background: var\(--bg\); \}/);
  assert.match(portal, /\.card\.featured \{ background: #101a3a; border-color: var\(--blue\); \}/);
  assert.doesNotMatch(portal, /body \{ min-height: 100vh; background: .*gradient\(/);
  assert.doesNotMatch(portal, /data-onefile|Download one-file HTML/);
  assert.match(portal, /data-open-settings/);
  assert.doesNotMatch(portal, /<a[^>]+>(Get the PC launcher|Locker)<\/a>/i);
  assert.doesNotMatch(page, /<a[^>]+Retrora-1\.8\.1\.html|DOWNLOAD ONE-FILE HTML/i);
});

test("portal lists every known season version and expands Season 1 by default", () => {
  const portal = readFileSync(new URL("../../deploy/site/portal/index.html", import.meta.url), "utf8");
  const portalScript = portal.match(/<script>([\s\S]*?)<\/script>/)[1];
  const groups = [...portal.matchAll(/^\s*\[(-?\d+), "([^"]+)"\],$/gm)];
  const versions = groups.flatMap(([, , list]) => list.split(" "));
  assert.equal(groups.length, 44);
  assert.equal(versions.length, 315);
  for (const version of ["0.6.5", "1.7.2", "1.8.0", "1.8.1", "28.01", "42.30"]) assert.ok(versions.includes(version), version);
  assert.match(portal, /const versions = filter === "web" \? allVersions\.filter/);
  assert.match(portal, /group\.open = g === 1/);
  assert.match(portal, /manifest\.build === version && Array\.isArray\(manifest\.files\)/);
  assert.match(portal, /manifest\.files\.every\(\(file\) => typeof file\.name === "string"/);
  assert.doesNotMatch(portal, /method: "HEAD"/);
  assert.doesNotThrow(() => new Function(portalScript));
});

test("offline matches honor personal bot settings", async () => {
  for (const difficulty of ["easy", "normal", "normal_pro", "hard", "fnc_pro", "mixed"]) {
    const { context, calls, timers, state } = setup();
    Object.assign(context.settings, { offline: true, bots: true, botCount: 7, botDifficulty: difficulty });
    const pending = context.startMatch(false);
    await new Promise(setImmediate);
    for (let i = 0; state.screen !== "match" && i < 30; i++) await tick(timers);
    await pending;
    assert.equal(calls.find(([name]) => name === "start_solo")[3], 7);
    assert.equal(calls.find(([name]) => name === "set_solo_bot_difficulty")[1], difficulty);
  }
});

function chatSetup() {
  const sockets = [];
  const timers = [];
  const elements = new Map();
  class Socket {
    static CONNECTING = 0;
    static OPEN = 1;
    constructor() { this.readyState = 0; this.handlers = {}; this.sent = []; sockets.push(this); }
    addEventListener(name, handler) { this.handlers[name] = handler; }
    send(text) { this.sent.push(JSON.parse(text)); }
    close() { this.readyState = 3; }
  }
  const context = createContext({
    state: { screen: "lobby", chatStopped: false }, auth: { user: "Player", token: async () => "token" },
    fe: { chatCommand },
    matchUrl: "wss://retrora.org/match/", WebSocket: Socket,
    document: { body: { classList: { add() {}, remove() {} } } },
    setTimeout: handler => { timers.push(handler); return timers.length; }, clearTimeout() {},
    setGlobalChatStatus() {}, addGlobalChatLine() {},
    $: id => {
      if (!elements.has(id)) elements.set(id, { value: "draft", classList: { add() {} }, setAttribute() {}, replaceChildren() { this.cleared = true; } });
      return elements.get(id);
    },
  });
  for (const name of ["connectGlobalChat", "closeGlobalChatTransport", "sendGlobalChat"]) runInContext(functionSource(name), context);
  return { context, sockets, timers, elements };
}

test("concurrent chat requests open only one authenticated socket", async () => {
  const { context, sockets } = chatSetup();
  let resolveToken;
  context.auth.token = () => new Promise(resolve => { resolveToken = resolve; });
  const pending = context.connectGlobalChat();
  await context.connectGlobalChat();
  resolveToken("token");
  await pending;
  assert.equal(sockets.length, 1);
  sockets[0].readyState = 1;
  sockets[0].handlers.open();
  assert.equal(sockets[0].sent[0].t, "chat_join");
  assert.equal(context.sendGlobalChat("unsent"), false);
  sockets[0].handlers.message({ data: JSON.stringify({ t: "welcome" }) });
  assert.equal(context.sendGlobalChat("hello"), true);
});

test("clear removes lobby chat without sending a message or interrupting a dance", () => {
  const { context, sockets, elements } = chatSetup();
  assert.equal(context.sendGlobalChat("/clear"), true);
  assert.equal(elements.get("global-chat-log").cleared, true);
  assert.equal(elements.has("match-chat-log"), false);
  assert.equal(sockets.length, 0);
});

test("offline slash commands animate without sending chat and ordinary messages keep authentication", () => {
  const { context, sockets } = chatSetup();
  const partyEmotes = [];
  context.sendPartyEmote = command => partyEmotes.push(command);
  const emoteAudio = [];
  context.gameAudio = { updateEmote: value => emoteAudio.push(value) };
  const emotes = [];
  const lines = [];
  context.state.view = { emote: command => { emotes.push(command); return true; } };
  context.addGlobalChatLine = (name, text) => lines.push({ name, text });
  assert.equal(context.sendGlobalChat("/dance"), true);
  assert.equal(context.sendGlobalChat("/ridethepony"), true);
  assert.equal(context.sendGlobalChat("/stopdance"), true);
  assert.equal(context.sendGlobalChat("/help"), true);
  assert.deepEqual(emotes, ["dance", "pony", "stop"]);
  assert.deepEqual(partyEmotes, ["dance", "pony", "stop"]);
  assert.deepEqual(emoteAudio, [undefined, undefined, undefined]);
  assert.equal(lines.length, 4);
  assert.equal(sockets.length, 0);
  assert.equal(context.sendGlobalChat("hello"), false);
  assert.match(lines.at(-1).text, /not connected/);
  const socket = new context.WebSocket();
  socket.readyState = context.WebSocket.OPEN;
  context.state.chatSocket = socket;
  context.state.chatReady = true;
  assert.equal(context.sendGlobalChat("hello"), true);
  assert.deepEqual(socket.sent, [{ t: "chat_send", text: "hello" }]);
  assert.equal(context.sendGlobalChat("/unknown"), true);
  assert.equal(socket.sent.length, 1);
});

test("lobby chat releases controls and restores its lobby focus target", () => {
  const elements = new Map();
  const typing = [];
  let resets = 0;
  const context = createContext({
    state: { screen: "lobby", view: { text_input: on => typing.push(on) }, resetTouch: () => resets++ },
    document: { body: { classList: { add() {}, remove() {} } }, pointerLockElement: true, exitPointerLock() { this.pointerLockElement = null; } },
    connectGlobalChat() {}, closeInventory() {}, setMapOpen() {},
    $: id => {
      if (!elements.has(id)) elements.set(id, { hidden: true, classList: { add() {}, remove() {} }, setAttribute() {}, removeAttribute() {}, focus() { this.focused = true; } });
      return elements.get(id);
    },
  });
  for (const name of ["dismissChatCommands", "openGlobalChat", "closeGlobalChat"]) runInContext(functionSource(name), context);
  context.openGlobalChat();
  assert.equal(context.state.unlocking, true);
  assert.equal(elements.get("global-chat-input").focused, true);
  context.closeGlobalChat();
  assert.equal(elements.get("chat-toggle").focused, true);
  assert.deepEqual(typing, [true, false]);
  assert.equal(resets, 1);
});

test("match slash commands release controls without authenticating or sending global messages", async () => {
  const { context, sockets, elements } = chatSetup();
  const typing = [];
  const emotes = [];
  context.state.screen = "match";
  context.state.chatStopped = true;
  context.state.view = { text_input: on => typing.push(on), emote: command => { emotes.push(command); return true; } };
  context.auth.token = () => { throw new Error("Match commands must not authenticate"); };
  context.closeInventory = () => {};
  context.setMapOpen = () => {};
  context.gameAudio = { updateEmote() {} };
  context.sendPartyEmote = () => {};
  const element = context.$;
  context.$ = id => {
    const value = element(id);
    value.classList.remove = () => {};
    value.removeAttribute = () => {};
    value.focus = () => { value.focused = true; };
    return value;
  };
  for (const name of ["dismissChatCommands", "openGlobalChat", "closeGlobalChat"]) runInContext(functionSource(name), context);
  context.openGlobalChat();
  await context.connectGlobalChat();
  assert.equal(elements.get("global-chat-input").focused, true);
  assert.equal(context.state.chatStopped, true);
  for (const text of ["/hoppindih", "/stopdance", "/clear", "/help"]) assert.equal(context.sendGlobalChat(text), true);
  assert.equal(context.sendGlobalChat("hello"), false);
  context.closeGlobalChat();
  assert.deepEqual(typing, [true, false]);
  assert.deepEqual(emotes, ["hoppindih", "stop"]);
  assert.equal(sockets.length, 0);
});

test("chat callbacks from a previous lobby cannot change the new connection", async () => {
  const { context, sockets, timers, elements } = chatSetup();
  await context.connectGlobalChat();
  const old = sockets[0];
  context.closeGlobalChatTransport();
  assert.equal(elements.get("global-chat-input").value, "");
  assert.equal(elements.get("global-chat-log").cleared, true);
  context.state.chatStopped = false;
  await context.connectGlobalChat();
  sockets[1].handlers.message({ data: JSON.stringify({ t: "welcome" }) });
  old.handlers.close();
  old.handlers.message({ data: JSON.stringify({ t: "error", reason: "Sign in" }) });
  assert.equal(context.state.chatSocket, sockets[1]);
  assert.equal(context.state.chatReady, true);
  assert.equal(context.state.chatStopped, false);
  assert.equal(timers.length, 0);
});

test("leaving the lobby invalidates pending chat authentication", async () => {
  const { context, sockets } = chatSetup();
  let resolveToken;
  context.auth.token = () => new Promise(resolve => { resolveToken = resolve; });
  const pending = context.connectGlobalChat();
  context.closeGlobalChatTransport();
  context.state.chatStopped = false;
  resolveToken("token");
  await pending;
  assert.equal(sockets.length, 0);
});

test("matchmaking keeps its playlist and fill stable until cancellation", () => {
  const { context, elements } = setup();
  context.$("match-type").value = "duo";
  context.readyTag(true);
  assert.equal(elements.get("match-type").disabled, true);
  assert.equal(elements.get("squad-fill").disabled, true);
  assert.ok(context.document.querySelectorAll().every(button => button.disabled));
  context.resetReady();
  assert.equal(elements.get("match-type").disabled, false);
  assert.equal(elements.get("squad-fill").disabled, false);
  assert.ok(context.document.querySelectorAll().every(button => !button.disabled));
  context.$("match-type").value = "solo";
  context.resetReady();
  assert.equal(elements.get("squad-fill").disabled, true);
});

test("concurrent account refreshes share one rotating token request", async () => {
  const previousLocal = globalThis.localStorage;
  const previousSession = globalThis.sessionStorage;
  const values = new Map([["retrora.refresh", "old-refresh"]]);
  globalThis.localStorage = { getItem: key => values.get(key), setItem: (key, value) => values.set(key, value), removeItem: key => values.delete(key) };
  globalThis.sessionStorage = { removeItem() {} };
  try {
    const auth = new Auth("https://api.retrora.org");
    let resolveRequest;
    let requests = 0;
    auth.call = () => { requests++; return new Promise(resolve => { resolveRequest = resolve; }); };
    const first = auth.refresh();
    const second = auth.refresh();
    resolveRequest({ access: "new-access", refresh: "new-refresh" });
    assert.deepEqual(await Promise.all([first, second]), ["new-access", "new-access"]);
    assert.equal(requests, 1);
    assert.equal(values.get("retrora.refresh"), "new-refresh");
    const stale = auth.refresh();
    auth.signOut();
    resolveRequest({ access: "stale-access", refresh: "stale-refresh" });
    await assert.rejects(stale, /sign-in changed/);
    assert.equal(values.has("retrora.access"), false);
  } finally {
    globalThis.localStorage = previousLocal;
    globalThis.sessionStorage = previousSession;
  }
});

test("local single-file page embeds both engines and keeps remote 1.8.1 services", {skip:!process.env.RETRORA_QA_SINGLE_FILE}, () => {
  const oneFile = readFileSync(process.env.RETRORA_QA_SINGLE_FILE, "utf8");
  assert.match(oneFile, /const embeddedEngines = \{/);
  assert.match(oneFile, /webgpu: \{ module: "data:text\/javascript;base64,/);
  assert.match(oneFile, /webgl: \{ module: "data:text\/javascript;base64,/);
  assert.match(oneFile, /https:\/\/retrora\.org\/gamefiles\/\$\{build\}\//);
  assert.match(oneFile, /https:\/\/retrora\.org\/play\/audio\//);
  assert.doesNotMatch(oneFile, /import \* as fe from "\.\/frontend\.js/);
  assert.match(oneFile, /return \{[^\n]*\bloadArt, loadFonts\b/);
  for (const html of [page, oneFile]) {
    assert.doesNotMatch(html, /<a[^>]+>Create Account<\/a>/);
    assert.doesNotMatch(html, /<a[^>]+>Download one-file HTML<\/a>/);
  }
});

test("local single-file page embeds the 1.8.1 loading art and avoids stale terrain responses", {skip:!process.env.RETRORA_QA_SINGLE_FILE}, () => {
  const oneFile = readFileSync(process.env.RETRORA_QA_SINGLE_FILE, "utf8");
  assert.match(oneFile, /data:image\/png;base64,/);
  assert.doesNotMatch(oneFile, /url\("\.\/boot-1\.8\.1\.png"\)/);
  assert.match(oneFile, /fe\.terrainDataUrls\(params, files, BUILD\)/);
  const matchResolver = oneFile.match(/^function onlineMatchUrl\([^]*?^\}/m);
  assert.ok(matchResolver);
  const context = createContext({});
  runInContext(matchResolver[0], context);
  assert.equal(context.onlineMatchUrl(new URLSearchParams(), "1.8.1", {protocol:"file:", hostname:""}), "wss://retrora.org/match/");
  assert.equal(context.onlineMatchUrl(new URLSearchParams(), "28.01", {protocol:"file:", hostname:""}), null);
});

test("terrain startup uses versioned release data with a hosted fallback", () => {
  const online = { protocol: "https:", href: "https://retrora.org/play/?release=1.8.1" };
  assert.deepEqual(terrainDataUrls(new URLSearchParams(), "/gamefiles/1.8.1/", "test123", online), [
    "https://retrora.org/play/heights-1.8.1.bin?v=test123",
    "https://retrora.org/gamefiles/1.8.1/heights-1.8.1.bin?v=test123",
  ]);
  assert.deepEqual(terrainDataUrls(new URLSearchParams(), "https://retrora.org/gamefiles/1.8.1/", "test123", { protocol: "file:", href: "file:///C:/Retrora.html" }), [
    "https://retrora.org/gamefiles/1.8.1/heights-1.8.1.bin?v=test123",
  ]);
  assert.deepEqual(terrainDataUrls(new URLSearchParams("data=http://localhost:8771/test.bin"), "/gamefiles/1.8.1/", "test123", online), ["http://localhost:8771/test.bin"]);
});

test("terrain startup tries the next source after a bad height download", async () => {
  const source = page.match(/async function startTerrainWith\(gl\) \{[\s\S]*?\n\}/)?.[0];
  assert.ok(source);
  const tried = [];
  const view = { backend: () => "WebGL2" };
  const module = { start_terrain: async (_canvas, url) => {
    tried.push(url);
    if (url === "broken") throw new Error("not a height map (no RHM1 header)");
    return view;
  } };
  const selectedRelease = { build: "1.8.1" };
  const run = new Function("loadEngine", "bootProgress", "terrainUrls", "log", "message", "selectedRelease", "buildfightPractice", `let engine; ${source}; return startTerrainWith(true);`);
  assert.equal(await run(async () => module, () => {}, ["broken", "valid"], () => {}, (error) => error.message, selectedRelease, false), view);
  assert.deepEqual(tried, ["broken", "valid"]);
  await assert.rejects(run(async () => module, () => {}, ["broken"], () => {}, (error) => error.message, selectedRelease, false), /no RHM1 header/);
});

test("touch and failed WebGPU prefer WebGL2 for mobile-ready play", async () => {
  const source = page.match(/async function startTerrain\(\) \{[\s\S]*?\n\}/)?.[0];
  assert.ok(source);
  assert.match(source, /forceGl \|\| touch \|\| !navigator\.gpu/);
  assert.match(source, /WebGPU failed, trying WebGL2/);
  assert.doesNotMatch(source, /neither WebGPU nor WebGL2/);
  const tried = [];
  const webgl = { backend: () => "WebGL2" };
  const webgpu = { backend: () => "WebGPU" };
  const replacement = {};
  const canvas = {
    cloneNode(deep) { assert.equal(deep, false); return replacement; },
    replaceWith(node) { assert.equal(node, replacement); tried.push("fresh canvas"); },
  };
  const run = (touch, forceGl, hasGpu, failGpu) => {
    const startTerrainWith = async (gl) => {
      tried.push(gl ? "gl" : "gpu");
      if (!gl && failGpu) throw new Error("adapter lost");
      return gl ? webgl : webgpu;
    };
    const log = () => {};
    const message = (error) => error.message;
    const navigator = { gpu: hasGpu ? {} : undefined };
    return new Function("forceGl", "touch", "navigator", "startTerrainWith", "log", "message", "$", `${source}; return startTerrain();`)(
      forceGl, touch, navigator, startTerrainWith, log, message, id => { assert.equal(id, "view"); return canvas; }
    );
  };
  tried.length = 0;
  assert.equal((await run(true, false, true, false)).backend(), "WebGL2");
  assert.deepEqual(tried, ["gl"]);
  tried.length = 0;
  assert.equal((await run(false, false, true, true)).backend(), "WebGL2");
  assert.deepEqual(tried, ["gpu", "fresh canvas", "gl"]);
  tried.length = 0;
  assert.equal((await run(false, false, true, false)).backend(), "WebGPU");
  assert.deepEqual(tried, ["gpu"]);
});

test("release packaging includes a valid height map", () => {
  for (const name of ["heights-1.8.1.bin"]) {
    const bytes = readFileSync(new URL(`../../data/${name}`, import.meta.url));
    assert.equal(bytes.subarray(0, 4).toString(), "RHM1", name);
    assert.equal(bytes.length, 24 + bytes.readUInt32LE(16) * bytes.readUInt32LE(20) * 4, name);
  }
});

test("locker shows cosmetic cards and applies selections to the game", () => {
  assert.doesNotMatch(page, /<select id="locker-(outfit|pickaxe|glider)"/);
  assert.match(page, /Renegade Raider/);
  assert.match(page, /Skull Trooper/);
  assert.match(page, /state\.view\?\.set_loadout/);
  assert.match(page, /const RENDERABLE_COSMETICS = \{/);
  assert.match(page, /outfit: new Set\(\["AthenaCharacter:CID_005_Athena_Commando_M_Default"\]\)/);
  assert.match(page, /pickaxe: new Set\(\["AthenaPickaxe:DefaultPickaxe"\]\)/);
  assert.match(page, /glider: new Set\(\["AthenaGlider:DefaultGlider"\]\)/);
  assert.match(page, /function hasRenderableCosmetic\(slot, template\)/);
  assert.match(page, /model is not available in the 1\.8\.1 Webport assets/);
  assert.match(page, /choice\.disabled/);
  assert.match(page, /This item cannot be equipped/);
  assert.match(page, /choice\.disabled = assetBlocked/);
  for (const id of ["CID_028_Athena_Commando_F", "CID_030_Athena_Commando_M_Halloween", "Pickaxe_Flamingo", "HalloweenScythe"]) {
    const icon = readFileSync(new URL(`../cosmetics/${id}.png`, import.meta.url));
    assert.equal(icon.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
  }
});

test("1.8.1 audio includes the full Opus lobby track and browser-ready effects", () => {
  for (const file of ["lobby", "ui", "bus", "drop", "glider", "glider_close", "footstep", "rifle", "pickaxe", "build", "storm", "victory"]) {
    const bytes = readFileSync(new URL(`../audio/${file}.ogg`, import.meta.url));
    assert.equal(bytes.subarray(0, 4).toString("ascii"), "OggS", file);
    assert.ok(bytes.length > 1000, file);
    assert.ok(bytes.includes(Buffer.from(file === "lobby" ? "OpusHead" : "vorbis")), file);
    if (file === "lobby") assert.ok(bytes.length > 2_000_000);
  }
});

test("the admin panel permits offline tools and requires both online admin identities", () => {
  for (const accountAdmin of [false, true]) for (const matchAdmin of [false, true]) {
    assert.equal(canUseMatchTools(true, false, accountAdmin, matchAdmin), true);
    assert.equal(canUseMatchTools(true, true, accountAdmin, matchAdmin), accountAdmin && matchAdmin);
    assert.equal(canUseMatchTools(false, false, accountAdmin, matchAdmin), false);
  }
  for (const path of ["../index.html", "../../deploy/site/play/index.html"]) {
    const gamePage = readFileSync(new URL(path, import.meta.url), "utf8");
    assert.match(gamePage, /\["aimbot", "Admin aim assist \(enemies, 15° cone\)"\]/);
    assert.match(gamePage, gamePage.includes("function canOpenMatchTools()") ? /if \(!canOpenMatchTools\(\) \|\| state\.screen !== "match"/ : /if \(!auth\.admin \|\| state\.screen !== "match"/);
    assert.match(gamePage, /let adminKey = "Insert"/);
    assert.match(gamePage, /adminKey = s\.admin_panel_code/);
    assert.match(gamePage, /\/api\/v1\/game\/client-settings/);
    assert.match(gamePage, gamePage.includes("function canOpenMatchTools()") ? /if \(e\.code !== adminKey \|\| !canOpenMatchTools\(\)\) return/ : /if \(e\.code !== adminKey \|\| !auth\.admin\) return/);
  }
  const source = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  assert.match(source, /let adminKey = "Insert"/);
  assert.match(source, /adminKey = s\.admin_panel_code/);
  assert.doesNotMatch(source, /m-admin/);
});

test("match phase, movement, combat and victory state produce audio events", () => {
  const oscillators = [];
  const assets = [];
  const paused = [];
  class FakeAudio {
    constructor(src) { this.src = src; assets.push(src); }
    play() { return Promise.resolve(); }
    pause() { paused.push(this.src); }
  }
  class FakeAudioContext {
    currentTime = 0;
    state = "running";
    destination = {};
    createOscillator() {
      const node = { frequency: { setValueAtTime() {}, exponentialRampToValueAtTime() {} }, connect() {}, start() {}, stop() {} };
      oscillators.push(node);
      return node;
    }
    createGain() {
      return { gain: { setValueAtTime() {}, exponentialRampToValueAtTime() {} }, connect() {} };
    }
  }
  const previous = globalThis.AudioContext;
  const previousAudio = globalThis.Audio;
  globalThis.AudioContext = FakeAudioContext;
  globalThis.Audio = FakeAudio;
  try {
    const audio = new GameAudio();
    audio.unlock();
    audio.update("match", { phase: "bus", weapon: "Pickaxe", harvest_swings: 0, loaded: null, health: 100, materials: [20, 20, 20], pos: [0, 0], storm: null, ended: null }, 0);
    audio.update("match", { phase: "skydive", weapon: "Pickaxe", harvest_swings: 1, hit: true, loaded: null, health: 90, materials: [10, 20, 20], pos: [20, 0], storm: null, ended: null }, 1);
    audio.update("match", { phase: "glide", weapon: "Assault Rifle", slot: 1, loaded: 9, health: 90, materials: [10, 20, 20], pos: [40, 0], storm: null, ended: null }, 1.5);
    audio.update("match", { phase: "ground", grounded: true, weapon: "Assault Rifle", slot: 1, loaded: 8, health: 90, materials: [15, 20, 20], pos: [60, 0], storm: null, ended: null, break_events: 0 }, 2);
    audio.update("match", { phase: "ground", grounded: true, loaded: 9, health: 90, materials: [15, 20, 20], pos: [80, 0], storm: null, ended: { won: true }, break_events: 1 }, 3);
    assert.ok(assets.some(src => src.endsWith("/llama_break.ogg")));
    for (const phase of ["glide", "skydive", "glide", "ground"]) audio.update("match", { phase }, 4);
    assert.equal(assets.filter(src => src.endsWith("/drop.ogg")).length, 1);
    audio.update("lobby", null, 5);
    audio.update("match", { phase: "bus" }, 5.5);
    const beforeSecondDrop = assets.filter(src => src.endsWith("/drop.ogg")).length;
    audio.update("match", { phase: "skydive" }, 6);
    assert.equal(assets.filter(src => src.endsWith("/drop.ogg")).length, beforeSecondDrop + 1);
    const beforeSkydiveJump = assets.filter(src => src.endsWith("/jump.ogg")).length;
    audio.update("match", { phase: "skydive", jump_events: 2 }, 6.5);
    assert.equal(assets.filter(src => src.endsWith("/jump.ogg")).length, beforeSkydiveJump);
    assert.ok(paused.filter(src => src.endsWith("/bus.ogg")).length >= 1);
    for (const [weapon, sound] of [["Pump Shotgun", "pump_shotgun"], ["Tactical Shotgun", "tactical_shotgun"], ["Pistol", "pistol"], ["Submachine Gun", "submachine_gun"], ["Revolver", "revolver"], ["Bandage", null]]) {
      audio.update("match", { phase: "ground", weapon, slot: 1, loaded: 4 }, 5);
      const before = assets.length;
      audio.update("match", { phase: "ground", weapon, slot: 1, loaded: 3 }, 6);
      assert.deepEqual(assets.slice(before).map(src => src.split("/").pop()), sound ? [sound + ".ogg"] : []);
    }
    assert.ok(assets.length >= 7);
    for (const file of ["bus.ogg", "drop.ogg", "glider.ogg", "rifle.ogg", "build.ogg", "pickaxe.ogg", "footstep.ogg", "victory.ogg"]) assert.ok(assets.some(src => src.endsWith(file)), file);
    for (const phase of ["warmup", "ground"]) {
      const movementAudio = new GameAudio();
      const before = assets.length;
      movementAudio.update("match", { phase, grounded: true, jump_events: 0, land_events: 0, pos: [0, 0] }, 10);
      movementAudio.update("match", { phase, grounded: false, jump_events: 1, land_events: 0, pos: [20, 0] }, 11);
      movementAudio.update("match", { phase, grounded: false, jump_events: 1, land_events: 0, pos: [40, 0] }, 12);
      movementAudio.update("match", { phase, grounded: true, jump_events: 1, land_events: 1, pos: [60, 0] }, 13);
      movementAudio.update("match", { phase, grounded: true, jump_events: 1, land_events: 1, pos: [80, 0] }, 14);
      assert.deepEqual(assets.slice(before).map(src => src.split("/").pop()), ["jump.ogg", "land.ogg", "footstep.ogg"]);
    }
    const beforeFirstSample = assets.length;
    const firstSampleAudio = new GameAudio();
    firstSampleAudio.update("match", { phase: "warmup", jump_events: 1, land_events: 0 });
    assert.deepEqual(assets.slice(beforeFirstSample).map(src => src.split("/").pop()), ["jump.ogg"]);
  } finally {
    if (previous) globalThis.AudioContext = previous;
    else delete globalThis.AudioContext;
    if (previousAudio) globalThis.Audio = previousAudio;
    else delete globalThis.Audio;
  }
});

test("the hosted page keeps its same-origin pak path and accepts an explicit local override", () => {
  assert.equal(pakFilesBase(new URLSearchParams(), { protocol: "https:" }), "/gamefiles/1.8.1/");
  assert.equal(pakFilesBase(new URLSearchParams(), { protocol: "http:", hostname: "127.0.0.1" }), "https://retrora.org/gamefiles/1.8.1/");
  assert.equal(pakFilesBase(new URLSearchParams("files=http://localhost:8771/1.8.1/"), { protocol: "http:" }), "http://localhost:8771/1.8.1/");
});

test("1.8.1 uses same-origin mirrored assets on Retrora lol while preserving explicit sources and other releases", () => {
  for (const hostname of ["retrora.lol", "www.retrora.lol"]) {
    const pageLocation = { protocol: "https:", hostname };
    assert.equal(pakFilesBase(new URLSearchParams(), pageLocation), "/gamefiles/1.8.1/");
    assert.equal(pakFilesBase(new URLSearchParams("files=/custom/"), pageLocation), "/custom/");
    assert.equal(pakFilesBase(new URLSearchParams("release=28.01"), pageLocation), "/gamefiles/28.01/");
  }
  for (const hostname of ["retrora.org", "retrora.lol.example", "example.com"]) assert.equal(pakFilesBase(new URLSearchParams(), { protocol: "https:", hostname }), "/gamefiles/1.8.1/");
});

function functionSource(name) {
  const start = script.search(new RegExp(`(?:async )?function ${name}\\(`));
  assert.ok(start >= 0, `Missing function ${name}`);
  const end = script.indexOf("\n}", start) + 2;
  return script.slice(start, end);
}

test("account Locker prevents unowned choices from being equipped or saved", async () => {
  const options = [];
  const status = { textContent: "" };
  const context = createContext({
    lockerServiceAvailable: true,
    state: { loadout: { outfit: "outfit-paid" }, locker: { free: [{ template: "outfit-free" }], owned: [], granted: [{ base: "outfit-granted" }] } },
    auth: { user: "Alice", call: () => { throw new Error("An unowned selection reached the account service"); } },
    LOCKER_SLOTS: [["outfit", "Outfit"]],
    LOCKER_ITEMS: [{ kind: "outfit", template: "outfit-paid", name: "Paid" }, { kind: "outfit", template: "outfit-free", name: "Free" }],
    $: id => id === "locker-selection-status" ? status : id === "locker-options" ? { classList: { toggle() {} }, replaceChildren() {}, append(node) { options.push(node); } } : { classList: { remove() {}, toggle() {} }, setAttribute() {}, scrollIntoView() {} },
    document: { createElement: () => ({ dataset: {}, setAttribute() {}, append() {} }), createTextNode: text => text },
    Image: function() {},
    performance,
    lockerIcon: template => template,
    hasRenderableCosmetic: () => true,
  });
  for (const name of ["ownsLockerCosmetic", "openLocker", "saveLocker", "activateLockerChoice"]) runInContext(functionSource(name), context);
  assert.equal(context.ownsLockerCosmetic("outfit-granted"), true);
  context.openLocker("outfit", "Outfit");
  assert.equal(options[1].disabled, true);
  assert.equal(options[2].disabled, false);
  options[1].onclick({detail:1});
  await context.saveLocker("outfit", "outfit-paid");
  assert.match(status.textContent, /cannot be equipped/);
});

test("a stale banner failure cannot evict the current source's banner", async () => {
  const pending = [];
  const icons = [];
  const state = { source: {}, bannerImages: new Map() };
  const context = createContext({
    state,
    auth: { user: "Tester" },
    engine: {},
    LOCKER_ITEMS: [{ kind: "banner", template: "flag", asset: "/game/flag" }],
    fe: { cosmeticMedia: () => new Promise((resolve, reject) => pending.push({ resolve, reject })) },
    URL: { createObjectURL: blob => blob },
    document: { documentElement: { style: { setProperty: (_, value) => icons.push(value) } } },
  });
  runInContext(functionSource("bannerImage"), context);
  runInContext(functionSource("applyBanner"), context);
  const old = context.applyBanner("flag");
  state.source = {};
  state.bannerImages = new Map();
  const current = context.applyBanner("flag");
  const cached = state.bannerImages.get("/game/flag");
  pending[0].reject(new Error("Old source closed"));
  await old;
  assert.equal(state.bannerImages.get("/game/flag"), cached);
  pending[1].resolve("blob:current");
  await current;
  assert.deepEqual(icons, ['url("blob:current")']);
});

test("banner colours use validated original values and clear the previous account selection", () => {
  const properties = {};
  const context = createContext({
    state: {},
    LOCKER_ITEMS: [{ kind: "bannercolor", template: "red", primary: "#d40000ff", secondary: "#830000ff" }, { kind: "bannercolor", template: "invalid", primary: "url(https://example.com)", secondary: "#830000ff" }],
    document: { documentElement: { style: { setProperty(name, value) { properties[name] = value; }, removeProperty(name) { delete properties[name]; } } } },
  });
  runInContext(functionSource("hasRenderableCosmetic"), context);
  runInContext(functionSource("applyBannerColor"), context);
  context.applyBannerColor("red");
  assert.equal(properties["--banner-primary"], "#d40000ff");
  assert.equal(properties["--banner-secondary"], "#830000ff");
  context.applyBannerColor("invalid");
  assert.deepEqual(properties, {});
  context.applyBannerColor("red");
  context.applyBannerColor("");
  assert.deepEqual(properties, {});
});

test("controller cancel opens the portrait menu without editing the paused building", () => {
  const calls = [];
  const gp = { index: 0, id: "standard", axes: [1, 0, 0, 0], buttons: Array.from({ length: 17 }, (_, index) => ({ value: index === 1 ? 1 : 0 })) };
  const state = { screen: "match", orientationBlocked: true, hud: { editing: true }, padIdentity: "0:standard", padWas: Array(17).fill(false), padEditBlocked: new Set(), view: { clear_pad() { calls.push("clear"); }, set_pad() { calls.push("play"); } } };
  const context = createContext({ state, touch: true, fe: { connectedGamepad: () => gp }, $: () => ({ classList: { contains: () => false } }), document: { activeElement: null, hasFocus: () => true }, setInput() {}, menuPad: { step: () => ({ back: true }) }, activeLayer: () => ({ contains: () => false }), goBack() { calls.push("back"); }, triggerKey(code) { calls.push(code); } });
  runInContext(functionSource("pollPad"), context);
  context.pollPad(100);
  assert.deepEqual(calls, ["clear", "back"]);
});

test("controller edit waits for the placement trigger to be released and clears it on disconnect", () => {
  const calls = [];
  const buttons = Array.from({ length: 17 }, () => ({ value: 0 }));
  let gp = { index: 0, id: "standard", axes: [0, 0, 0, 0], buttons };
  const state = { screen: "match", hud: { editing: true }, input: "pad", padIdentity: "0:standard", padWas: Array(17).fill(false), padEditBlocked: new Set(), view: { clear_pad() { calls.push("clear"); }, set_pad(axes, values) { calls.push(values[7]); } } };
  const context = createContext({ state, touch: false, fe: { connectedGamepad: () => gp }, document: { hasFocus: () => true }, setInput(mode) { calls.push(mode); }, menuPad: { reset() {} }, activeLayer: () => null });
  runInContext(functionSource("resetPad"), context);
  runInContext(functionSource("pollPad"), context);
  for (const value of [1, 1, 0, 1]) {
    buttons[7].value = value;
    context.pollPad(100);
  }
  gp = null;
  context.pollPad(200);
  assert.deepEqual(calls, ["pad", 0, 0, 0, "pad", 1, "clear", "kbm"]);
});

test("portrait phone play pauses controls, preserves menus and resumes only in landscape", () => {
  const calls = [];
  const nodes = new Map();
  const get = id => {
    if (!nodes.has(id)) nodes.set(id, { classList: { toggle: (...args) => calls.push([id, ...args]), remove() {} }, focus() { calls.push(["focus", id]); } });
    return nodes.get(id);
  };
  const previous = { isConnected: true, focus() { calls.push(["restore-focus"]); } };
  const state = { screen: "lobby", resetTouch() { calls.push(["reset"]); }, view: { clear_pad() { calls.push(["clear"]); }, text_input(value) { calls.push(["typing", value]); }, pause(value) { calls.push(["pause", value]); } } };
  const window = { innerWidth: 390, innerHeight: 844 };
  const context = createContext({ state, window, touch: true, $: get, document: { activeElement: previous, body: { classList: { toggle() {} } } }, activeLayer: () => state.menu ? {} : state.orientationBlocked ? get("phone-rotate") : null, teamVoice: { setTalking(value) { calls.push(["talking", value]); } } });
  runInContext(functionSource("updatePhoneOrientation"), context);
  context.updatePhoneOrientation();
  assert.equal(calls.length, 0);
  state.screen = "match";
  context.updatePhoneOrientation();
  assert.equal(state.orientationBlocked, true);
  assert.ok(calls.some(value => value[0] === "pause" && value[1] === true));
  assert.ok(calls.some(value => value[0] === "typing" && value[1] === true));
  assert.ok(calls.some(value => value[0] === "clear"));
  const count = calls.length;
  context.updatePhoneOrientation();
  assert.equal(calls.length, count);
  state.menu = true;
  context.updatePhoneOrientation();
  assert.equal(state.orientationBlocked, false);
  assert.equal(calls.some(value => value[0] === "pause" && value[1] === false), false);
  state.menu = false;
  context.updatePhoneOrientation();
  window.innerWidth = 844;
  window.innerHeight = 390;
  context.updatePhoneOrientation();
  assert.equal(state.orientationBlocked, false);
  assert.ok(calls.some(value => value[0] === "pause" && value[1] === false));
  assert.ok(calls.some(value => value[0] === "restore-focus"));
  window.innerWidth = 768;
  window.innerHeight = 1024;
  context.updatePhoneOrientation();
  assert.equal(state.orientationBlocked, false);
});

test("phone viewport follows rotation and the keyboard while cancelling interrupted touch input", () => {
  const properties = {};
  const events = {};
  let resets = 0;
  const viewport = { width: 390, height: 844, scale: 1, offsetLeft: 0, offsetTop: 0, addEventListener(name, action) { events[`visual-${name}`] = action; } };
  const window = { innerWidth: 390, innerHeight: 844, visualViewport: viewport, addEventListener(name, action) { events[name] = action; } };
  const context = createContext({ window, updatePhoneOrientation() {}, document: { documentElement: { style: { setProperty(name, value) { properties[name] = value; } } } }, state: { resetTouch() { resets++; } } });
  runInContext(functionSource("wireViewport"), context);
  context.wireViewport();
  assert.equal(properties["--app-width"], "390px");
  assert.equal(properties["--app-height"], "844px");
  events.resize();
  assert.equal(resets, 1);
  viewport.height = 430;
  viewport.offsetTop = 44;
  events["visual-resize"]();
  assert.equal(properties["--app-height"], "430px");
  assert.equal(properties["--app-top"], "44px");
  viewport.width = window.innerWidth = 844;
  viewport.height = window.innerHeight = 390;
  viewport.offsetTop = 0;
  events.orientationchange();
  assert.equal(properties["--app-width"], "844px");
  assert.equal(properties["--app-height"], "390px");
  assert.equal(resets, 3);
  viewport.scale = 2;
  viewport.width = 422;
  events["visual-resize"]();
  assert.equal(properties["--app-width"], "844px");
});

test("repeatable visual inspection accepts only bounded finite camera positions in fly mode", () => {
  const calls = [];
  const context = createContext({ params: new URLSearchParams(), flyMode: true, Number, Math });
  runInContext(functionSource("applyFlyCamera"), context);
  const view = { set_camera(...values) { calls.push(values); } };
  for (const camera of ["0,0,Infinity,0,0", "0,0,0,0", "0,0,0,,0", "1000001,0,0,0,0"]) {
    context.params.set("camera", camera);
    context.applyFlyCamera(view);
  }
  assert.equal(calls.length, 0);
  context.params.set("camera", "-60000,-25750,9000,-10,-90");
  context.applyFlyCamera(view);
  assert.deepEqual(calls[0], [-60000, -25750, 9000, 350, -89]);
  context.flyMode = false;
  context.applyFlyCamera(view);
  assert.equal(calls.length, 1);
});

test("terrain materials use bounded original textures and retain successful layers after one fails", async () => {
  const uploads = [];
  const errors = [];
  const limits = [];
  const context = createContext({
    settings: { quality: "low" },
    engine: { texture_rgba_max(header, uexp, ubulk, size) {
      limits.push(size);
      const texture = new Uint8Array(12);
      const dimensions = new DataView(texture.buffer);
      dimensions.setUint32(0, 1, true);
      dimensions.setUint32(4, 1, true);
      texture.set([128, 128, 255, 255], 8);
      return texture;
    } },
    DataView, Uint8Array,
    log: text => errors.push(text),
    message: error => error.message,
  });
  runInContext(functionSource("loadTerrainMaterials"), context);
  const source = { async package(path) {
    if (path.endsWith("t_grasslands_n")) throw new Error("Temporary cache failure");
    return [new Uint8Array([1]), new Uint8Array(), new Uint8Array()];
  } };
  const view = { set_ground_layer(layer, pixels, width, height) { uploads.push({ layer, width, height, pixels: Array.from(pixels) }); } };
  await context.loadTerrainMaterials(view, source);
  assert.deepEqual(uploads.map(upload => upload.layer).sort(), [1, 3]);
  assert.deepEqual(limits, [512, 512]);
  assert.equal(errors.length, 1);
  assert.match(errors[0], /Temporary cache failure/);
  assert.deepEqual(uploads[0].pixels, [128, 128, 255, 255]);
  context.settings.quality = "high";
  await context.loadTerrainMaterials(view, source);
  assert.deepEqual(limits.slice(2), [1024, 1024]);
});

test("News loads the server board and keeps card text out of HTML", async () => {
  const elements = new Map();
  const requests = [];
  const node = tag => ({ tag, children: [], classList: { add() {}, remove() {} }, append(...children) { this.children.push(...children); }, replaceChildren() { this.children = []; }, focus() {}, get childElementCount() { return this.children.length; } });
  const context = createContext({
    URL,
    params: new URLSearchParams(),
    location: { protocol: "https:" },
    auth: { api: "https://api.retrora.org" },
    document: { createElement: node },
    $: id => { if (!elements.has(id)) elements.set(id, node(id)); return elements.get(id); },
    fetch: async path => { requests.push(path); return { ok: true, json: async () => ({ News: [{ Title: "<b>Event</b>", Body: "Play today", Image: "https://content.retrora.org/content/images/news-0.png" }] }) }; },
    message: error => error.message,
  });
  runInContext(functionSource("newsEndpoint"), context);
  runInContext(functionSource("newsImage"), context);
  runInContext(functionSource("openNews"), context);
  await context.openNews();
  const card = elements.get("news-list").children[0];
  assert.equal(card.children[0].src, "/play/api/news/images/news-0.png");
  assert.equal(card.children[1].textContent, "<b>Event</b>");
  assert.equal(card.children[2].textContent, "Play today");
  assert.equal(context.newsImage("https://other.example/content/images/news-0.png"), "/play/api/news/images/news-0.png");
  assert.equal(requests[0], "/play/api/news");
  context.params.set("api", "http://127.0.0.1:8792");
  context.auth.api = "http://127.0.0.1:8792";
  await context.openNews();
  assert.equal(requests[1], "http://127.0.0.1:8792/api/v1/game/news");
  assert.equal(context.newsImage("https://content.retrora.org/content/images/news-0.png"), "http://127.0.0.1:8792/api/v1/game/news/images/news-0.png");
  context.params.delete("api");
  context.location.protocol = "file:";
  context.auth.api = "https://api.retrora.org";
  assert.equal(context.newsEndpoint(), "https://api.retrora.org/api/v1/game/news");
});

test("Item Shop loads the signed-in account catalog, wallet and ownership state", async () => {
  const elements = new Map();
  const node = tag => ({ tag, children: [], attributes: { title: "Previous request failed" }, classList: { add() {}, remove() {}, contains() { return hidden; } }, append(...children) { this.children.push(...children); }, replaceChildren() { this.children = []; }, addEventListener() {}, setAttribute(name, value) { this.attributes[name] = value; }, removeAttribute(name) { delete this.attributes[name]; } });
  const calls = [];
  const timers = [];
  let hidden = false;
  const storefronts = [
    { name: "BRWeeklyStorefront", catalogEntries: [
      { offerId: "offer-renegade", title: "Renegade Raider", metaInfo: [{ key: "Rarity", value: "Rare" }], prices: [{ finalPrice: 1500 }], itemGrants: [{ templateId: "AthenaCharacter:CID_028_Athena_Commando_F" }] },
      { offerId: "offer-skull", title: "Skull Trooper", prices: [{ finalPrice: 1500 }], itemGrants: [{ templateId: "AthenaCharacter:CID_030_Athena_Commando_M_Halloween" }] },
    ] },
    { name: "BRDailyStorefront", catalogEntries: [] },
  ];
  const context = createContext({
    state: { screen: "lobby" },
    fe: { shopRotationLabels },
    setTimeout(callback, delay) { timers.push({ callback, delay }); return timers.length; },
    clearTimeout() {},
    document: { createElement: node, createTextNode: text => ({ textContent: text }) },
    $: id => { if (!elements.has(id)) elements.set(id, node(id)); return elements.get(id); },
    auth: { user: "player", token: async () => "account-token", call: async (path, options) => { calls.push({ path, options }); return { storefronts, balance: 2800, owned_templates: ["athenacharacter:cid_030_athena_commando_m_halloween"] }; } },
    lockerIcon: template => `/cosmetics/${template.split(":")[1]}.png`,
    refreshWallet() {},
    message: error => error.message,
    element: (tag, text, className) => ({ tag, textContent: text, className }),
    openShopPurchase() {},
    selectedRelease: { build: "1.8.1" },
  });
  runInContext(functionSource("renderShop"), context);
  await context.renderShop();
  const card = elements.get("shop-weekly").children[0];
  assert.equal(card.children[0].src, "/cosmetics/CID_028_Athena_Commando_F.png");
  assert.equal(card.children[1].textContent, "Renegade Raider");
  assert.equal(card.children[2].children[1].textContent, "1,500");
  assert.equal(card.children[3].disabled, false);
  assert.equal(elements.get("shop-weekly").children[1].children[3].disabled, true);
  assert.equal(elements.get("shop-weekly").children[1].children[2].textContent, "Owned");
  assert.match(elements.get("shop-daily-reset").textContent, /^\d{2}:\d{2}:\d{2}$/);
  assert.equal(elements.get("wallet-value").textContent, "2,800");
  assert.equal(elements.get("wallet-value").attributes["aria-label"], "2,800 V-Bucks");
  assert.equal(elements.get("wallet-value").attributes.title, undefined);
  assert.equal(calls[0].path, "/api/v1/game/item-shop");
  assert.equal(calls[0].options.headers.authorization, "Bearer account-token");
  assert.equal(elements.get("shop-status").textContent, "");
  assert.equal(timers[0].delay, 60000);
  timers[0].callback();
  await new Promise(setImmediate);
  assert.equal(calls.length, 2);
  hidden = true;
  timers[1].callback();
  await new Promise(setImmediate);
  assert.equal(calls.length, 2);
});

test("reopening the account Locker reloads current ownership without using the local catalog on failure", async () => {
  const status = {};
  let calls = 0;
  const context = createContext({
    auth: { user: "Account", token: async () => "test", call: async () => { calls++; return { owned: [{ template: "item-" + calls }], free: [], granted: [], loadout: {} }; } },
    state: { locker: { owned: [] }, loadout: {} },
    lockerServiceAvailable: true,
    $: () => status,
    applyLoadout() {}, renderLocker() {},
  });
  runInContext(functionSource("loadLocker"), context);
  await context.loadLocker();
  await context.loadLocker();
  assert.equal(calls, 2);
  assert.equal(context.state.locker.owned[0].template, "item-2");
  context.auth.call = async () => { throw new Error("Failed to fetch"); };
  await context.loadLocker();
  assert.equal(status.textContent, "Failed to fetch");
  assert.equal(context.state.locker.owned[0].template, "item-2");
});

test("Item Shop keeps the Windows weekly and daily card proportions", () => {
  assert.match(page, /\.market-sections\s*\{[^}]*grid-template-columns:\s*1\.47fr 1fr/s);
  assert.match(page, /\.market-grid\.weekly \.market-offer\s*\{[^}]*min-height:\s*507px/s);
  assert.match(page, /\.market-grid\.daily \.market-offer\s*\{[^}]*min-height:\s*244px/s);
  assert.match(page, /\.market-price\s*\{[^}]*background:\s*#091b43/s);
});

test("reference lobby tabs open their matching screen without removed season fields", () => {
  const elements = new Map();
  const tabs = ["play", "locker", "shop", "season", "stats", "leaderboard", "store"].map(tab => ({ dataset: { tab }, classList: { toggle(_, value) { this.on = value; } } }));
  let lockerLoads = 0;
  let previewPauses = 0;
  const storeViews = [];
  const context = createContext({
    gameAudio: { preview: { pause() { previewPauses++; } } },
    document: { querySelectorAll: selector => selector === ".tab" ? tabs : [] },
    state: { career: { matches: 2, wins: 1, kills: 7 }, view: { set_lobby_store: enabled => storeViews.push(enabled) } },
    auth: { user: "Tester" },
    loadLocker: () => { lockerLoads++; },
    renderShop: () => {},
    renderStats: () => {},
    renderStore: () => {},
    $: id => {
      if (!elements.has(id)) elements.set(id, { textContent: "", classList: { toggle(token, force) { this.hidden = force === undefined ? token : force; } } });
      return elements.get(id);
    },
  });
  runInContext(functionSource("lobbyTab"), context);
  for (const name of ["play", "locker", "shop", "season", "stats", "leaderboard", "store"]) {
    assert.doesNotThrow(() => context.lobbyTab(name), name);
    assert.equal(tabs.find(tab => tab.dataset.tab === name).classList.on, true, name);
    assert.equal(elements.get("tab-play").classList.hidden, name !== "play", name);
    if (name !== "play") assert.equal(elements.get(name + "-card").classList.hidden, false, name);
  }
  assert.equal(lockerLoads, 1);
  assert.equal(previewPauses, 6);
  assert.deepEqual(storeViews, [false, false, true, true, false, false, true]);
});



function setup() {
  const calls = [];
  const timers = [];
  const elements = new Map();
  const playlistButtons = ["match-type", "match-type", "squad-fill", "squad-fill"].map(cycle => ({ dataset: { cycle }, disabled: false }));
  const state = {
    screen: "lobby", career: { matches: 0 }, timings: {},
    view: Object.fromEntries(["leave_online", "leave_solo", "clear_pad", "start_online", "start_solo", "set_solo_bot_difficulty", "pause", "text_input"].map(name => [name, (...args) => calls.push([name, ...args])])),
  };
  state.view.online_status = () => JSON.stringify({ state: "connecting" });
  const context = createContext({
    selectedRelease: { build: "1.8.1" },
    // `startMatch` reads this module-level const from `index.html`; the harness evals functions in
    // isolation, so it has to be supplied here or every `startMatch` test throws
    // `ReferenceError: isCh5Release is not defined`.
    isCh5Release: false, isCh2Release: false, isCustomIsland: false,
    buildfightPractice: false,
    zeroBuildMode: false,
    state, calls, matchUrl: "ws://localhost:7791/", botCount: 24, stormSpeed: 1, settings: { region: "europe", offline: false, bots: true, botCount: 24, botDifficulty: "mixed" },
    teamVoice: { stop: () => calls.push(["stop_voice"]) },
    partyQueueAllowed: true, partyPreparation: null, partyState: { party: null },
    document: { querySelector: () => null, querySelectorAll: () => playlistButtons },
    params: new URLSearchParams(), fe: { isLocal: () => true }, auth: { user: "Tester", token: async () => "test-token", call: async () => ({ bots: true, bot_count: 24 }) },
    performance: { now: () => context.now }, now: 0,
    setTimeout: (resolve, delay) => timers.push(() => { context.now += delay; resolve(); }),
    $: id => {
      if (!elements.has(id)) elements.set(id, { textContent: "", value: id === "match-type" ? "solo" : id === "squad-fill" ? "off" : "", classList: { add() {}, remove() {}, toggle() {} } });
      return elements.get(id);
    },
    matchmaking() {}, closeAdmin() {}, closeInventory() {}, setMapOpen() {}, applySettings() {}, progress() {}, prepareMatchArt() {}, tip: () => "",
    lockPointer: () => calls.push(["lockPointer"]),
    show: screen => { state.screen = screen; },
  });
  for (const name of ["syncPlaylistSelectors", "readyTag", "resetReady", "cancelReady", "prepareWorldAssets", "findOnlineMatch", "readyUp", "renderSpectator", "showMatchLoadError", "startMatch", "leaveMatch"]) runInContext(functionSource(name), context);
  return { context, calls, state, timers, elements };
}

async function tick(timers) {
  assert.ok(timers.length, "Expected a pending timer");
  timers.shift()();
  await Promise.resolve();
  await Promise.resolve();
}

test("spectating follows survivor HUD changes and returns to the result without counting rewards twice", () => {
  const elements = new Map();
  let focused = null;
  const node = id => {
    if (!elements.has(id)) {
      const classes = new Set();
      elements.set(id, { textContent: "", style: {}, attributes: {}, setAttribute(name, value) { this.attributes[name] = value; }, replaceChildren(...children) { this.textContent = children.map(child => typeof child === "string" ? child : child.textContent || "").join(""); }, focus() { focused = id; }, classList: { add(name) { classes.add(name); }, remove(name) { classes.delete(name); }, contains: name => classes.has(name), toggle(name, on) { if (on) classes.add(name); else classes.delete(name); } } });
    }
    return elements.get(id);
  };
  const pauses = [];
  const state = { ended: false, wasStw: false, career: { kills: 0, wins: 0 }, timings: {}, view: { pause: on => pauses.push(on), text_input() {} } };
  const context = createContext({ state, $: node, fe: { weaponAmmoHud }, document: { pointerLockElement: null, body: { classList: { toggle() {} } } }, updatePhoneOrientation() {}, closeMenu() {}, closeAdmin() {}, closeInventory() {}, setMapOpen() {}, performance: { now: () => 100 } });
  for (const name of ["renderSpectator", "startSpectating", "resultTitle", "showEnd"]) runInContext(functionSource(name), context);
  const result = { won: false, by: "Survivor", place: 3, kills: 2 };
  state.hud = { ended: result, kills: 2, health: 0, spectating: { name: "Survivor", health: 75, shield: 25, pos: [100, 200, 300] } };
  context.showEnd(result);
  context.renderSpectator(state.hud);
  assert.equal(node("e-spectate").classList.contains("hidden"), false);
  context.startSpectating();
  assert.equal(state.spectating, true);
  assert.equal(node("end").classList.contains("hidden"), true);
  assert.equal(node("spectator-panel").classList.contains("hidden"), false);
  assert.equal(node("weapons").classList.contains("hidden"), true);
  assert.equal(node("crosshair").classList.contains("hidden"), true);
  assert.equal(focused, "spectator-lobby");
  assert.deepEqual(pauses, [false]);
  const returnButton = node("spectator-lobby");
  state.hud.spectating = { name: "Next survivor", health: 50, shield: 0, pos: [200, 300, 400] };
  const display = context.renderSpectator(state.hud);
  assert.equal(display.health, 50);
  assert.equal(node("spectator-name").textContent, "Next survivor");
  assert.equal(node("spectator-lobby"), returnButton);
  assert.equal(focused, "spectator-lobby");
  Object.assign(state.hud, { max_health: 100, max_shield: 100, players_left: 2, feed: [], toasts: [], slot: 1, weapon: "Rifle", phase: "ground" });
  Object.assign(state.hud.spectating, { phase: "ground", yaw: 0 });
  Object.assign(state, { playing: true, hudPaintAt: 0, screen: "match" });
  state.view.hud_state = () => JSON.stringify(state.hud);
  Object.assign(context, { settings: { rumble: false }, gameAudio: { update() {} }, renderInventory() {}, renderCompass() {}, renderSlots() {}, renderBackpack() {}, renderEliminationFeed() {}, renderTeamRoster() {}, renderEditTools() {}, renderPrompt() {}, drawMinimap() {}, stormLine: () => "", element: (tag, text) => ({textContent: text || ""}) });
  node("admin").classList.add("hidden");
  runInContext(functionSource("renderHud"), context);
  context.renderHud(100);
  context.renderHud(200);
  assert.equal(node("left").textContent, "2");
  assert.equal(node("left").attributes["aria-label"], "2 players remaining");
  assert.equal(node("kills").attributes["aria-label"], "2 eliminations");
  assert.equal(node("health-text").textContent, "50 | 100");
  assert.equal(node("crosshair").classList.contains("hidden"), true);
  assert.equal(node("weapons").classList.contains("hidden"), true);
  assert.equal(focused, "spectator-lobby");
  state.hud = { ...state.hud, ended: { ...result, over: true, by: "Winner" }, spectating: null };
  context.renderSpectator(state.hud);
  assert.equal(state.spectating, false);
  assert.equal(node("end").classList.contains("hidden"), false);
  assert.equal(node("spectator-panel").classList.contains("hidden"), true);
  assert.equal(node("weapons").classList.contains("hidden"), false);
  assert.equal(state.career.kills, 2);
  assert.equal(state.career.wins, 0);
  context.startSpectating();
  assert.equal(state.spectating, false);
  Object.assign(state, { ended: false, winRecorded: false, career: { kills: 0, wins: 0 }, hud: { ended: result, kills: 2, spectating: { name: "Teammate", health: 50 } } });
  context.showEnd(result);
  context.startSpectating();
  const teamVictory = { ...result, won: true, place: 1 };
  state.hud = { ended: teamVictory, kills: 2, spectating: null };
  context.renderSpectator(state.hud);
  context.showEnd(teamVictory);
  assert.equal(state.career.kills, 2);
  assert.equal(state.career.wins, 1);
  assert.equal(node("end-title").textContent, "#1 Victory Royale");
  assert.equal(context.resultTitle({ over: true, won: false }), "Match ended");
});

test("unsupported matchmaking regions cannot start a browser match", async () => {
  const { context, calls, state, elements } = setup();
  context.settings.region = "asia";
  await context.readyUp();
  assert.equal(state.mm, undefined);
  assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
  assert.match(elements.get("pl-sub").textContent, /Select Europe/);
});

test("missing game files cannot start a placeholder match", async () => {
  const { context, calls, state, elements } = setup();
  state.error = "manifest.json: HTTP 404";
  await context.readyUp();
  assert.equal(state.mm, undefined);
  assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
  assert.match(elements.get("pl-sub").textContent, /Game files could not load/);
});

test("a delayed browser timer checks the accepted match before timing out", async () => {
  const { context, calls, state, timers } = setup();
  const pending = context.findOnlineMatch({ cancelled: false });
  await new Promise(setImmediate);
  context.now = 9000;
  state.view.online_status = () => JSON.stringify({ state: "open", welcomed: true, mode: "solo" });
  await tick(timers);
  assert.equal(await pending, true);
  assert.equal(calls.filter(([name]) => name === "leave_online").length, 0);
});

test("a slow match handshake can finish after eight seconds and still has a deadline", async () => {
  const first = setup();
  const pending = first.context.findOnlineMatch({ cancelled: false });
  await new Promise(setImmediate);
  first.context.now = 9000;
  await tick(first.timers);
  assert.equal(first.calls.filter(([name]) => name === "leave_online").length, 0);
  first.state.view.online_status = () => JSON.stringify({ state: "open", welcomed: true, mode: "solo" });
  await tick(first.timers);
  assert.equal(await pending, true);
  const second = setup();
  const request = { cancelled: false };
  const expired = second.context.findOnlineMatch(request);
  await new Promise(setImmediate);
  second.context.now = 30000;
  await tick(second.timers);
  assert.equal(await expired, false);
  assert.match(request.why, /did not answer/);
  assert.equal(second.calls.filter(([name]) => name === "leave_online").length, 1);
});

test("island preparation replaces corrupt cached bytes and reuses verified downloads", async () => {
  const { context, state } = setup();
  const { createHash, webcrypto } = await import("node:crypto");
  const bytes = new Uint8Array([17, 33, 51, 255]);
  const manifest = { release: "1.8.1", format: 1, file: "world-1.8.1.bin", sha256: createHash("sha256").update(bytes).digest("hex"), bytes: 4, packages: 12, textures: 6 };
  let cached = new Response(new Uint8Array([1, 2, 3, 4]));
  let downloads = 0;
  let deletions = 0;
  let installs = 0;
  Object.assign(context, { AbortController, Response, URL, Uint8Array, crypto: webcrypto, BUILD: "candidate" });
  context.document.baseURI = "http://localhost/play/";
  context.fe.worldBundleManifest = worldBundleManifest;
  context.caches = { open: async () => ({ match: async () => cached?.clone(), delete: async () => { cached = null; deletions++; }, put: async (url, response) => { cached = response; } }) };
  context.fetch = async url => {
    if (String(url).includes(".json")) return Response.json(manifest);
    downloads++;
    return new Response(bytes);
  };
  state.view.install_world_bundle = source => { assert.deepEqual(Array.from(source), Array.from(bytes)); installs++; return 12; };
  const request = { cancelled: false };
  assert.equal(await context.prepareWorldAssets(request), true);
  assert.equal(deletions, 1);
  assert.equal(downloads, 1);
  assert.equal(installs, 1);
  assert.equal(state.worldBundleReceipt.saved, false);
  assert.equal(request.assetsAbort, undefined);
  state.worldPrepared = false;
  assert.equal(await context.prepareWorldAssets({ cancelled: false }), true);
  assert.equal(downloads, 1);
  assert.equal(installs, 2);
  assert.equal(state.worldBundleReceipt.saved, true);
});

test("cancelling island preparation never starts either match mode", async () => {
  for (const offline of [false, true]) {
    const { context, calls, state } = setup();
    context.settings.offline = offline;
    let complete;
    context.prepareWorldAssets = () => new Promise(resolve => { complete = resolve; });
    const pending = context.readyUp();
    context.cancelReady();
    complete(true);
    await pending;
    assert.equal(state.mm, null);
    assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
  }
});

test("party polling preserves local asset preparation and cancels only an active party queue", async () => {
  const { context, calls, state } = setup();
  const node = () => ({ style: {}, append() {}, addEventListener() {}, replaceChildren() {}, setAttribute() {}, classList: { add() {}, remove() {}, toggle() {}, contains() { return false; } } });
  const originalNode = context.$;
  context.$ = id => {
    const element = originalNode(id);
    element.append ||= () => {};
    element.replaceChildren ||= () => {};
    element.querySelector ||= () => node();
    return element;
  };
  const self = { account_id: "alice", name: "Alice", ready: false };
  Object.assign(context, { partyMarkup: "", partyStartPending: false, renderPartyFinder() {}, element: node, partySelf: () => self, refreshParty: async () => true });
  context.document.querySelectorAll = () => [];
  context.partyState = { party: { owner_id: "alice", members: [self, { account_id: "bob", name: "Bob", ready: false }], mode: "duo", fill: false }, invites: [] };
  runInContext(functionSource("renderParty"), context);
  const attempt = { cancelled: false };
  state.mm = attempt;
  context.renderParty();
  assert.equal(state.mm, attempt);
  assert.equal(attempt.cancelled, false);
  assert.equal(calls.filter(([name]) => name === "leave_online").length, 0);
  attempt.partyQueueStarted = true;
  context.renderParty();
  assert.equal(attempt.cancelled, true);
  assert.equal(state.mm, null);
});

test("party readiness waits until local island assets are prepared", async () => {
  const { context, calls, state } = setup();
  const self = { ready: false };
  context.partyState.party = { members: [self, { ready: false }] };
  context.partySelf = () => self;
  const updates = [];
  context.refreshParty = async action => { updates.push(action.ready); self.ready = action.ready; return true; };
  let complete;
  context.prepareWorldAssets = () => new Promise(resolve => { complete = resolve; });
  const pending = context.readyUp();
  assert.deepEqual(updates, []);
  complete(true);
  await pending;
  assert.deepEqual(updates, [true]);
  assert.equal(state.mm, null);
  assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
});

test("cancelling during a party readiness request withdraws the accepted ready flag", async () => {
  const { context, calls } = setup();
  const self = { ready: false };
  context.partyState.party = { members: [self, { ready: false }] };
  context.partySelf = () => self;
  const updates = [];
  let complete;
  context.refreshParty = action => {
    updates.push(action.ready);
    if (!action.ready) return Promise.resolve(true);
    return new Promise(resolve => { complete = resolve; });
  };
  const pending = context.readyUp();
  await new Promise(setImmediate);
  context.cancelReady();
  complete(true);
  await pending;
  assert.deepEqual(updates, [true, false]);
  assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
});

test("island preparation failure stays in the lobby with its retry reason", async () => {
  const { context, calls, state, elements } = setup();
  context.prepareWorldAssets = async request => { request.why = "The island download is incomplete. Try again."; return false; };
  await context.readyUp();
  assert.equal(state.screen, "lobby");
  assert.equal(state.mm, null);
  assert.equal(elements.get("pl-sub").textContent, "The island download is incomplete. Try again.");
  assert.equal(calls.filter(([name]) => name === "start_online" || name === "start_solo").length, 0);
});

test("browser matchmaking passes the requested mode and fill to the renderer", async () => {
  const { context, calls, state } = setup();
  context.$("match-type").value = "squad";
  context.$("squad-fill").value = "on";
  state.view.online_status = () => JSON.stringify({ welcomed: true, mode: "squad" });
  assert.equal(await context.findOnlineMatch({ cancelled: false }), true);
  assert.deepEqual(calls.find(([name]) => name === "start_online"),
    ["start_online", "ws://localhost:7791/", "test-token", "Tester", "squad", true]);
});

test("a socket that closes during match loading offers a retry immediately", async () => {
  const { context, state, elements } = setup();
  let left = false;
  let status = "";
  state.view.online_status = () => JSON.stringify({ state: "closed" });
  state.view.hud_state = () => "null";
  context.renderSpectator = () => {};
  context.leaveMatch = () => { left = true; state.loading = null; };
  context.progress = (_fill, _text, _fraction, text) => { status = text; };
  await context.startMatch(true);
  assert.equal(left, true);
  assert.equal(elements.get("lobby-load-retry").hidden, false);
  assert.match(status, /disconnected during loading/);
});

test("Chapter 5 retries failed asset downloads and online joins without starting offline", async () => {
  const { context, state, elements } = setup();
  const loadingMessages = [];
  const launches = [];
  context.progress = (_fill, _text, _fraction, message) => loadingMessages.push(message);
  context.startMatch = async online => launches.push(online);
  runInContext(functionSource("launchCh5Match"), context);

  context.prepareWorldAssets = async request => { request.why = "Island download interrupted."; return false; };
  await context.launchCh5Match();
  assert.equal(state.mm, null);
  assert.equal(loadingMessages.at(-1), "Island download interrupted.");
  assert.equal(elements.get("lobby-load-retry").hidden, false);
  assert.deepEqual(launches, []);

  context.prepareWorldAssets = async () => true;
  context.findOnlineMatch = async request => { request.why = "Match service disconnected."; return false; };
  await context.launchCh5Match();
  assert.equal(state.mm, null);
  assert.equal(loadingMessages.at(-1), "Match service disconnected.");
  assert.deepEqual(launches, []);

  context.findOnlineMatch = async () => true;
  await context.launchCh5Match();
  context.settings.offline = true;
  await context.launchCh5Match();
  assert.deepEqual(launches, [true, false]);

  // Party ready-up in Chapter 5 Zero Build Trios verifies the party roster/build/variant before joining online.
  const partyId = "b".repeat(32);
  context.params = new URLSearchParams({ release: "28.01", play: "1", mode: "trio", fill: "1", zb: "1", party: partyId });
  context.settings.offline = true; // queuedParty forces online mode instead of offline
  context.message = error => error.message;
  let partySnapshot = {
    id: partyId, build: "28.01", mode: "trio", fill: true, zero_build: true,
    members: [{ name: "Alice", ready: true }, { name: "Bobby", ready: true }, { name: "Cora", ready: false }],
  };
  context.fe.partyRequest = async () => ({ party: partySnapshot });
  await context.launchCh5Match();
  assert.equal(launches.length, 2, "unready party member blocks match launch");
  assert.match(loadingMessages.at(-1), /party changed/i);

  partySnapshot = {
    ...partySnapshot,
    members: [{ name: "Alice", ready: true }, { name: "Bobby", ready: true }, { name: "Cora", ready: true }],
  };
  await context.launchCh5Match();
  assert.deepEqual(launches, [true, false, true]);
  assert.equal(elements.get("match-type").value, "trio");
  assert.equal(elements.get("squad-fill").value, "on");
  assert.equal(elements.get("ml-mode").textContent, "Trios · Zero Build");
});

test("Build Fight starts offline on its own arena without loading the BR island", async () => {
  const { context, state, elements } = setup();
  const launches = [];
  context.buildfightPractice = true;
  context.isCh5Release = true;
  context.isCustomIsland = true;
  context.params.set("experience", "buildfight");
  context.params.set("ranked", "1");
  context.params.set("zb", "1");
  context.prepareWorldAssets = async () => { throw new Error("BR island requested"); };
  context.findOnlineMatch = async () => { throw new Error("Online match requested"); };
  context.startMatch = async (...args) => launches.push(args);
  runInContext(functionSource("launchCh5Match"), context);
  await context.launchCh5Match();
  assert.deepEqual(launches, [[false, false, true]]);
  assert.equal(state.mm, null);
  assert.equal(elements.get("ml-mode").textContent, "Solo · Offline");
});

test("leaving during token refresh never opens a stale connection", async () => {
  const { context, calls, state } = setup();
  let resolveToken;
  context.auth.token = () => new Promise(resolve => { resolveToken = resolve; });
  const pending = context.readyUp();
  await new Promise(setImmediate);
  context.leaveMatch();
  resolveToken("test-token");
  await pending;
  assert.equal(state.mm, null);
  assert.equal(calls.filter(([name]) => name === "stop_voice").length, 1);
  assert.equal(calls.filter(([name]) => name === "start_online").length, 0);
  assert.equal(calls.filter(([name]) => name === "start_solo").length, 0);
});

test("a cancelled connection cannot close a newer match attempt", async () => {
  const { context, calls, timers } = setup();
  const oldAttempt = context.readyUp();
  await new Promise(setImmediate);
  context.cancelReady();
  context.state.view.start_online("ws://localhost:7791/", "new-token", "Tester");
  const closes = calls.filter(([name]) => name === "leave_online").length;
  await tick(timers);
  await oldAttempt;
  assert.equal(calls.filter(([name]) => name === "leave_online").length, closes);
});

test("failed online matchmaking stays in the lobby without starting offline bots", async () => {
  const { context, calls, state, elements } = setup();
  context.matchUrl = null;
  await context.readyUp();
  assert.equal(state.screen, "lobby");
  assert.equal(state.mm, null);
  assert.match(elements.get("pl-sub").textContent, /Offline Mode/);
  assert.equal(calls.filter(([name]) => name === "start_solo").length, 0);
});

test("Build Fight starts one offline opponent without BR actors or Creative flight", async () => {
  const { context, calls, state, timers } = setup();
  const pending = context.startMatch(false, false, true);
  await new Promise(setImmediate);
  const start = calls.find(([name]) => name === "start_solo");
  assert.ok(start);
  assert.equal(start[1], null);
  assert.equal(start[3], 1);
  assert.equal(calls.some(([name]) => name === "begin_creative_practice"), false);
  context.leaveMatch();
  await tick(timers);
  await pending;
  assert.equal(state.career.matches, 0);
});

test("leaving the loading screen keeps the selected screen and match count", async () => {
  const { context, calls, state } = setup();
  const pending = context.startMatch(false);
  context.leaveMatch();
  state.screen = "modes";
  await pending;
  assert.equal(state.screen, "modes");
  assert.equal(state.career.matches, 0);
  assert.equal(calls.filter(([name]) => name === "lockPointer").length, 0);
});

test("the match loading deadline cannot bypass unfinished flight art", async () => {
  const { context, calls, timers, state } = setup();
  let ready = false;
  state.view.flight_art_ready = () => ready;
  const pending = context.startMatch(false);
  await new Promise(setImmediate);
  for (let i = 0; i < 110; i++) await tick(timers);
  assert.equal(state.screen, "matchload");
  assert.equal(state.career.matches, 0);
  ready = true;
  await tick(timers);
  await tick(timers);
  await pending;
  assert.equal(state.screen, "match");
  assert.equal(calls.filter(([name]) => name === "lockPointer").length, 1);
});

test("unfinished player assets expose the retry action after the loading limit", async () => {
  const { context, calls, timers, state, elements } = setup();
  state.view.flight_art_ready = () => false;
  context.progress = (_fill, id, _fraction, text) => { context.$(id).textContent = text; };
  const pending = context.startMatch(false);
  await new Promise(setImmediate);
  context.now = 90001;
  await tick(timers);
  await pending;
  assert.equal(state.screen, "matchload");
  assert.equal(state.loading, null);
  assert.equal(state.career.matches, 0);
  assert.equal(calls.filter(([name]) => name === "lockPointer").length, 0);
  assert.equal(elements.get("lobby-load-retry").hidden, false);
  assert.match(elements.get("ml-text").textContent, /Try again/);
});

test("a completed load starts gameplay and records one match", async () => {
  const { context, calls, timers, state } = setup();
  const pending = context.startMatch(false);
  await new Promise(setImmediate);
  for (let i = 0; state.screen !== "match" && i < 30; i++) await tick(timers);
  await pending;
  assert.equal(state.screen, "match");
  assert.equal(state.career.matches, 1);
  assert.equal(calls.filter(([name]) => name === "lockPointer").length, 1);
});

test("landscape paint loads verified levels and releases its builder after failure", async () => {
  const calls = [];
  const context = createContext({
    settings: { quality: "low" }, Array,
    isCh5Release: false, isCh2Release: false, isCustomIsland: false, zeroBuildMode: false,
    engine: { LandscapePaint: class {
      add_level(header) { calls.push(["add", header[0]]); return 3; }
      bake(side) { calls.push(["bake", side]); return new Uint8Array([7]); }
      free() { calls.push(["free"]); }
    } },
    log: text => calls.push(["log", text]),
  });
  runInContext(functionSource("loadLandscapePaint"), context);
  const source = {
    maps: () => ["/game/athena/maps/landscape/athena_terrain_ls_01", "/game/athena/maps/landscape/audio", "/game/athena/maps/landscape/athena_terrain_ls_00"],
    async package(path) { return [new Uint8Array([path.endsWith("00") ? 0 : 1]), new Uint8Array(), new Uint8Array()]; },
  };
  await context.loadLandscapePaint({ set_terrain_paint: bytes => calls.push(["upload", bytes[0]]) }, source);
  assert.deepEqual(calls.slice(0, 4), [["add", 0], ["add", 1], ["bake", 1024], ["upload", 7]]);
  assert.equal(calls.at(-1)[0], "free");
  calls.length = 0;
  source.package = async () => { throw new Error("Cache unavailable"); };
  await assert.rejects(context.loadLandscapePaint({}, source), /Cache unavailable/);
  assert.deepEqual(calls, [["free"]]);
});

test("landscape surfaces preserve successful layers when another texture fails", async () => {
  const calls = [];
  const context = createContext({
    settings: { quality: "low" }, DataView, Uint8Array,
    engine: { texture_rgba_max(header, exports, bulk, side) {
      const texture = new Uint8Array(12);
      new DataView(texture.buffer).setUint32(0, 1, true);
      new DataView(texture.buffer).setUint32(4, 1, true);
      calls.push(["size", side]);
      return texture;
    } },
    log: text => calls.push(["error", text]), message: error => error.message,
  });
  runInContext(functionSource("loadLandscapeSurfaces"), context);
  await context.loadLandscapeSurfaces({ set_landscape_surface: (layer, pixels, width, height, side) => calls.push(["upload", layer, width, height, side]) }, { async package(path) {
    if (path.endsWith("/mud")) throw new Error("Missing mud texture");
    return [new Uint8Array([1]), new Uint8Array(), new Uint8Array()];
  } });
  assert.deepEqual(calls.filter(call => call[0] === "upload"), [["upload", 0, 1, 1, 512], ["upload", 2, 1, 1, 512]]);
  assert.equal(calls.filter(call => call[0] === "error").length, 1);
});

test("play page has no emoji glyphs in markup", () => {
  assert.doesNotMatch(page, /[\u{1F300}-\u{1F9FF}\u{2600}-\u{27BF}]/u);
});

test("season profile displays only saved Season 1 values and ignores stale account responses", async () => {
  const elements = Object.fromEntries(["season-level", "season-xp", "season-progress-fill"].map(id => [id, {textContent: "", style: {}}]));
  let result = {available: true, season: 1, level: 7, xp: 123, challenges: [{id: "daily", title: "Outlive Opponents", progress: 75, target: 200, reward_xp: 500}]};
  const auth = {user: "First", token: async () => "token", call: async (path, options) => {
    assert.equal(path, "/api/v1/game/profile");
    assert.equal(options.cache, "no-store");
    return result;
  }};
  const renderedChallenges = [];
  const context = createContext({auth, fe: { SEASON_XP_THRESHOLDS }, $: id => elements[id], renderDailyChallenges: (...args) => renderedChallenges.push(args)});
  runInContext(functionSource("refreshSeasonProfile"), context);
  await context.refreshSeasonProfile();
  assert.equal(elements["season-level"].textContent, "7");
  assert.equal(elements["season-xp"].textContent, "123 / 700");
  assert.equal(renderedChallenges.at(-1)[0], result);
  result = {available:true, season:1, level:0, xp:0, xp_to_next_level:0};
  await context.refreshSeasonProfile();
  assert.equal(elements["season-xp"].textContent, "0 / 0");
  assert.equal(elements["season-progress-fill"].style.width, "0%");
  result = {available:true, season:1, level:0, xp:0};
  await context.refreshSeasonProfile();
  assert.equal(elements["season-xp"].textContent, "0 / 0");
  result = {available: true, season: 2, level: 100, xp: 999};
  await context.refreshSeasonProfile();
  assert.equal(elements["season-level"].textContent, "--");
  result = {available: true, season: 1, level: -1, xp: "100"};
  await context.refreshSeasonProfile();
  assert.equal(elements["season-level"].textContent, "--");
  assert.equal(elements["season-xp"].textContent, "-- / --");
  assert.equal(elements["season-xp"].title, "XP is unavailable.");
  let finish;
  let started;
  const requested = new Promise(resolve => {started = resolve;});
  auth.call = () => new Promise(resolve => {finish = resolve; started();});
  const pending = context.refreshSeasonProfile();
  await requested;
  auth.user = "Second";
  finish({available: true, season: 1, level: 42, xp: 500});
  await pending;
  assert.equal(elements["season-level"].textContent, "--");
  assert.deepEqual(renderedChallenges.at(-1), [null, "Loading daily challenges"]);
});

test("both websites provide inline version settings and valid page scripts", () => {
  for (const path of ["../../deploy/site/portal/index.html", "../../deploy/site-webports/index.html"]) {
    const html = readFileSync(new URL(path, import.meta.url), "utf8");
    for (const [, attributes, source] of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
      if (!source.trim()) continue;
      const checked = spawnSync(process.execPath, attributes.includes('type="module"') ? ["--input-type=module", "--check"] : ["--check"], {input: source, encoding: "utf8"});
      assert.equal(checked.status, 0, checked.stderr);
    }
    assert.match(html, /data-open-settings="\$\{version\}"/);
    assert.doesNotMatch(html, /href="\/settings\//);
    assert.doesNotMatch(html, /data-web-setting=/);
    assert.doesNotMatch(html, /data-setting="(?:bots|bot_count|bot_difficulty)"/);
    assert.match(html, /<select id="web-offline"><option value="online">/);
  }
});

function portalSettingsHarness(path) {
  const html = readFileSync(new URL(path, import.meta.url), "utf8");
  const sources = names => names.map(name => {
    const start = html.search(new RegExp(`(?:async )?function ${name}\\(`));
    assert.ok(start >= 0, name);
    return html.slice(start, html.indexOf("\n}", start) + 2);
  }).join("\n");
  const classes = () => ({values: new Set(["hidden"]), toggle(key, on) {on ? this.values.add(key) : this.values.delete(key);}, contains(key) {return this.values.has(key);}});
  const inputs = [{dataset: {setting: "cosmetics"}, type: "select", value: "season", hasAttribute: () => false}];
  const ids = ["browser-settings", "settings-backdrop", "seasons", "close-settings", "browser-settings-title", "portal-account-settings", "personal-settings", "match-settings-status", "portal-settings-status", "web-match-settings", "social-results", "web-offline", "web-bots", "web-bot-count", "web-bot-difficulty"];
  const elements = Object.fromEntries(ids.map(id => [id, {classList: classes(), textContent: "", focus() {}, replaceChildren() {}, querySelectorAll: () => inputs}]));
  const stored = new Map([["retrora.user", "First"], ["retrora.access", "token"], ["retrora.settings", JSON.stringify({quality: "high", offline: true, botCount: 18})], ["retrora.settings.28.01", JSON.stringify({botCount: 2})]]);
  const puts = [];
  const context = createContext({FEATURED: "1.8.1", loadSocialProfile: () => {}, settingsBuild: "1.8.1", settingsRequest: 0, settingsUser: "First", settingsTrigger: null, settingsSaving: false, personalSettings: null,
    $: id => elements[id], document: {body: {classList: classes()}, querySelectorAll: () => []}, load: key => stored.get(key), renew: async () => "token",
    call: async (_, options) => {if (options.method === "PUT") {const value = JSON.parse(options.body); puts.push(value); return value;} return {cosmetics: "season", winterfest: true, battle_pass: "levels"};},
    localStorage: {getItem: key => stored.get(key) ?? null, setItem: (key, value) => stored.set(key, value)}});
  runInContext(sources(["readPersonalSettings", "renderPersonalSettings", "savePersonalSettings", "readWebMatchSettings", "refreshWebMatchControls", "populateWebMatchSettings", "saveWebMatchSettings", "showBrowserSettings"]), context);
  return {context, elements, inputs, stored, puts, sources};
}

test("season settings modal isolates builds, preserves graphics and closes without navigation", async () => {
  for (const path of ["../../deploy/site/portal/index.html", "../../deploy/site-webports/index.html"]) {
    const {context, elements, stored, sources} = portalSettingsHarness(path);
    await context.showBrowserSettings(true, "1.8.1");
    assert.equal(elements["web-offline"].value, "offline");
    assert.equal(elements["web-bot-count"].value, 18);
    elements["web-bot-count"].value = "12";
    elements["web-bot-difficulty"].value = "normal_pro";
    context.saveWebMatchSettings();
    assert.equal(JSON.parse(stored.get("retrora.settings.1.8.1")).botDifficulty, "normal_pro");
    elements["web-bot-difficulty"].value = "fnc_pro";
    context.saveWebMatchSettings();
    assert.equal(JSON.parse(stored.get("retrora.settings.1.8.1")).quality, "high");
    assert.equal(JSON.parse(stored.get("retrora.settings.1.8.1")).botDifficulty, "fnc_pro");
    elements["web-offline"].value = "online";
    context.refreshWebMatchControls();
    assert.equal(elements["web-bots"].disabled, true);
    assert.equal(elements["web-bot-difficulty"].disabled, true);
    context.saveWebMatchSettings();
    assert.equal(JSON.parse(stored.get("retrora.settings.1.8.1")).offline, false);
    assert.equal(JSON.parse(stored.get("retrora.settings.1.8.1")).botCount, 12);
    elements["web-offline"].value = "offline";
    context.refreshWebMatchControls();
    assert.equal(elements["web-bots"].disabled, false);
    await context.showBrowserSettings(false);
    assert.equal(elements["browser-settings"].classList.contains("hidden"), true);
    assert.equal(elements.seasons.inert, false);
    await context.showBrowserSettings(true, "28.01");
    // 28.01 has account settings too: the winterfest locker reads the signed-in account, so the
    // personal panel stays visible for it (it was hidden when only 1.8.1 was wired).
    assert.equal(elements["personal-settings"].classList.contains("hidden"), false);
    context.saveWebMatchSettings();
    const expected2801 = path.includes("site-webports") ? { botCount: 2, offline: false, bots: true, botDifficulty: "mixed" } : { botCount: 2 };
    assert.deepEqual(JSON.parse(stored.get("retrora.settings.28.01")), expected2801);
    context.FEATURED = "1.8.1";
    context.hosted = {"1.8.1": true};
    context.playLink = () => "/play/?release=1.8.1";
    context.seasonName = () => "Season 1";
    context.status = () => [];
    context.pill = () => "Webport";
    runInContext(sources(["fillCard"]), context);
    const card = {};
    context.fillCard(card, 1, "1.8.1");
    assert.ok(card.innerHTML.indexOf(">Play</a>") < card.innerHTML.indexOf(">Settings</button>"));
    assert.doesNotMatch(card.innerHTML, /href="\/settings/);
  }
});

test("original Dance Moves cue gives each source track equal probability", () => {
  const counts = {dance_soldier: 0, dance_outlander: 0, dance_ninja: 0};
  for (let i = 0; i < 3000; i++) counts[danceAudioVariant(i / 3000)]++;
  assert.deepEqual(counts, {dance_soldier: 1000, dance_outlander: 1000, dance_ninja: 1000});
  const extractor = readFileSync(new URL("../../tools/extract-web-audio.py", import.meta.url), "utf8");
  for (const name of Object.keys(counts)) {
    assert.match(extractor, new RegExp(`"${name}": "FortniteGame/Content/Sounds/Fort_Music/Dance/`));
    const bytes = readFileSync(new URL(`../audio/${name}.ogg`, import.meta.url));
    assert.equal(bytes.subarray(0, 4).toString("ascii"), "OggS");
  }
});

test("combined modal settings preserve hidden account choices and reject account changes", async () => {
  for (const path of ["../../deploy/site/portal/index.html", "../../deploy/site-webports/index.html"]) {
    const {context, elements, inputs, stored, puts} = portalSettingsHarness(path);
    await context.showBrowserSettings(true, "1.8.1");
    inputs[0].value = "all";
    await context.savePersonalSettings();
    assert.deepEqual(puts, [{cosmetics: "all", winterfest: true, battle_pass: "levels"}]);
    stored.set("retrora.user", "Second");
    await context.savePersonalSettings();
    assert.equal(puts.length, 1);
    assert.match(elements["portal-settings-status"].textContent, /account changed/);
    let finish;
    context.call = () => new Promise(resolve => {finish = resolve;});
    const pending = context.showBrowserSettings(true, "1.8.1");
    await Promise.resolve();
    await context.showBrowserSettings(false);
    finish({cosmetics: "all"});
    await pending;
    assert.equal(elements["portal-account-settings"].disabled, true);
  }
});

test("match preferences only appear on the website and one-file downloads contain no account data", () => {
  assert.doesNotMatch(script, /wireStandaloneSettings|standalone-bot|data-settings-tab="match"/);
  const load = script.match(/function loadSettings\(\) \{[\s\S]*?\n\}/)[0];
  const settings = new Function("localStorage", "touch", "SETTINGS_KEY", "selectedRelease", "standalone", "bundledMatchSettings", "fe", `${load}; return loadSettings();`)(
    {getItem: () => JSON.stringify({offline: false, botCount: 8, quality: "low"})}, false, "retrora.settings.1.8.1", {build:"1.8.1"}, true, {offline: true, bots: true, botCount: 3, botDifficulty: "hard"}, { defaultGraphicsQuality: value => defaultGraphicsQuality(value, {}) });
  assert.equal(settings.offline, true);
  assert.equal(settings.botCount, 3);
  assert.equal(settings.quality, "low");
  for (const file of ["../../deploy/site-webports/index.html", "../../deploy/site/portal/index.html"]) {
    const page = readFileSync(new URL(file, import.meta.url), "utf8");
    assert.doesNotMatch(page, /onefileMatchSettings|downloadOneFile|data-onefile/);
  }
});

test("public release packaging excludes standalone HTML downloads", { skip: !qaFixturesAvailable("prepare-lobby-release.py", "publish-lobby-ui.py") }, () => {
  const prepare = readFileSync(new URL("../../qa/prepare-lobby-release.py", import.meta.url), "utf8");
  const publish = readFileSync(new URL("../../qa/publish-lobby-ui.py", import.meta.url), "utf8");
  assert.match(prepare, /path.name != 'Retrora-1.8.1.html'/);
  assert.match(publish, /Standalone HTML downloads are excluded/);
  assert.match(publish, /Retrora-1.8.1.html'\).unlink/);
});

test("old settings links redirect to the matching season modal", () => {
  const html = readFileSync(new URL("../../deploy/site/settings.html", import.meta.url), "utf8");
  const source = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  for (const hostname of ["retrora.lol", "retrora.org"]) {
    let redirected;
    const context = createContext({URL, URLSearchParams, location: {hostname, origin: `https://${hostname}`, search: "?release=1.8.1", replace: target => {redirected = target;}}, document: {getElementById: () => ({})}});
    runInContext(source, context);
    assert.equal(redirected.pathname, "/portal/");
    assert.equal(redirected.searchParams.get("settings"), "1.8.1");
  }
});


test("map markers preserve the original world axes across resized and rotated layouts", () => {
  const map = { xTop: 100000, yLeft: -100000, size: 200000 };
  for (const bounds of [{left: 10, top: 20, width: 512, height: 512}, {left: 260, top: 40, width: 300, height: 300}]) {
    assert.deepEqual(mapMarker(map, bounds, bounds.left, bounds.top), [100000, -100000]);
    assert.deepEqual(mapMarker(map, bounds, bounds.left + bounds.width, bounds.top + bounds.height), [-100000, 100000]);
    assert.deepEqual(mapMarker(map, bounds, bounds.left + bounds.width / 2, bounds.top + bounds.height / 2), [0, 0]);
    assert.equal(mapMarker(map, bounds, bounds.left - 1, bounds.top), null);
    assert.equal(mapMarker(map, bounds, NaN, bounds.top), null);
  }
  assert.equal(mapMarker(map, {left: 0, top: 0, width: 0, height: 5}, 0, 0), null);
});


test("map markers use the canvas content bounds at browser zoom", () => {
  const canvas = { offsetWidth: 240, clientWidth: 234, clientHeight: 234, clientLeft: 3, clientTop: 3, getBoundingClientRect: () => ({ left: 100, top: 50, width: 480, height: 480 }) };
  const context = createContext({ $: () => canvas });
  runInContext(functionSource("mapCanvasRect"), context);
  const bounds = context.mapCanvasRect();
  assert.deepEqual(JSON.parse(JSON.stringify(bounds)), { left: 106, top: 56, width: 468, height: 468 });
});

test("skydive minimap keeps native local coverage and uses the original player icon", () => {
  const draws = [];
  const transforms = [];
  const painter = new Proxy({}, { get: (_, key) => key === "drawImage" ? (...args) => draws.push(args) : key === "setTransform" ? (...args) => transforms.push(args) : () => {} });
  const canvas = { clientWidth: 240, width: 512, height: 512, getContext: () => painter };
  const thumb = { width: 2048 };
  const arrow = { complete: true, naturalWidth: 20 };
  const context = createContext({
    devicePixelRatio: 2,
    MAP: { xTop: 100000, yLeft: -100000, size: 200000 },
    state: { firstAsset: true, waypoint: null },
    $: id => id === "minimap" ? canvas : id === "minimap-box" ? { classList: { contains: () => false } } : id === "thumb" ? thumb : id === "native-map-player" ? arrow : {},
  });
  runInContext(functionSource("drawMinimap"), context);
  const hud = { phase: "skydive", pos: [0, 0], yaw: 0, storm: null, bus: { done: true } };
  context.drawMinimap(hud);
  assert.equal(canvas.width, 480);
  assert.deepEqual(transforms[0], [2, 0, 0, 2, 0, 0]);
  assert.equal(draws[0][0], thumb);
  assert.ok(Math.abs(draws[0][3] - 307.2) < 0.001);
  assert.equal(draws[1][0], arrow);
  assert.deepEqual(draws[1].slice(1), [-10, -10, 20, 20]);
  draws.length = 0;
  context.drawMinimap({ ...hud, phase: "bus" });
  assert.equal(draws[0][3], 2048);
  canvas.clientWidth = 900;
  context.drawMinimap(hud);
  assert.equal(canvas.width, 1024);
});

test("bot GPU initialization waits for work and starts once when bots request inference", async () => {
  const policy = new BotPolicyGpu();
  let requests = [];
  let initialized = 0;
  let modelsRead = 0;
  policy.initialize = async () => { initialized++; };
  const view = {
    bot_policy_batch: () => JSON.stringify({ generation: 1, tick: 1, enabled: false, requests }),
    bot_policy_model: () => { modelsRead++; return "{}"; },
  };
  policy.pump(view, true, 100);
  policy.pump(view, true, 200);
  assert.equal(initialized, 0);
  assert.equal(modelsRead, 0);
  requests = [{ id: 1, features: [0, 0, 0, 0, 0, 0, 0] }];
  policy.pump(view, true, 300);
  await policy.initializing;
  policy.pump(view, true, 400);
  assert.equal(initialized, 1);
  assert.equal(modelsRead, 1);
});

test("online matches cannot start client bot-policy inference", () => {
  const routed = [];
  const errors = [];
  const context = createContext({
    state: { screen: "match", online: false, view: {} },
    auth: { user: "Tester" },
    pollPad() {},
    updateLobbyAnchors() {},
    updateLobbyLightHover() {},
    botPolicy: { pump: (_, active) => routed.push(active) },
    document: { body: { classList: { toggle() {} } } },
    activeLayer: () => null,
    gameAudio: { updateEmote() {}, update() {} },
    renderHud() {},
    message: error => error.message,
    log: error => errors.push(error),
  });
  runInContext(functionSource("updateLockerPreview") + functionSource("tick"), context);
  context.tick(100);
  context.state.online = true;
  context.tick(200);
  context.state.online = false;
  context.state.screen = "lobby";
  context.tick(300);
  assert.deepEqual(errors, []);
  assert.deepEqual(routed, [true, false, false]);
});

test("menu icons and map player brush preserve the original decoded bytes", { skip: !qaFixturesAvailable("ui-surface-assets/brushes.json") }, () => {
  const manifest = JSON.parse(readFileSync(new URL("../../qa/ui-surface-assets/brushes.json", import.meta.url), "utf8"));
  for (const entry of manifest) {
    const expression = entry.variable ? new RegExp(`--${entry.variable}: url\\("data:image/png;base64,([^" ]+)`) : /id="native-map-player"[^>]*src="data:image\/png;base64,([^" ]+)/;
    const match = page.match(expression);
    assert.ok(match, entry.source);
    const decoded = Buffer.from(match[1], "base64");
    const file = entry.variable ? { "native-menu-settings": "t-icon-config-xl.png", "native-menu-controls": "t-icon-legalinfo-52.png", "native-menu-signout": "t-icon-exit-xl.png" }[entry.variable] : "ui_radar_playerarrow_yellow.png";
    assert.deepEqual(decoded, readFileSync(new URL(`../../qa/ui-surface-assets/${file}`, import.meta.url)));
    assert.equal(entry.pixel_modifications, false);
  }
});

test("original shop artwork caches decoded pixels per installed source and retries failed loads", async () => {
  let requests = 0;
  let fail = false;
  let pixels;
  const source = { package: async path => {
    requests++;
    assert.equal(path, "/game/ui/foundation/textures/battleroyale/featureditems/pickaxe/t-featured-pickaxeflamingo");
    return [new Uint8Array(fail ? 0 : 1), new Uint8Array(), new Uint8Array()];
  } };
  const texture = new Uint8Array([1, 0, 0, 0, 1, 0, 0, 0, 21, 42, 63, 84]);
  const context = createContext({
    state: { source },
    engine: { texture_rgba_max: () => texture },
    ImageData: class { constructor(data, width, height) { pixels = { data: Array.from(data), width, height }; } },
    document: { createElement: () => ({ getContext: () => ({ putImageData() {} }), toDataURL: () => "data:image/png;base64,original" }) },
  });
  runInContext(functionSource("originalShopArt"), context);
  const template = "AthenaPickaxe:Pickaxe_Flamingo";
  assert.equal(await context.originalShopArt("AthenaPickaxe:Unknown"), null);
  assert.equal(requests, 0);
  assert.deepEqual(await Promise.all([context.originalShopArt(template), context.originalShopArt(template)]), ["data:image/png;base64,original", "data:image/png;base64,original"]);
  assert.equal(requests, 1);
  assert.deepEqual(pixels, { data: [21, 42, 63, 84], width: 1, height: 1 });
  context.state.source = { package: source.package };
  fail = true;
  await assert.rejects(context.originalShopArt(template), /unavailable/);
  fail = false;
  assert.equal(await context.originalShopArt(template), "data:image/png;base64,original");
  assert.equal(requests, 3);
  context.state.source = { package: source.package };
  texture[0] = 2;
  await assert.rejects(context.originalShopArt(template), /invalid dimensions/);
});

test("default Locker icons preserve original 1.8.1 PNG bytes in hosted and standalone pages", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  const context = createContext({ location: { protocol: "https:" } });
  runInContext(functionSource("lockerIcon"), context);
  for (const [template, file] of [
    ["AthenaCharacter:CID_005_Athena_Commando_M_Default", "t-soldier-hid-005-athena-commando-m.png"],
    ["AthenaGlider:DefaultGlider", "t-icon_glider-s-vindertech-glider-skin-default.png"],
    ["AthenaPickaxe:DefaultPickaxe", "t-icon-weapons-sk-pick.png"],
  ]) {
    for (const protocol of ["https:", "file:"]) {
      context.location.protocol = protocol;
      const icon = context.lockerIcon(template);
      assert.ok(icon.startsWith("data:image/png;base64,"));
      assert.deepEqual(Buffer.from(icon.split(",")[1], "base64"), readFileSync(new URL(`../../qa/ui-surface-assets/${file}`, import.meta.url)));
    }
  }
  assert.equal(context.lockerIcon("constructor"), "https://retrora.org/play/cosmetics/constructor.png");
  assert.equal(context.lockerIcon("AthenaPickaxe:../Other"), "https://retrora.org/play/cosmetics/..%2FOther.png");
});

test("online routing uses the public service from local and standalone clients and isolates development overrides", () => {
  for (const hostname of ["127.0.0.1", "localhost", "retrora.org", "retrora.lol"]) {
    const target = {hostname, host:hostname, protocol:"https:"};
    assert.equal(onlineMatchUrl(new URLSearchParams(), "1.8.1", target), `wss://${hostname.includes("retrora") ? hostname : "retrora.org"}/match/`);
    assert.equal(onlineMatchUrl(new URLSearchParams("match=off"), "1.8.1", target), null);
    assert.equal(onlineMatchUrl(new URLSearchParams("match=ws://localhost:7827"), "28.01", target), null);
  }
  assert.equal(onlineMatchUrl(new URLSearchParams("match=ws://localhost:7827"), "1.8.1", {hostname:"localhost"}), "ws://localhost:7827");
  assert.equal(onlineMatchUrl(new URLSearchParams("match=ws://localhost:7827"), "1.8.1", {hostname:"retrora.org",host:"retrora.org"}), "wss://retrora.org/match/");
  assert.equal(onlineMatchUrl(new URLSearchParams(), "1.8.1", {hostname:"",protocol:"file:"}), "wss://retrora.org/match/");
  assert.equal(onlineMatchUrl(new URLSearchParams(), "1.8.1", {hostname:"retrora.org.evil.example"}), null);
});

test("offline practice shows the native new-player Season 1 level without requesting account data", async () => {
  const elements=Object.fromEntries(["season-level","season-xp","season-progress-fill"].map(id=>[id,{style:{}}]));
  const dailyStates=[];
  const context=createContext({auth:{user:"Tester",token(){throw new Error("Practice requested account access");}},$:id=>elements[id],renderDailyChallenges:(...args)=>dailyStates.push(args)});
  runInContext(functionSource("refreshSeasonProfile"),context);
  await context.refreshSeasonProfile();
  assert.equal(elements["season-level"].textContent,"0");
  assert.equal(elements["season-xp"].textContent,"0 / 0");
  assert.match(elements["season-xp"].title,/Offline practice/);
  assert.equal(dailyStates.at(-1)[1], "Sign in to view daily challenges.");
});

test("unchanged Locker models do not reload and a new engine still receives the selection", () => {
  const calls=[];
  const context=createContext({state:{loadout:{outfit:"one",pickaxe:"pick",glider:"glide"},view:{set_loadout(...args){calls.push(args);}}},LOCKER_SLOTS:[["outfit"],["pickaxe"],["glider"],["banner"]],hasRenderableCosmetic:()=>true,applyBanner(){},applyBannerColor(){}});
  runInContext(functionSource("applyLoadout"),context);
  context.applyLoadout();context.applyLoadout();
  assert.equal(calls.length,1);
  context.state.loadout.outfit="two";context.applyLoadout();
  assert.equal(calls.length,2);
  context.state.view={set_loadout(...args){calls.push(args);}};context.applyLoadout();
  assert.equal(calls.length,3);
  assert.deepEqual(calls[2],["two","pick","glide"]);
});

test("Store packs use their original exported PNGs including the shared native 2800 artwork", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  const context=createContext({});runInContext(functionSource("storePackArt"),context);
  for(const amount of [1000,2800,4200,7500,13500]) {
    const art=context.storePackArt(amount);
    assert.deepEqual(Buffer.from(art.split(",")[1],"base64"),readFileSync(new URL(`../../qa/ui-surface-assets/t-vbucks-tile-${amount===2800?4200:amount}.png`,import.meta.url)));
  }
});

test("a pending Locker save cannot overwrite a newer selection or submit twice", async () => {
  let entered;
  let finish;
  const started=new Promise(resolve=>{entered=resolve;});
  const pending=new Promise(resolve=>{finish=resolve;});
  const {context,calls,saved,elements}=lockerConfirmationHarness();
  const sibling={inert:false,contains:()=>false};
  context.$("lobby").children=[sibling];
  context.auth.call=async(path,options)=>{calls.push(JSON.parse(options.body));entered();await pending;};
  const saving=context.saveLocker("outfit","two");
  await started;
  assert.equal(sibling.inert,true);
  context.closeLocker();
  assert.ok(context.state.lockerSession);
  assert.equal(elements.get("locker-chooser").attributes["aria-busy"],"true");
  await context.saveLocker("outfit","two");
  assert.equal(calls.length,1);
  context.state.loadout.outfit="newer";
  finish();
  await saving;
  assert.equal(saved.length,0);
  assert.equal(context.state.loadout.outfit,"newer");
  assert.equal(context.state.lockerSaving,null);
  assert.equal(sibling.inert,false);
});

test("reopening a browser Locker preserves unsaved choices", async () => {
  let reads=0;
  const context=createContext({state:{locker:{},loadout:{outfit:"unsaved"},lockerDirty:true},auth:{user:"Tester"},lockerServiceAvailable:false,LOCKER_ITEMS:[],localStorage:{getItem(){reads++;return '{"outfit":"old"}';}},lockerStorageKey:()=>"test",applyLoadout(){},renderLocker(){},$:()=>({})});
  runInContext(functionSource("loadLocker"),context);
  await context.loadLocker();
  assert.equal(context.state.loadout.outfit,"unsaved");
  assert.equal(reads,0);
});

test("leaving banner colours restores focus to the visible Banner slot", () => {
  const focused=[];
  const context=createContext({state:{lockerSlot:"bannercolor"},$:id=>({classList:{add(){}},focus:()=>focused.push(id)})});
  runInContext(functionSource("closeLocker"),context);
  context.closeLocker();
  assert.deepEqual(focused,["locker-banner"]);
});

test("Main Menu uses the original inactive and active 1.8.1 hamburger PNGs", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  for(const state of ["inactive","active"]) {
    const match=page.match(new RegExp(`--native-menu-toggle-${state}: url\\("data:image/png;base64,([^" ]+)`));
    assert.ok(match);
    assert.deepEqual(Buffer.from(match[1],"base64"),readFileSync(new URL(`../../qa/ui-surface-assets/t-button-ubermenu-hb-${state}-64.png`,import.meta.url)));
  }
});

test("resource previews and menu B glyph preserve original native texture bytes", { skip: !qaFixturesAvailable("resource-icons-native") }, () => {
  for (const [name, file] of [["resource-wood", "T-Icon-Logs"], ["resource-stone", "T-Icon-S-Loot-Stone"], ["resource-metal", "T-Icon-IBeam"], ["menu-pad-back", "T_XB1_B_40"]]) {
    const match = page.match(new RegExp(`--native-${name}: url\\("data:image/png;base64,([^" ]+)`));
    assert.ok(match);
    assert.deepEqual(Buffer.from(match[1], "base64"), readFileSync(new URL(`../../qa/resource-icons-native/${file}.png`, import.meta.url)));
  }
});

test("reference HUD icons preserve the original 1.8.1 texture bytes", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  for(const [name,file] of [["health","icon-healthbar-s.png"],["shield","icon-shieldbar-m.png"],["backpack","t-icon-backpack-64.png"],["ammo","t-icon-ammo-medium-64.png"]]) {
    const match=page.match(new RegExp(`--native-hud-${name}: url\\("data:image/png;base64,([^" ]+)`));
    assert.ok(match);
    assert.deepEqual(Buffer.from(match[1],"base64"),readFileSync(new URL(`../../qa/ui-surface-assets/${file}`,import.meta.url)));
  }
});

function lockerConfirmationHarness(overrides = {}) {
  const elements = new Map();
  const calls = [], saved = [], choices = [];
  const focused = [];
  const get = id => {
    if (!elements.has(id)) elements.set(id, {
      attributes: {}, dataset: {}, textContent: "", disabled: false,
      classList: { add() {}, toggle() {}, contains() { return false; } },
      setAttribute(key, value) { this.attributes[key] = value; },
      removeAttribute(key) { delete this.attributes[key]; },
      querySelectorAll() { return choices; },
      focus() { focused.push(id); },
    });
    return elements.get(id);
  };
  const session = { slot: "outfit", user: "First", activation: null };
  const context = createContext({
    state: { loadout: { outfit: "one", glider: "keep" }, lockerSession: session, lockerSlot: "outfit" },
    auth: { user: "First", token: async () => "test", call: async (path, options) => calls.push(JSON.parse(options.body)) },
    lockerServiceAvailable: true,
    ownsLockerCosmetic: () => true,
    hasRenderableCosmetic: () => true,
    lockerStorageKey: () => "test",
    localStorage: { setItem: (key, value) => saved.push(JSON.parse(value)) },
    applyLoadout() {}, renderLocker() {},
    AbortController, setTimeout, clearTimeout, performance,
    $: get,
    ...overrides,
  });
  for (const name of ["activateLockerChoice", "closeLocker", "saveLocker"]) runInContext(functionSource(name), context);
  const choice = template => {
    const element = get(template);
    element.dataset.template = template;
    choices.push(element);
    return element;
  };
  return { context, calls, saved, choices, choice, elements, focused };
}

test("Locker activation requires the same item and input within 500 ms", () => {
  for (const source of ["mouse", "touch", "pad"]) {
    const h = lockerConfirmationHarness();
    const confirms = [];
    h.context.saveLocker = (slot, template) => confirms.push(template);
    const a = h.choice("two"), b = h.choice("three");
    h.context.activateLockerChoice(a, source, false, 100);
    assert.equal(h.context.state.loadout.outfit, "one");
    assert.equal(confirms.length, 0);
    h.context.activateLockerChoice(b, source, false, 200);
    h.context.activateLockerChoice(a, source, false, 300);
    h.context.activateLockerChoice(a, source === "mouse" ? "touch" : "mouse", false, 400);
    assert.equal(confirms.length, 0);
    h.context.activateLockerChoice(a, source, false, 1000);
    h.context.activateLockerChoice(a, source, false, 1501);
    assert.equal(confirms.length, 0);
    h.context.activateLockerChoice(a, source, false, 2001);
    assert.deepEqual(confirms, ["two"]);
  }
});

test("Locker confirms one slot, preserves other equipment and closes after persistence", async () => {
  const h = lockerConfirmationHarness();
  h.choice("two");
  await h.context.saveLocker("outfit", "two");
  assert.deepEqual(h.calls, [{slot:"outfit",template:"two"}]);
  assert.deepEqual(h.saved, [{outfit:"two",glider:"keep"}]);
  assert.equal(h.context.state.loadout.glider, "keep");
  assert.equal(h.context.state.lockerSession, null);
  assert.equal(h.focused.at(-1), "locker-outfit");
});

test("Locker failure retains equipment and selection for retry", async () => {
  const h = lockerConfirmationHarness();
  h.choice("two");
  h.context.auth.call = async () => { throw new Error("Save failed"); };
  await h.context.saveLocker("outfit", "two");
  assert.equal(h.context.state.loadout.outfit, "one");
  assert.ok(h.context.state.lockerSession);
  assert.equal(h.saved.length, 0);
  assert.match(h.elements.get("locker-selection-status").textContent, /Save failed/);
  h.context.auth.call = async () => {};
  await h.context.saveLocker("outfit", "two");
  assert.equal(h.context.state.loadout.outfit, "two");
  assert.equal(h.context.state.lockerSession, null);
});

test("Locker discards late responses after account changes", async () => {
  const h = lockerConfirmationHarness();
  let finish;
  h.context.auth.call = async () => new Promise(resolve => { finish = resolve; });
  const pending = h.context.saveLocker("outfit", "two");
  while (!finish) await new Promise(resolve => setImmediate(resolve));
  h.context.auth.user = "Second";
  finish();
  await pending;
  assert.equal(h.context.state.loadout.outfit, "one");
  assert.equal(h.saved.length, 0);
});

test("Locker cancellation and confirming equipped items do not write a loadout", async () => {
  const h = lockerConfirmationHarness();
  h.context.activateLockerChoice(h.choice("two"), "mouse", false, 1);
  h.context.closeLocker();
  assert.equal(h.context.state.loadout.outfit, "one");
  assert.equal(h.saved.length, 0);
  h.context.state.lockerSession = {slot:"outfit",user:"First"};
  await h.context.saveLocker("outfit", "one");
  assert.equal(h.calls.length, 0);
  assert.equal(h.saved.length, 0);
  assert.equal(h.context.state.lockerSession, null);
});

test("Locker close states retain the original 1.8.1 PNG bytes", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  for (const state of ["normal", "hover", "click"]) {
    const original = readFileSync(new URL(`../../qa/ui-surface-assets/closebutton-m-_${state}_.png`, import.meta.url)).toString("base64");
    assert.ok(page.includes(`data:image/png;base64,${original}`));
  }
  assert.doesNotMatch(page, /id="locker-save"/);
});

test("Locker X clears each slot through the existing empty-template API", async () => {
  for (const slot of ["outfit", "pickaxe", "glider", "banner", "bannercolor"]) {
    const h = lockerConfirmationHarness({ownsLockerCosmetic:()=>false,hasRenderableCosmetic:()=>false});
    h.context.state.lockerSlot = slot;
    h.context.state.lockerSession.slot = slot;
    h.context.state.loadout[slot] = "old";
    await h.context.saveLocker(slot, "");
    assert.deepEqual(h.calls, [{slot,template:""}]);
    assert.equal(h.context.state.loadout[slot], "");
    assert.equal(h.context.state.lockerSession, null);
  }
});

test("Locker save timeout releases the chooser and rejects late token completion", async () => {
  let finish;
  const h = lockerConfirmationHarness({setTimeout:action=>{queueMicrotask(action);return 1;},clearTimeout(){}});
  h.context.auth.token = () => new Promise(resolve=>{finish=resolve;});
  await h.context.saveLocker("outfit", "two");
  assert.match(h.elements.get("locker-selection-status").textContent,/timed out/);
  assert.equal(h.context.state.loadout.outfit,"one");
  assert.equal(h.context.state.lockerSaving,null);
  finish("late");
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(h.calls.length,0);
  assert.equal(h.saved.length,0);
});

test("Locker preview follows its visible pane, caches unchanged bounds and clears outside the lobby", () => {
  const calls=[];
  let pane={left:500,top:100,right:1000,bottom:900,width:500,height:800};
  const view={set_locker_preview(...rect){calls.push(rect);return true;}};
  const elements={
    "locker-card":{classList:{contains:()=>false},style:{setProperty(){}}},
    view:{getBoundingClientRect:()=>({left:0,top:0,right:1000,bottom:1000,width:1000,height:1000})},
    "locker-model-preview":{getBoundingClientRect:()=>pane,setAttribute(){}},
    "locker-preview-status":{textContent:""},
  };
  const context=createContext({state:{screen:"lobby",view},$:id=>elements[id]});
  runInContext(functionSource("updateLockerPreview"),context);
  context.updateLockerPreview();context.updateLockerPreview();
  assert.deepEqual(calls,[[0.5,0.1,0.5,0.8]]);
  pane={left:0,top:100,right:1000,bottom:400,width:1000,height:300};
  context.updateLockerPreview();
  assert.deepEqual(calls.at(-1),[0,0.1,1,0.3]);
  context.state.screen="match";
  context.updateLockerPreview();context.updateLockerPreview();
  assert.deepEqual(calls.at(-1),[0,0,0,0]);
  assert.equal(calls.length,3);
  context.state.screen="lobby";
  context.state.view={set_locker_preview(...rect){calls.push(rect);return true;}};
  context.updateLockerPreview();
  assert.equal(calls.length,4);
});

test("opening the source entry from disk uses Play instead of the removed public standalone file", () => {
  let redirected;
  const bootstrap=page.match(/<script>([\s\S]*?)<\/script>/)[1];
  const context=createContext({URL,URLSearchParams,location:{protocol:"file:",hostname:"",pathname:"/C:/project/webport/index.html",href:"file:///C:/project/webport/index.html?release=1.8.1#locker",search:"?release=1.8.1",hash:"#locker",replace:url=>{redirected=url;}}});
  runInContext(bootstrap,context);
  assert.equal(redirected.href,"https://retrora.org/play/?release=1.8.1#locker");
});

test("Locker default tile uses the original remove-slot texture unchanged", { skip: !qaFixturesAvailable("ui-surface-assets") }, () => {
  const icon=page.match(/\.locker-option\.locker-empty \{[^\n]*data:image\/png;base64,([A-Za-z0-9+/=]+)/);
  assert.ok(icon);
  assert.deepEqual(Buffer.from(icon[1],"base64"),readFileSync(new URL("../../qa/ui-surface-assets/t-sloticon-remove-64.png",import.meta.url)));
});

test("social notifications announce changes without replaying existing requests", () => {
  const friend = { account_id: "a", status: "incoming" };
  assert.equal(friendNotification(null, [friend]), null);
  assert.equal(friendNotification([], [friend]), "incoming");
  assert.equal(friendNotification([friend], [friend]), null);
  assert.equal(friendNotification([{ ...friend, status: "outgoing" }], [{ ...friend, status: "accepted" }]), "accepted");
  assert.equal(friendNotification([], [], "request"), "sent");
  assert.equal(friendNotification([friend], [], "reject"), null);
});

test("Ray social recordings respect volume and stop overlapping lines", () => {
  const original = globalThis.Audio;
  const sounds = [];
  globalThis.Audio = class {
    constructor(url) { this.url = url; sounds.push(this); }
    play() { return Promise.resolve(); }
    pause() { this.paused = true; }
  };
  try {
    const audio = new GameAudio();
    audio.setLevels(0, 0.5);
    assert.equal(audio.social("incoming"), true);
    assert.match(sounds[0].url, /friend_incoming_0[1-4]\.ogg$/);
    assert.equal(sounds[0].volume, 0.325);
    audio.social("sent");
    assert.equal(sounds[0].paused, true);
    audio.setLevels(0, 0);
    assert.equal(sounds[1].volume, 0);
    assert.equal(audio.social("invalid"), false);
  } finally { globalThis.Audio = original; }
});

test("Battle Royale opens the lobby before background preparation finishes", async () => {
  let finish;
  const preparing = new Promise(resolve => { finish = resolve; });
  const screens = [];
  const state = {};
  const context = createContext({ state, partyQueueAllowed: true, leaveMatch() {}, closeMenu() {},
    isCh5Release: false, isCh2Release: false, isCustomIsland: false, zeroBuildMode: false,
    $: () => ({ classList: { add() {} } }), lobbyTab() {}, show: name => screens.push(name),
    preparePartyLobby: () => preparing, connectGlobalChat() {}, refreshWallet() {}, refreshSeasonProfile() {} });
  runInContext(functionSource("toLobby"), context);
  const pending = context.toLobby();
  assert.deepEqual(screens, ["lobby"]);
  finish();
  await pending;
  assert.deepEqual(screens, ["lobby"]);
});

test("party activity gives disconnects grace and leaves only after menu inactivity", async () => {
  let now = 1000;
  const calls = [];
  const context = createContext({ state: { screen: "lobby", partyInputAt: 1000 }, auth: { user: "Alice" },
    partyBusy: null, partyState: { party: {} }, performance: { now: () => now }, document: { hidden: false },
    refreshParty: async action => calls.push(action || null) });
  runInContext(functionSource("partyIdle") + functionSource("maintainParty"), context);
  now = 3000;
  await context.maintainParty();
  assert.equal(calls.length, 1);
  now = 4000;
  await context.maintainParty();
  assert.equal(calls.length, 1);
  now = 601001;
  await context.maintainParty();
  assert.equal(calls[1].action, "leave");
  context.state.screen = "match";
  now += 15000;
  await context.maintainParty();
  assert.equal(calls[2], null);
});

test("late friend responses cannot populate or announce another account's list", async () => {
  let finish;
  let rendered = 0;
  let announced = 0;
  const state = { socialGeneration: 1, friendsSnapshot: null };
  const auth = { user: "Alice" };
  const context = createContext({ state, auth, friendsBusy: false,
    $: () => ({ textContent: "" }), document: { querySelectorAll: () => [] },
    fe: { friendsRequest: () => new Promise(resolve => { finish = resolve; }), friendNotification },
    renderFriends: () => rendered++, gameAudio: { social: () => announced++ } });
  runInContext(functionSource("refreshFriends"), context);
  const pending = context.refreshFriends();
  assert.equal(await context.refreshFriends(), false);
  auth.user = "Bobby";
  state.socialGeneration++;
  context.friendsBusy = false;
  finish([]);
  assert.equal(await pending, false);
  assert.equal(rendered, 0);
  assert.equal(announced, 0);
  assert.equal(state.friendsSnapshot, null);
  assert.equal(context.friendsBusy, false);
});

test("pickaxe swings use real swing events and weapon switching cannot fake a shot", () => {
  const audio = new GameAudio();
  const played = [];
  audio.play = name => played.push(name);
  const state = { phase: "ground", weapon: "Pickaxe", slot: 0, loaded: null, harvest_swings: 0, health: 100, materials: [0, 0, 0] };
  audio.update("match", state, 0);
  audio.update("match", { ...state, harvest_swings: 1 }, 1);
  assert.ok(played.some(name => name.startsWith("pickaxe_swing_")));
  audio.update("match", { ...state, harvest_swings: 1 }, 1.1);
  assert.equal(played.filter(name => name.startsWith("pickaxe_swing_")).length, 1);
  audio.update("match", { ...state, weapon: "Assault Rifle", slot: 1, loaded: 30 }, 2);
  audio.update("match", { ...state, weapon: "Pistol", slot: 2, loaded: 12 }, 3);
  assert.equal(played.includes("rifle"), false);
  audio.update("match", { ...state, weapon: "Assault Rifle", slot: 1, loaded: 30 }, 4);
  audio.update("match", { ...state, weapon: "Assault Rifle", slot: 1, loaded: 29 }, 5);
  assert.equal(played.filter(name => name === "rifle").length, 1);
  audio.update("match", { ...state, weapon: "Pistol", slot: 2, loaded: 16, fire_events: 0 }, 6);
  audio.update("match", { ...state, weapon: "Pistol", slot: 2, loaded: 16, fire_events: 1 }, 7);
  assert.equal(played.filter(name => name === "pistol").length, 1);
  audio.update("match", { ...state, weapon: "Submachine Gun", slot: 3, loaded: 25, fire_events: 1 }, 8);
  audio.update("match", { ...state, weapon: "Submachine Gun", slot: 3, loaded: 25, fire_events: 2 }, 9);
  assert.equal(played.filter(name => name === "submachine_gun").length, 1);
});

test("quickbar frames preserve the original source texture bytes", { skip: !qaFixturesAvailable("build-hud-assets") }, () => {
  for (const [variable, name] of [["quickbar", "Quickbar-Frame-Default"], ["keybind", "Keybind-Frame-L"]]) {
    const match = page.match(new RegExp(`--native-${variable}-frame: url\\("data:image/png;base64,([A-Za-z0-9+/=]+)"\\)`));
    assert.ok(match);
    assert.deepEqual(Buffer.from(match[1], "base64"), readFileSync(new URL(`../../qa/build-hud-assets/${name}.png`, import.meta.url)));
  }
});

test("HUD embeds the original building and quickbar textures unchanged", { skip: !qaFixturesAvailable("build-ui-native-assets") }, () => {
  const names = { b_wall: "T_BuildMode_Prefab_Wall_Large-64", b_floor: "T_BuildMode_Prefab_Floor_Large-64", b_stairs: "T_BuildMode_Prefab_Stair_Large-64", b_roof: "T_BuildMode_Prefab_Ceiling_Large-64", "build-mode": "Icon-QuickbarMode-Build-M", "keybind-small": "Keybind-Frame-S", "quickbar-selection": "Icon-BasicFrame-S" };
  for (const [variable, name] of Object.entries(names)) {
    const match = page.match(new RegExp(`--native-${variable}: url\\("data:image/png;base64,([A-Za-z0-9+/=]+)"\\)`));
    assert.ok(match, name);
    assert.deepEqual(Buffer.from(match[1], "base64"), readFileSync(new URL(`../../qa/build-ui-native-assets/${name}.png`, import.meta.url)));
  }
});

test("slash suggestions filter supported commands without requiring help", () => {
  assert.deepEqual(chatSuggestions("/").map(item => item.command), ["/dance", "/ridethepony", "/hoppindih", "/stopdance", "/clear"]);
  assert.deepEqual(chatSuggestions("/RI").map(item => item.command), ["/ridethepony"]);
  assert.deepEqual(chatSuggestions("/unknown"), []);
  assert.deepEqual(chatSuggestions("/dance anything"), []);
  assert.deepEqual(chatSuggestions("hello /"), []);
});

test("Season 1 thresholds preserve the original installed data table", { skip: !qaFixturesAvailable("season-native-data/rows.json") }, () => {
  const rows = JSON.parse(readFileSync(new URL("../../qa/season-native-data/rows.json", import.meta.url)));
  for (const [level, row] of Object.entries(rows)) assert.equal(SEASON_XP_THRESHOLDS[Number(level)], row.XpToNextLevel);
  assert.equal(SEASON_XP_THRESHOLDS[1], 100);
  assert.equal(SEASON_XP_THRESHOLDS[99], 9100);
  assert.equal(SEASON_XP_THRESHOLDS[100], undefined);
});

test("party widgets embed the original invite and leader textures", { skip: !qaFixturesAvailable("resource-icons-native") }, () => {
  for (const [variable, name] of [["party-add", "Shell_Top-PartyFrame-AddPlayer"], ["party-crown", "Shell-Top-Crown"]]) {
    const match = page.match(new RegExp(`--native-${variable}: url\\("data:image/png;base64,([A-Za-z0-9+/=]+)"\\)`));
    assert.ok(match, name);
    assert.deepEqual(Buffer.from(match[1], "base64"), readFileSync(new URL(`../../qa/resource-icons-native/${name}.png`, import.meta.url)));
  }
});

test("menu focus uses the active panel instead of the cloned header", () => {
  const panels = ["main", "settings", "controls"].map(name => ({ name, hidden: name !== "main", classList: { contains() { return this.owner.hidden; } } }));
  for (const panel of panels) panel.classList.owner = panel;
  const menu = { classList: { contains: () => false }, querySelectorAll(selector) { assert.equal(selector, ":scope > .menu-box"); return panels; } };
  const hidden = { classList: { contains: () => true } };
  const context = createContext({ state: { screen: "lobby" }, $: id => id === "menu" ? menu : hidden });
  runInContext(functionSource("activeLayer"), context);
  assert.equal(context.activeLayer(), panels[0]);
  panels[0].hidden = true;
  panels[1].hidden = false;
  assert.equal(context.activeLayer(), panels[1]);
  panels[1].hidden = true;
  panels[2].hidden = false;
  assert.equal(context.activeLayer(), panels[2]);
});

test("menu panels restore their opener and ignore an unavailable opener", () => {
  const document = { activeElement: null };
  const button = () => ({ focus() { document.activeElement = this; } });
  const opener = button();
  const first = button();
  const child = button();
  const state = { input: "pad" };
  const panels = new Map(["menu-main", "menu-settings", "menu-controls"].map(id => [id, {
    hidden: id !== "menu-main", buttons: id === "menu-main" ? [first, opener] : [child],
    classList: { contains() { return this.owner.hidden; }, toggle(name, value) { this.owner.hidden = value; } },
    contains(node) { return this.buttons.includes(node); }, querySelector() { return this.buttons[0]; }
  }]));
  for (const panel of panels.values()) panel.classList.owner = panel;
  const context = createContext({ state, document, $: id => panels.get(id), fe: { focusables: panel => panel.buttons }, selectSettingsTab() {} });
  runInContext(functionSource("showPanel"), context);
  document.activeElement = opener;
  context.showPanel("menu-settings");
  assert.equal(document.activeElement, child);
  context.showPanel("menu-main");
  assert.equal(document.activeElement, opener);
  assert.equal(state.menuPanelOpener, null);
  context.showPanel("menu-controls");
  panels.get("menu-main").buttons = [first];
  context.showPanel("menu-main");
  assert.equal(document.activeElement, first);
});

test("Chapter 5 HUD renders Society Medallion map zones, Zero Build overshield meters and Zero Build inventory", () => {
  const arcs = [];
  const strokes = [];
  const ctx = {
    setTransform() {}, fillRect() {}, drawImage() {}, beginPath() {}, rect() {}, fill() {}, save() {}, translate() {}, rotate() {}, restore() {}, setLineDash() {}, moveTo() {}, lineTo() {}, closePath() {},
    arc(x, y, r) { arcs.push([x, y, r]); },
    stroke() { strokes.push(this.strokeStyle); },
  };
  const mapNodes = {
    minimap: { clientWidth: 200, width: 200, height: 200, getContext: () => ctx },
    "minimap-box": { classList: { contains: () => false } },
    thumb: { width: 0 },
    "waypoint-status": { textContent: "" },
    "native-map-player": { complete: false, naturalWidth: 0 },
  };
  const mapContext = createContext({
    $: id => mapNodes[id],
    MAP: { size: 280000, xTop: 140000, yLeft: -140000 },
    state: { firstAsset: false, waypoint: null },
  });
  runInContext(functionSource("drawMinimap"), mapContext);
  mapContext.drawMinimap({ pos: [10000, 20000, 0], yaw: 0, phase: "ground", bus: { done: true }, storm: null, medallion_zones: [[10000, 20000, 6000]] });
  assert.equal(arcs.length, 1);
  assert.deepEqual(arcs[0].map(v => Math.round(v)), [100, 100, 40]);
  assert.ok(strokes.includes("#f5c644"));

  const create = (tag, text, className) => ({
    tag, textContent: text, className, dataset: {}, style: { setProperty() {} }, attributes: {}, children: [], events: {},
    classList: { toggle(name, enabled) { this[name] = enabled; } },
    append(...children) { this.children.push(...children); },
    replaceChildren(...children) { this.children = children; },
    setAttribute(name, value) { this.attributes[name] = value; },
    addEventListener(name, action) { this.events[name] = action; },
  });
  const roster = create("div");
  const rosterContext = createContext({ $: () => roster, element: create });
  runInContext(functionSource("renderTeamRoster"), rosterContext);
  rosterContext.renderTeamRoster({ online: true, zero_build: true, mode: "trio", team_members: [{ name: "Ally", overshield: 25, shield: 50, health: 80, alive: true }] });
  assert.equal(roster.children[0].children.length, 4);
  assert.equal(roster.children[0].children[1].className, "team-meter overshield");
  assert.equal(roster.children[0].children[1].attributes["aria-valuemax"], "50");
  assert.equal(roster.children[0].children[1].children[0].style.width, "50%");

  const invNodes = new Map();
  const invHud = {
    phase: "ground", ch5: true, zero_build: true, medallions: 2,
    slots: [{ name: "Pickaxe" }, { name: "Striker AR", rarity: "Mythic", loaded: 30, damage: 29, reload: 1.9 }, {}, {}, {}, {}],
    materials: [99, 99, 99], ammo: [18, 60, 0],
  };
  const invContext = createContext({
    state: { inventoryOpen: true, inventorySlot: 1, hud: invHud },
    $: id => { if (!invNodes.has(id)) invNodes.set(id, create("div")); return invNodes.get(id); },
    element: create, art: () => "", WEAPON_ART: { "Striker AR": "w_rifle" }, RARITY_COLORS: { Mythic: "#e3b330" },
  });
  runInContext(functionSource("renderInventory"), invContext);
  invContext.renderInventory(invHud);
  assert.equal(invNodes.get("inventory-resources").textContent, "Society Medallions 2/5 | Light ammo 18 · Medium ammo 60 · Shells 0");
  assert.equal(invNodes.get("inventory-resources").classList.hidden, false);
});
