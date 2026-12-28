import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createHash } from "node:crypto";
import { loadAsset, loadGroup, restoreAccount, validateManifest, withDeadline } from "../winterfest/startup.js";
import { cameraMatrix, createLobbyClock, readGeometry } from "../winterfest/lobby.js";
import { lobbyMaterials } from "../winterfest/materials.js";
import { readRig, readIdle, poseRig } from "../winterfest/character.js";
import { Auth, apiBase, accountHome, readKey, forget } from "../winterfest/account.js";

const manifestPath = new URL("../winterfest/startup.json", import.meta.url);
const original = JSON.parse(readFileSync(manifestPath, "utf8"));

test("Winterfest app imports each local module with the current build version", () => {
  const source = readFileSync(new URL("../winterfest/app.js", import.meta.url), "utf8");
  const imports = [...source.matchAll(/^import .* from "([^"]+)";$/gm)].map(match => match[1]);
  assert.ok(imports.length >= 12);
  assert.ok(imports.every(path => path.endsWith("?v=__BUILD__")), "A local module import can retain stale code after a deployment.");
});

test("Winterfest lobby keeps a steady thirty-frame cadence across display refresh rates", () => {
  for (const refresh of [30, 60, 90, 120, 144]) {
    const clock = createLobbyClock();
    const rendered = [];
    for (let frame = 0; frame <= refresh * 10; frame++) {
      const elapsed = clock(frame * 1000 / refresh);
      if (elapsed !== null) rendered.push(elapsed);
    }
    assert.equal(rendered.length, 301, `${refresh} Hz must retain the target cadence`);
    assert.ok(Math.abs(rendered.at(-1) - 10) < 0.000001);
    assert.ok(rendered.every((time, index) => index === 0 || time > rendered[index - 1]));
  }
  const jittered = createLobbyClock();
  let rendered = 0;
  for (let frame = 0; frame <= 600; frame++) {
    const time = frame * 1000 / 60 + (frame % 2 ? 1.2 : 0);
    if (jittered(time) !== null) rendered++;
  }
  assert.equal(rendered, 301);
});

test("Winterfest lobby pauses hidden animation and bounds interrupted frames", () => {
  const clock = createLobbyClock();
  assert.equal(clock(0), 0);
  assert.equal(clock(-100), null);
  const first = clock(1000 / 30);
  assert.ok(Math.abs(first - 1 / 30) < 0.000001);
  assert.equal(clock(1000, false), null);
  assert.equal(clock(61000, false), null);
  assert.equal(clock(62000), first);
  const resumed = clock(62000 + 1000 / 30);
  assert.ok(Math.abs(resumed - 2 / 30) < 0.000001);
  assert.ok(Math.abs(clock(72000) - resumed - 0.25) < 0.000001);
  assert.throws(() => clock(NaN), /frame time/);
});

test("Winterfest wallet validates persistent balances and rejects another session's response", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const values = new Map([["retrora.access", "original-access"]]);
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: { getItem: key => values.get(key) } });
  try {
    const auth = new Auth("https://api.retrora.org");
    auth.user = "WinterfestTester";
    auth.call = async (path, options) => {
      assert.equal(path, "/api/v1/game/item-shop");
      assert.equal(options.cache, "no-store");
      assert.equal(options.headers.authorization, "Bearer original-access");
      return { balance: 45500 };
    };
    assert.equal(await auth.wallet(), 45500);
    for (const balance of [-1, 1.5, NaN, "45500", Number.MAX_SAFE_INTEGER + 1, undefined]) {
      auth.call = async () => ({ balance });
      await assert.rejects(auth.wallet(), /invalid V-Bucks/);
    }
    let release;
    auth.call = () => new Promise(resolve => { release = resolve; });
    const pending = auth.wallet();
    values.set("retrora.access", "another-account");
    release({ balance: 987654 });
    await assert.rejects(pending, /sign-in changed/);
  } finally {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous); else delete globalThis.localStorage;
  }
});

