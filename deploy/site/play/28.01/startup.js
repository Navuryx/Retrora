import { assetCacheKey, forgetCachedAsset, openAssetCache, readCachedAsset, saveCachedAsset, trimAssetCaches } from "./asset-cache.js";

export const SOURCE_BUILD = "++Fortnite+Release-28.01-CL-30313795";

export function validateManifest(value) {
  if (!value || value.schema !== 1 || value.build !== "28.01" || value.source_build !== SOURCE_BUILD
      || !/^[a-f0-9]{12}$/.test(value.revision || "") || !Array.isArray(value.assets)
      || value.assets.length < 1 || value.assets.length > 128) throw new Error("The Winterfest release manifest is invalid.");
  const assets = new Map();
  const urls = new Set();
  let total = 0;
  for (const asset of value.assets) {
    if (!asset || !/^[a-z0-9-]{1,80}$/.test(asset.id || "") || assets.has(asset.id)
        || !["image", "scene", "mesh", "material", "rig", "animation", "frames", "font", "environment"].includes(asset.kind)
        || typeof asset.url !== "string" || !/^assets\/[a-zA-Z0-9_.-]+$/.test(asset.url) || urls.has(asset.url)
        || !Number.isSafeInteger(asset.bytes) || asset.bytes < 1 || asset.bytes > 32 * 1024 * 1024
        || !/^[a-f0-9]{64}$/.test(asset.sha256 || "")) throw new Error("A Winterfest asset record is invalid.");
    total += asset.bytes;
    if (total > 128 * 1024 * 1024) throw new Error("The Winterfest lobby exceeds its download limit.");
    assets.set(asset.id, Object.freeze({ ...asset }));
    urls.add(asset.url);
  }
  for (const field of ["startup_assets", "lobby_assets"]) {
    if (!Array.isArray(value[field]) || !value[field].length || value[field].length > 128
        || new Set(value[field]).size !== value[field].length || value[field].some(id => !assets.has(id))) {
      throw new Error("The Winterfest asset groups are incomplete.");
    }
  }
  if (value.social_assets !== undefined || value.social_icons !== undefined || value.social_presentation !== undefined) {
    const names = ["online", "addfriend", "add", "search", "tagstab", "mic", "settings", "exit"], presentation = value.social_presentation;
    if (!Array.isArray(value.social_assets) || value.social_assets.length !== names.length || new Set(value.social_assets).size !== names.length
        || !value.social_icons || Object.keys(value.social_icons).length !== names.length || new Set(names.map(name => value.social_icons[name])).size !== names.length || names.some(name => {
          const asset = assets.get(value.social_icons[name]);
          return asset?.kind !== "image" || !value.social_assets.includes(asset.id) || value.startup_assets.includes(asset.id) || value.lobby_assets.includes(asset.id)
            || !Number.isSafeInteger(asset.width) || !Number.isSafeInteger(asset.height) || asset.width < 1 || asset.height < 1 || asset.width > 512 || asset.height > 512
            || asset.source_paths?.length !== 1 || (!/^FortniteGame\/Content\/UI\/Sidebar\/[A-Za-z0-9_/-]+\.uasset$/.test(asset.source_paths[0]) && asset.source_paths[0] !== "FortniteGame/Content/UI/SocialPanel/Art/Textures/T_UI_Icon_MicLocked.uasset")
            || !/^[a-f0-9]{64}$/.test(asset.source_asset_sha256 || "");
        }) || !presentation || presentation.source !== "FortniteGame/Content/UI/Sidebar/SidebarRight.uasset" || !/^[a-f0-9]{64}$/.test(presentation.source_sha256 || "")
        || presentation.panel_width !== 550 || presentation.rail_width !== 96 || presentation.header_height !== 120 || presentation.title_size !== 32
        || presentation.sdf_min !== 0.1 || presentation.sdf_max !== 0.5 || !/^[a-f0-9]{6}$/i.test(presentation.rail_color || "")
        || [presentation.header_colors, presentation.background_colors].some(colors => !Array.isArray(colors) || colors.length !== 2 || colors.some(color => !/^[a-f0-9]{6}$/i.test(color)))) throw new Error("The original Social presentation is invalid.");
  }
  if (value.lobby_lighting !== undefined) {
    const lighting = value.lobby_lighting, key = lighting?.directional;
    if (!lighting || assets.get(lighting.environment)?.kind !== "environment" || !value.lobby_assets.includes(lighting.environment) || value.startup_assets.includes(lighting.environment)
        || !Number.isFinite(lighting.rotation) || Math.abs(lighting.rotation) > 360 || !Number.isFinite(lighting.intensity) || lighting.intensity < 0 || lighting.intensity > 100
        || !/^[a-f0-9]{64}$/.test(lighting.source_scene_sha256 || "") || !key
        || !Array.isArray(key.direction) || key.direction.length !== 3 || key.direction.some(value => !Number.isFinite(value)) || Math.abs(Math.hypot(...key.direction) - 1) > 0.001
        || !Array.isArray(key.color) || key.color.length !== 3 || key.color.some(value => !Number.isFinite(value) || value < 0 || value > 1)
        || !Number.isFinite(key.intensity) || key.intensity < 0 || key.intensity > 100) throw new Error("The original lobby environment is invalid.");
  }
  if (!value.startup_assets.includes(value.startup_art) || assets.get(value.startup_art)?.kind !== "image"
      || assets.get("lobby-scene")?.kind !== "scene" || !value.lobby_assets.includes("lobby-scene")) {
    throw new Error("Winterfest startup or lobby data is missing.");
  }
  if (!Array.isArray(value.interface_fonts) || value.interface_fonts.length !== 5
      || new Set(value.interface_fonts.map(font => `${font.family}:${font.weight}`)).size !== 5
      || value.interface_fonts.some(font => !["Winterfest Burbank Condensed", "Winterfest Burbank Regular", "Winterfest Burbank Small", "Winterfest Noto Sans"].includes(font.family)
        || !["400", "700", "900"].includes(font.weight) || assets.get(font.asset)?.kind !== "font" || !value.startup_assets.includes(font.asset))) throw new Error("The original Winterfest interface fonts are incomplete.");
  if (value.wallet_icon !== undefined && (assets.get(value.wallet_icon)?.kind !== "image" || !value.startup_assets.includes(value.wallet_icon))) throw new Error("The original Winterfest currency icon is unavailable.");
  if (value.interface_wordmark !== undefined) {
    const wordmark = assets.get(value.interface_wordmark);
    if (wordmark?.kind !== "image" || !value.startup_assets.includes(wordmark.id) || wordmark.width !== 1024 || wordmark.height !== 256
        || !/^[a-f0-9]{64}$/.test(wordmark.source_asset_sha256 || "") || wordmark.source_paths?.length !== 1
        || wordmark.source_paths[0] !== "FortniteGame/Content/UI/Foundation/Textures/Logo/T-Logo-Wordmark-1024x256.png") throw new Error("The original Winterfest wordmark is invalid.");
  }
  if (value.store_art !== undefined || value.store_assets !== undefined || value.store_presentation !== undefined) {
    const amounts = ["1000", "2800", "13500"];
    const layout = value.store_presentation;
    if (!value.store_art || Object.keys(value.store_art).length !== amounts.length || !Array.isArray(value.store_assets)
        || value.store_assets.length !== amounts.length || new Set(value.store_assets).size !== amounts.length
        || new Set(amounts.map(amount => value.store_art[amount])).size !== amounts.length
        || amounts.some(amount => {
          const asset = assets.get(value.store_art[amount]);
          return asset?.kind !== "image" || !value.store_assets.includes(asset.id)
            || asset.width !== 520 || asset.height !== 520 || !/^[a-f0-9]{64}$/.test(asset.source_asset_sha256 || "")
            || asset.source_paths?.length !== 1 || asset.source_paths[0] !== `FortniteGame/Content/UI/Foundation/Textures/Founders/T_VBucks_Tile_${amount}_New.png`
            || value.startup_assets.includes(asset.id) || value.lobby_assets.includes(asset.id);
        })
        || !layout || layout.source !== "FortniteGame/Content/UI/Frontend/StoreMain/StoreMain_MTXOffer.uasset"
        || !/^[a-f0-9]{64}$/.test(layout.source_asset_sha256 || "")
        || layout.width !== 345 || layout.height !== 608 || layout.amount_size !== 32 || layout.footer_height !== 72
        || [layout.base_color, layout.footer_color, layout.price_color].some(color => !/^[a-f0-9]{6}$/i.test(color || ""))) throw new Error("The original Winterfest store presentation is invalid.");
  }
  return Object.freeze({ ...value, assets });
}

