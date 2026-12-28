const PREFIX = "retrora-winterfest-28.01-v1-";

async function optionalStorage(action) {
  let timer;
  try {
    return await Promise.race([Promise.resolve().then(action), new Promise(resolve => { timer = setTimeout(() => resolve(null), 500); })]);
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

export async function openAssetCache(revision, storage) {
  if (!/^[a-f0-9]{12}$/.test(revision || "")) throw new Error("The asset cache revision is invalid.");
  try {
    const owner = storage ?? globalThis.caches;
    if (!owner) return null;
    const name = PREFIX + revision;
    const cache = await optionalStorage(() => owner.open(name));
    return cache ? { owner, name, cache } : null;
  } catch {
    return null;
  }
}

export function assetCacheKey(asset, base) {
  const url = new URL(asset.url, base);
  url.searchParams.set("retrora-sha256", asset.sha256);
  return url.href;
}

export async function readCachedAsset(store, key) {
  return store ? optionalStorage(() => store.cache.match(key)) : null;
}

export async function forgetCachedAsset(store, key) {
  if (store) await optionalStorage(() => store.cache.delete(key));
}

export async function saveCachedAsset(store, key, bytes, sha256) {
  if (store) await optionalStorage(() => store.cache.put(key, new Response(bytes, { headers: { "content-type": "application/octet-stream", "content-length": String(bytes.byteLength), "x-retrora-sha256": sha256 } })));
}

export async function trimAssetCaches(store) {
  if (!store) return;
  const names = await optionalStorage(() => store.owner.keys());
  if (!Array.isArray(names)) return;
  const previous = names.filter(name => name.startsWith(PREFIX) && name !== store.name);
  await Promise.all(previous.slice(0, -1).map(name => optionalStorage(() => store.owner.delete(name))));
}