test("Winterfest wallet refreshes an expired session once and verifies its account", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const values = new Map([["retrora.access", "expired"], ["retrora.refresh", "saved-refresh"]]);
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: { getItem: key => values.get(key), setItem: (key, value) => values.set(key, value), removeItem: key => values.delete(key) } });
  try {
    const auth = new Auth("https://api.retrora.org");
    auth.user = "WinterfestTester";
    let requests = 0, refreshes = 0, profileUser = auth.user;
    auth.call = async (path, options) => {
      if (path.endsWith("/refresh")) { refreshes++; return { access: "fresh-access" }; }
      if (path.endsWith("/me")) return { username: profileUser };
      requests++;
      if (options.headers.authorization === "Bearer expired") throw Object.assign(new Error("Expired"), { status: 401 });
      return { balance: 2023 };
    };
    assert.equal(await auth.wallet(), 2023);
    assert.equal(requests, 2);
    assert.equal(refreshes, 1);
    values.set("retrora.access", "expired");
    profileUser = "AnotherPlayer";
    await assert.rejects(auth.wallet(), /sign-in changed/);
    assert.equal(requests, 3);
    values.set("retrora.access", "expired");
    auth.user = "WinterfestTester";
    profileUser = auth.user;
    auth.call = async () => { requests++; throw Object.assign(new Error("Expired"), { status: 401 }); };
    const before = requests;
    await assert.rejects(auth.wallet(), /Expired/);
    assert.equal(requests - before, 2);
    auth.call = async path => {
      if (path.endsWith("/refresh")) {
        values.set("retrora.access", "another-account-access");
        return { access: "stale-refresh-response" };
      }
      throw Object.assign(new Error("Expired"), { status: 401 });
    };
    await assert.rejects(auth.wallet(), /sign-in changed/);
    assert.equal(values.get("retrora.access"), "another-account-access");
  } finally {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous); else delete globalThis.localStorage;
  }
});

test("Winterfest account storage fallback and refresh preserve account boundaries", async () => {
  const previousLocal = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const previousSession = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const values = new Map([["retrora.refresh", "original-session"]]);
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: { getItem() { throw new Error("Storage blocked"); }, setItem() { throw new Error("Storage blocked"); }, removeItem() {} } });
  Object.defineProperty(globalThis, "sessionStorage", { configurable: true, value: { getItem: key => values.get(key), setItem: (key, value) => values.set(key, value), removeItem: key => values.delete(key) } });
  try {
    const auth = new Auth("https://api.retrora.org");
    auth.call = async () => ({ access: "new-access", refresh: "new-refresh" });
    assert.equal(await auth.refresh(), "new-access");
    assert.equal(readKey("retrora.access"), "new-access");
    assert.equal(readKey("retrora.refresh"), "new-refresh");
    auth.call = async () => { values.set("retrora.refresh", "another-account"); return { access: "wrong-access" }; };
    await assert.rejects(auth.refresh(), /sign-in changed/);
    assert.equal(readKey("retrora.access"), "new-access");
    auth.call = async () => ({ username: "<script>alert(1)</script>", is_admin: "true" });
    await auth.me("new-access");
    assert.equal(auth.admin, false);
    auth.call = async () => ({ username: "" });
    await assert.rejects(auth.me("new-access"), /invalid player profile/);
    forget();
    assert.equal(values.size, 0);
    assert.equal(accountHome({ hostname: "retrora.lol" }), "/portal/");
    assert.equal(apiBase(new URLSearchParams("api=https://untrusted.example"), { hostname: "retrora.lol" }), "https://api.retrora.org");
    assert.equal(apiBase(new URLSearchParams("api=http://127.0.0.1:8793"), { hostname: "127.0.0.1" }), "http://127.0.0.1:8793");
  } finally {
    if (previousLocal) Object.defineProperty(globalThis, "localStorage", previousLocal); else delete globalThis.localStorage;
    if (previousSession) Object.defineProperty(globalThis, "sessionStorage", previousSession); else delete globalThis.sessionStorage;
  }
});

test("Winterfest startup rejects other builds, unsafe URLs and inconsistent asset groups", () => {
  assert.equal(validateManifest(original).assets.size, 94);
  assert.equal(validateManifest(original).wallet_icon, "wallet-icon");
  for (const mutate of [value => value.build = "1.8.1", value => value.assets[0].url = "../frontend.js",
    value => value.assets[0].url = "https://example.com/file", value => value.assets.push(value.assets[0]),
    value => value.startup_assets = ["missing"], value => value.assets[0].bytes = Infinity,
    value => value.wallet_icon = "lobby-scene",
    value => value.interface_wordmark = "wallet-icon",
    value => value.startup_assets = value.startup_assets.filter(id => id !== value.interface_wordmark),
    value => value.store_art["1000"] = "lobby-scene",
    value => value.store_art["1000"] = value.store_art["2800"],
    value => value.store_assets[1] = value.store_assets[0],
    value => value.store_presentation.source = "replacement.uasset",
    value => value.store_presentation.width = 346,
    value => value.store_presentation.base_color = "not-a-color",
    value => value.startup_assets = value.startup_assets.filter(id => id !== value.wallet_icon),
    value => value.assets[0].sha256 = "not-a-hash"]) {
    const changed = structuredClone(original);
    mutate(changed);
    assert.throws(() => validateManifest(changed));
  }
});

