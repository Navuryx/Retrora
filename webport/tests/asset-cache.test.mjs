import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { assetCacheKey, openAssetCache } from "../winterfest/asset-cache.js";
import { loadAsset, loadGroup } from "../winterfest/startup.js";

const base = new URL("https://retrora.lol/play/28.01/");
const payload = new Uint8Array([1, 2, 3, 4]);

function asset(id = "test", bytes = payload) {
  return { id, url: `assets/${id}.glb`, bytes: bytes.byteLength, sha256: createHash("sha256").update(bytes).digest("hex") };
}

function manifest(items = [asset()], revision = "0123456789ab") {
  return { revision, assets: new Map(items.map(item => [item.id, item])), startup_assets: items.map(item => item.id) };
}

function memoryStorage() {
  const stores = new Map();
  return {
    stores,
    async open(name) {
      if (!stores.has(name)) {
        const records = new Map();
        stores.set(name, {
          records,
          async match(key) { return records.get(key)?.clone(); },
          async put(key, response) { records.set(key, response.clone()); },
          async delete(key) { return records.delete(key); }
        });
      }
      return stores.get(name);
    },
    async keys() { return Array.from(stores.keys()); },
    async delete(name) { return stores.delete(name); }
  };
}

test("a fresh Winterfest visit reuses verified persistent bytes without a download", async () => {
  const storage = memoryStorage();
  let requests = 0;
  const fetcher = async () => { requests++; return new Response(payload); };
  const release = manifest();
  for (let visit = 0; visit < 2; visit++) {
    const memory = new Map();
    await loadGroup(release, "startup_assets", base, memory, new AbortController().signal, () => {}, fetcher, storage);
    assert.deepEqual(memory.get("test"), payload);
  }
  assert.equal(requests, 1);
});

test("changed content is isolated and cache retirement preserves another build", async () => {
  const storage = memoryStorage();
  await storage.open("retrora-paks-1.8.1");
  const first = asset();
  const changed = asset("test", new Uint8Array([4, 3, 2, 1]));
  assert.notEqual(assetCacheKey(first, base), assetCacheKey(changed, base));
  for (const revision of ["111111111111", "222222222222", "333333333333"]) {
    await loadGroup(manifest([first], revision), "startup_assets", base, new Map(), new AbortController().signal, () => {}, async () => new Response(payload), storage);
  }
  assert.deepEqual(await storage.keys(), ["retrora-paks-1.8.1", "retrora-winterfest-28.01-v1-222222222222", "retrora-winterfest-28.01-v1-333333333333"]);
  await assert.rejects(openAssetCache("../1.8.1", storage), /revision/);
});

test("same-size corrupted cache bytes are replaced only by a verified response", async () => {
  const storage = memoryStorage();
  const store = await openAssetCache("0123456789ab", storage);
  const item = asset();
  const key = assetCacheKey(item, base);
  await store.cache.put(key, new Response(new Uint8Array([1, 2, 3, 9])));
  let requests = 0;
  const bytes = await loadAsset(item, base, new AbortController().signal, () => {}, async () => { requests++; return new Response(payload); }, store);
  assert.equal(requests, 1);
  assert.deepEqual(bytes, payload);
  assert.deepEqual(new Uint8Array(await (await store.cache.match(key)).arrayBuffer()), payload);
  await store.cache.delete(key);
  await assert.rejects(loadAsset(item, base, new AbortController().signal, () => {}, async () => new Response(new Uint8Array([1, 2, 3, 8])), store), /verification/);
  assert.equal(await store.cache.match(key), undefined);
});

test("blocked or full storage still permits a verified download", async () => {
  const blocked = { async open() { throw new Error("Storage blocked"); } };
  assert.equal(await openAssetCache("0123456789ab", blocked), null);
  const memory = new Map();
  await loadGroup(manifest(), "startup_assets", base, memory, new AbortController().signal, () => {}, async () => new Response(payload), blocked);
  assert.deepEqual(memory.get("test"), payload);
  const store = { cache: { async match() {}, async put() { throw new Error("Quota exceeded"); } } };
  assert.deepEqual(await loadAsset(asset(), base, new AbortController().signal, () => {}, async () => new Response(payload), store), payload);
});

test("cancelling a cached stream cancels its reader without a network retry", async () => {
  const controller = new AbortController();
  let cancelled = false;
  let requested = false;
  const response = new Response(new ReadableStream({ start() { setImmediate(() => controller.abort(new Error("Cancelled cached read"))); }, cancel() { cancelled = true; } }));
  const store = { cache: { async match() { return response; } } };
  await assert.rejects(loadAsset(asset(), base, controller.signal, () => {}, async () => { requested = true; return new Response(payload); }, store), /Cancelled cached read/);
  assert.equal(cancelled, true);
  assert.equal(requested, false);
});

test("asset downloads run four at a time with monotonic progress", async () => {
  const release = manifest(Array.from({ length: 9 }, (_, index) => asset(`asset-${index}`)));
  let active = 0;
  let peak = 0;
  const progress = [];
  const fetcher = async () => {
    active++;
    peak = Math.max(peak, active);
    await new Promise(resolve => setImmediate(resolve));
    active--;
    return new Response(payload);
  };
  const memory = new Map();
  await loadGroup(release, "startup_assets", base, memory, new AbortController().signal, value => progress.push(value), fetcher, memoryStorage());
  assert.equal(peak, 4);
  assert.equal(memory.size, 9);
  assert.equal(progress.at(-1), 1);
  assert.ok(progress.every((value, index) => value >= 0 && value <= 1 && (!index || value >= progress[index - 1])));
});

test("one failed download aborts the other workers and leaves no late memory writes", async () => {
  const release = manifest(Array.from({ length: 9 }, (_, index) => asset(`asset-${index}`)));
  let started = 0;
  let cancelled = 0;
  const memory = new Map();
  const fetcher = async (url, { signal }) => {
    started++;
    if (url.pathname.endsWith("asset-0.glb")) throw new Error("Download failed");
    signal.throwIfAborted();
    return new Promise((resolve, reject) => signal.addEventListener("abort", () => { cancelled++; reject(signal.reason); }, { once: true }));
  };
  await assert.rejects(loadGroup(release, "startup_assets", base, memory, new AbortController().signal, () => {}, fetcher, memoryStorage()), /Download failed/);
  assert.ok(started <= 4);
  assert.ok(cancelled > 0);
  assert.equal(memory.size, 0);
});