export async function loadInterfaceFonts(manifest, cache, signal) {
  const fonts = manifest.interface_fonts.map(font => {
    const bytes = cache.get(font.asset);
    if (!bytes || bytes.length > 4 * 1024 * 1024) throw new Error("An original interface font is missing or too large.");
    return new FontFace(font.family, bytes.slice().buffer, { weight: font.weight, style: "normal" });
  });
  try {
    await withDeadline(async deadline => {
      const pending = Promise.all(fonts.map(font => font.load()));
      await Promise.race([pending, new Promise((resolve, reject) => deadline.addEventListener("abort", () => reject(deadline.reason), { once: true }))]);
    }, signal);
    signal.throwIfAborted();
    for (const font of fonts) document.fonts.add(font);
    return { dispose() { for (const font of fonts) document.fonts.delete(font); } };
  } catch (error) {
    for (const font of fonts) document.fonts.delete(font);
    throw error;
  }
}

/// Resolves once an image is usable, and never hangs.
///
/// `HTMLImageElement.decode()` can return a promise that never settles even when the image is
/// already complete with a natural size - observed in headless Chromium on a valid 1024x256 PNG
/// blob. Awaiting it directly blocked the whole boot on `LOADING...` forever. The image is usable
/// when it is `complete` with a non-zero natural size, so that is the condition this waits for,
/// with `decode()` raced against a short timer rather than trusted.
export async function settleImage(image, milliseconds = 4000) {
  if (image.complete && image.naturalWidth > 0) return;
  let timer;
  try {
    await Promise.race([
      image.decode().catch(() => {}),
      new Promise(resolve => { timer = setTimeout(resolve, milliseconds); }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export async function withDeadline(action, parent, milliseconds = 20000) {
  const controller = new AbortController();
  const abort = () => controller.abort(parent?.reason);
  if (parent?.aborted) abort();
  else parent?.addEventListener("abort", abort, { once: true });
  const timer = setTimeout(() => controller.abort(new Error("The request timed out. Please try again.")), milliseconds);
  try {
    controller.signal.throwIfAborted();
    return await action(controller.signal);
  } finally {
    clearTimeout(timer);
    parent?.removeEventListener("abort", abort);
  }
}

export async function restoreAccount(auth, read, clear, localPreview = false) {
  if (localPreview) {
    auth.user = "Tester";
    return true;
  }
  const access = read("retrora.access");
  if (access) {
    try {
      await auth.me(access);
      if (read("retrora.access") !== access) throw new Error("Your sign-in changed. Please try again.");
      return true;
    } catch (error) {
      if (![401, 403].includes(error.status)) throw error;
    }
  }
  if (!read("retrora.refresh")) {
    if (access) clear();
    return false;
  }
  try {
    const refreshed = await auth.refresh();
    await auth.me(refreshed);
    if (read("retrora.access") !== refreshed) throw new Error("Your sign-in changed. Please try again.");
    return true;
  } catch (error) {
    if (![400, 401, 403].includes(error.status)) throw error;
    clear();
    return false;
  }
}

export async function loadManifest(url, signal, fetcher = fetch) {
  return withDeadline(async requestSignal => {
    const response = await fetcher(url, { cache: "no-store", signal: requestSignal });
    if (!response.ok) throw new Error("The Winterfest release could not be loaded. Please try again.");
    const text = await response.text();
    if (text.length > 256 * 1024) throw new Error("The Winterfest manifest exceeds its size limit.");
    return validateManifest(JSON.parse(text));
  }, signal);
}

async function verifiedAssetBytes(response, asset, signal, onProgress) {
  if (!response.ok) throw new Error("A Winterfest file could not be downloaded. Please try again.");
  const chunks = [];
  let length = 0;
  const reader = response.body?.getReader();
  if (reader) {
    const abort = () => { void reader.cancel(signal.reason).catch(() => {}); };
    signal.addEventListener("abort", abort, { once: true });
    try {
      for (;;) {
        signal.throwIfAborted();
        const { value, done } = await reader.read();
        signal.throwIfAborted();
        if (done) break;
        length += value.byteLength;
        if (length > asset.bytes) throw new Error("A Winterfest file has an unexpected size.");
        chunks.push(value);
        onProgress(length, asset.bytes);
      }
    } catch (error) {
      await reader.cancel().catch(() => {});
      throw error;
    } finally {
      signal.removeEventListener("abort", abort);
      reader.releaseLock();
    }
  } else {
    const chunk = new Uint8Array(await response.arrayBuffer());
    length = chunk.byteLength;
    chunks.push(chunk);
  }
  signal.throwIfAborted();
  if (length !== asset.bytes) throw new Error("A Winterfest download was incomplete. Please try again.");
  const bytes = new Uint8Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const hash = Array.from(digest, byte => byte.toString(16).padStart(2, "0")).join("");
  signal.throwIfAborted();
  if (hash !== asset.sha256) throw new Error("A Winterfest file failed verification. Please try again.");
  onProgress(length, length);
  return bytes;
}

export async function loadAsset(asset, base, signal, onProgress = () => {}, fetcher = fetch, store = null) {
  return withDeadline(async requestSignal => {
    const key = assetCacheKey(asset, base);
    const cached = await readCachedAsset(store, key);
    requestSignal.throwIfAborted();
    if (cached) {
      let bytes = null;
      try {
        bytes = await verifiedAssetBytes(cached, asset, requestSignal, () => {});
      } catch {
        requestSignal.throwIfAborted();
        await forgetCachedAsset(store, key);
      }
      if (bytes) {
        onProgress(bytes.byteLength, bytes.byteLength);
        return bytes;
      }
    }
    const response = await fetcher(new URL(asset.url, base), { signal: requestSignal });
    const bytes = await verifiedAssetBytes(response, asset, requestSignal, onProgress);
    await saveCachedAsset(store, key, bytes, asset.sha256);
    requestSignal.throwIfAborted();
    return bytes;
  }, signal);
}

export async function loadGroup(manifest, group, base, cache, signal, progress, fetcher = fetch, storage) {
  const ids = manifest[group];
  const total = ids.reduce((sum, id) => sum + manifest.assets.get(id).bytes, 0);
  signal.throwIfAborted();
  const store = await openAssetCache(manifest.revision, storage);
  signal.throwIfAborted();
  const controller = new AbortController();
  const abort = () => controller.abort(signal.reason);
  signal.addEventListener("abort", abort, { once: true });
  const loaded = new Map(ids.map(id => [id, cache.has(id) ? manifest.assets.get(id).bytes : 0]));
  const update = () => progress(total ? Array.from(loaded.values()).reduce((sum, bytes) => sum + bytes, 0) / total : 1);
  let cursor = 0;
  const workers = Array.from({ length: Math.min(4, ids.length) }, async () => {
    while (cursor < ids.length) {
      controller.signal.throwIfAborted();
      const id = ids[cursor++];
      const asset = manifest.assets.get(id);
      if (!cache.has(id)) {
        const bytes = await loadAsset(asset, base, controller.signal, bytes => { loaded.set(id, bytes); update(); }, fetcher, store);
        controller.signal.throwIfAborted();
        cache.set(id, bytes);
      }
      loaded.set(id, asset.bytes);
      update();
    }
  });
  try {
    await Promise.all(workers);
    controller.signal.throwIfAborted();
    await trimAssetCaches(store);
    controller.signal.throwIfAborted();
    update();
  } catch (error) {
    controller.abort(error);
    await Promise.allSettled(workers);
    throw error;
  } finally {
    signal.removeEventListener("abort", abort);
  }
}