test("the interface wordmark retains the original exported pixels and dimensions", () => {
  const manifest = validateManifest(original);
  const asset = manifest.assets.get(manifest.interface_wordmark);
  const bytes = readFileSync(new URL("../winterfest/" + asset.url, import.meta.url));
  assert.equal(bytes.readUInt32BE(16), 1024);
  assert.equal(bytes.readUInt32BE(20), 256);
  assert.equal(bytes[25], 6);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), asset.sha256);
  assert.equal(asset.source_paths[0], "FortniteGame/Content/UI/Foundation/Textures/Logo/T-Logo-Wordmark-1024x256.png");
});

test("original store artwork remains verified and separate from startup downloads", async () => {
  const manifest = validateManifest(original);
  const cache = new Map();
  for (const amount of [1000, 2800, 13500]) {
    const id = manifest.store_art[amount];
    const asset = manifest.assets.get(id);
    assert.equal(manifest.startup_assets.includes(id), false);
    assert.equal(manifest.lobby_assets.includes(id), false);
    assert.deepEqual([asset.width, asset.height], [520, 520]);
    assert.deepEqual(asset.source_paths, [`FortniteGame/Content/UI/Foundation/Textures/Founders/T_VBucks_Tile_${amount}_New.png`]);
  }
  await loadGroup(manifest, "store_assets", manifestPath, cache, new AbortController().signal, () => {}, async url => new Response(readFileSync(url)));
  assert.equal(cache.size, 3);
});

test("temporary account failures preserve sign-in and an expired session refreshes once", async () => {
  const keys = new Map([["retrora.access", "old"], ["retrora.refresh", "refresh"]]);
  let cleared = false;
  const read = key => keys.get(key);
  const clear = () => { cleared = true; };
  await assert.rejects(restoreAccount({ me: async () => { throw new Error("Network disconnected"); } }, read, clear));
  assert.equal(cleared, false);
  let refreshed = 0;
  const auth = { me: async token => { if (token === "old") throw Object.assign(new Error("Expired"), { status: 401 }); },
    refresh: async () => { refreshed++; keys.set("retrora.access", "new"); return "new"; } };
  assert.equal(await restoreAccount(auth, read, clear), true);
  assert.equal(refreshed, 1);
  assert.equal(cleared, false);
  auth.refresh = async () => { throw Object.assign(new Error("Expired refresh"), { status: 401 }); };
  keys.set("retrora.access", "old");
  assert.equal(await restoreAccount(auth, read, clear), false);
  assert.equal(cleared, true);
});

test("account changes during validation cannot open the previous player's lobby", async () => {
  let access = "first";
  const auth = { me: async () => { access = "second"; } };
  await assert.rejects(restoreAccount(auth, () => access, () => {}), /sign-in changed/);
});

test("asset verification rejects truncation, extra bytes and changed contents", async () => {
  const bytes = new Uint8Array([1, 2, 3, 4]);
  const asset = { url: "assets/test.glb", bytes: 4, sha256: createHash("sha256").update(bytes).digest("hex") };
  const base = new URL("https://retrora.lol/play/28.01/");
  assert.deepEqual(await loadAsset(asset, base, new AbortController().signal, () => {}, async () => new Response(bytes)), bytes);
  for (const invalid of [new Uint8Array([1]), new Uint8Array([1, 2, 3, 4, 5]), new Uint8Array([1, 2, 3, 5])]) {
    await assert.rejects(loadAsset(asset, base, new AbortController().signal, () => {}, async () => new Response(invalid)));
  }
});

test("download groups reuse verified files and abort cancelled starts", async () => {
  const manifest = validateManifest(original);
  const cache = new Map();
  let fetched = 0;
  const fetcher = async url => { fetched++; return new Response(readFileSync(url)); };
  for (let count = 0; count < 2; count++) await loadGroup(manifest, "startup_assets", manifestPath, cache, new AbortController().signal, () => {}, fetcher);
  assert.equal(fetched, manifest.startup_assets.length);
  const cancelled = new AbortController();
  cancelled.abort();
  await assert.rejects(loadGroup(manifest, "startup_assets", manifestPath, cache, cancelled.signal, () => {}, fetcher));
});

test("network deadlines and parent cancellation abort pending requests", async () => {
  const waiting = signal => new Promise((resolve, reject) => signal.addEventListener("abort", () => reject(signal.reason), { once: true }));
  await assert.rejects(withDeadline(waiting, null, 5), /timed out/);
  const parent = new AbortController();
  const pending = withDeadline(waiting, parent.signal);
  parent.abort(new Error("Cancelled"));
  await assert.rejects(pending, /Cancelled/);
});

test("every packaged original lobby model loads and invalid models or projections fail", () => {
  const manifest = validateManifest(original);
  let models = 0;
  for (const asset of manifest.assets.values()) {
    if (asset.kind !== "mesh") continue;
    const bytes = readFileSync(new URL("../winterfest/" + asset.url, import.meta.url));
    assert.ok(readGeometry(bytes).length > 0);
    models++;
  }
  assert.equal(models, 13);
  assert.throws(() => readGeometry(new Uint8Array(5)));
  const camera = { position: [52.27417, 125912.695, 89.24997], rotation: [0.870931, -88.071945, 0.008899], horizontal_fov: 52 };
  assert.ok(cameraMatrix(camera, 16 / 9).every(Number.isFinite));
  assert.throws(() => cameraMatrix(camera, 0));
  assert.throws(() => cameraMatrix({ ...camera, horizontal_fov: 0 }, 1));
});

test("lobby floor and platform materials retain their original texture bindings and values", () => {
  const manifest = validateManifest(original);
  const cache = new Map([...manifest.assets.values()].map(asset => [asset.id, readFileSync(new URL("../winterfest/" + asset.url, import.meta.url))]));
  const materials = lobbyMaterials(manifest, cache);
  assert.equal(materials.size, 5);
  const floor = materials.get("M_Lobby_Floor");
  const pad = materials.get("M_Lobby_Pad_Floating");
  assert.equal(floor.metalness, 0.85);
  assert.deepEqual(floor.tint, [1.5, 1.5, 1.5]);
  assert.ok(manifest.assets.get(floor.diffuse).source_paths.some(path => path.endsWith("/T_Lobby_Floor_C.png")));
  assert.ok(manifest.assets.get(pad.normal).source_paths.some(path => path.endsWith("/T_LobbyLightDisc_Floating_N.png")));
  assert.ok(manifest.assets.get(pad.emissive).source_paths.some(path => path.endsWith("/T_LobbyLightDisc_Floating_E.png")));
  assert.equal(pad.glowPower, 0.01);
  const missing = new Map(cache);
  missing.delete(pad.normal);
  assert.throws(() => lobbyMaterials(manifest, missing), /missing/);
});

test("original Recruit rigs animate continuously without invalid or exploding vertices", () => {
  const load = id => readFileSync(new URL("../winterfest/" + original.assets.find(asset => asset.id === id).url, import.meta.url));
  const scene = JSON.parse(load("lobby-scene"));
  const metadata = JSON.parse(load(scene.character.animation));
  const idle = readIdle(metadata, load(metadata.payload));
  assert.equal(idle.frames, 321);
  assert.equal(idle.bones.length, 279);
  assert.throws(() => readIdle(metadata, load(metadata.payload).subarray(4)), /Invalid/);
  const rigCounts = [];
  for (const id of scene.character.rigs) {
    const rig = readRig(load(id));
    rigCounts.push(rig.joints.length);
    const initial = poseRig(rig, idle, 0);
    assert.deepEqual(initial, poseRig(rig, idle, idle.duration));
    assert.ok(poseRig(rig, idle, 2).some((value, index) => Math.abs(value - initial[index]) > 0.005));
    for (const seconds of [0, 2, 5, 10.665]) {
      const palette = poseRig(rig, idle, seconds);
      for (const part of rig.parts) for (let vertex = 0; vertex < part.positions.length / 3; vertex++) {
        const point = [0, 0, 0];
        for (let influence = 0; influence < 4; influence++) {
          const offset = part.joints[vertex * 4 + influence] * 16;
          const weight = part.weights[vertex * 4 + influence];
          for (let axis = 0; axis < 3; axis++) point[axis] += weight * (palette[offset + axis] * part.positions[vertex * 3]
            + palette[offset + 4 + axis] * part.positions[vertex * 3 + 1] + palette[offset + 8 + axis] * part.positions[vertex * 3 + 2] + palette[offset + 12 + axis]);
        }
        assert.ok(point.every(value => Number.isFinite(value) && Math.abs(value) < 2.5));
        assert.ok(point[1] > -0.1 && point[1] < 2.2);
      }
    }
    assert.throws(() => readRig(load(id).subarray(0, 32)), /Invalid/);
    assert.throws(() => poseRig(rig, idle, Infinity), /Invalid/);
  }
  assert.deepEqual(rigCounts, [83, 47]);
});
