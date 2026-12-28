import { loadAsset } from "./startup.js";
import { openAssetCache } from "./asset-cache.js";

function textureFile(path) {
  if (typeof path !== "string" || path.length > 512 || !/^\/(Game|Engine|FortniteFoliage)\//.test(path)
      || path.includes("\\") || path.includes("\0") || path.split("/").some(part => part === "." || part === "..")) throw new Error("An original world texture path is invalid.");
  const mounted = path.startsWith("/Game/") ? "FortniteGame/Content/" + path.slice(6)
    : path.startsWith("/Engine/") ? "Engine/Content/" + path.slice(8)
      : "FortniteGame/Plugins/GameFeatures/FortniteFoliage/Content/" + path.slice(17);
  return mounted + ".png";
}

export function prepareWorldMaterials(scene, resolved, report) {
  if (resolved.source_build !== scene.source_build || report.source_build !== scene.source_build
      || resolved.source_cell_sha256 !== scene.source_cell_sha256 || report.sha256 !== scene.source_cell_sha256
      || !resolved.material_parameters || typeof resolved.material_parameters !== "object") throw new Error("Original world material bindings are unavailable.");
  const files = new Map();
  for (const file of report.geometry.files) {
    const path = file.path.replaceAll("\\", "/");
    if (files.has(path)) throw new Error("Original world texture exports are ambiguous.");
    files.set(path, file);
  }
  const bindings = new Map(), normalBindings = new Map(), assets = new Map(), unsupported = new Map(), normalIssues = new Map();
  const stored = (original, kind) => {
    const path = textureFile(original);
    const file = files.get(path);
    if (!file) return null;
    if (!Number.isSafeInteger(file.bytes) || file.bytes < 24 || file.bytes > 32 * 1024 * 1024
        || !/^[a-f0-9]{64}$/.test(file.sha256 || "")) throw new Error("An original world texture has no verified export.");
    const asset = { ...file, path, kind, url: path.split("/").map(encodeURIComponent).join("/") };
    assets.set(original, asset);
    return asset;
  };
  for (const reference of new Set(scene.placements.flatMap(placement => placement.materials).filter(Boolean))) {
    const parameters = resolved.material_parameters[reference];
    if (!parameters || !parameters.textures || typeof parameters.textures !== "object"
        || Object.keys(parameters.textures).length > 512) throw new Error("An original world material binding is missing.");
    const candidates = Object.entries(parameters.textures).filter(([name]) => ["Diffuse", "PM_Diffuse", "BaseColor", "Base Color", "Albedo"].includes(name));
    const paths = [...new Set(candidates.map(([, path]) => path))];
    if (paths.length > 1 || !paths.length) {
      unsupported.set(reference, "The original material requires a layered, palette or shader-specific adapter.");
      bindings.set(reference, null);
      continue;
    }
    const original = paths[0];
    if (!stored(original, "diffuse")) {
      unsupported.set(reference, "The original diffuse parameter has no verified stored PNG export.");
      bindings.set(reference, null);
      continue;
    }
    bindings.set(reference, original);
    const normalPaths = [...new Set(Object.entries(parameters.textures)
      .filter(([name]) => ["Normals", "Normal", "PM_Normals", "NormalTexture"].includes(name)).map(([, path]) => path))];
    if (normalPaths.length > 1) {
      normalIssues.set(reference, "The original material has multiple normal parameters requiring a layered adapter.");
    } else if (normalPaths.length === 1) {
      if (stored(normalPaths[0], "normal")) normalBindings.set(reference, normalPaths[0]);
      else normalIssues.set(reference, "The original normal parameter has no verified stored PNG export.");
    }
  }
  if (assets.size > 128) throw new Error("The original world texture inspection exceeds its asset limit.");
  return { bindings, normalBindings, assets, unsupported, normalIssues };
}

export async function loadWorldTextures(scene, materials, base, signal, progress = () => {}, fetcher = fetch, storage, decode = createImageBitmap) {
  const store = await openAssetCache(scene.source_cell_sha256.slice(0, 12), storage);
  const entries = [...materials.assets];
  const pixelBudget = 64 * 1024 * 1024;
  const textureSide = Math.min(4096, 2 ** Math.floor(Math.log2(Math.sqrt(pixelBudget / Math.max(1, entries.length)))));
  const textures = new Map();
  const controller = new AbortController();
  const abort = () => controller.abort(signal.reason);
  signal.addEventListener("abort", abort, { once: true });
  let cursor = 0, loaded = 0, pixels = 0;
  const dispose = () => { for (const image of textures.values()) image.close(); textures.clear(); };
  try {
    signal.throwIfAborted();
    const workers = Array.from({ length: Math.min(2, entries.length) }, async () => {
      while (cursor < entries.length) {
        controller.signal.throwIfAborted();
        const [original, asset] = entries[cursor++];
        const bytes = await loadAsset(asset, base, controller.signal, () => {}, fetcher, store);
        const header = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a || header.getUint32(12) !== 0x49484452) throw new Error("An original world texture is not a PNG export.");
        const width = header.getUint32(16), height = header.getUint32(20);
        if (!width || !height || width > 4096 || height > 4096) throw new Error("Original world textures exceed the private view's graphics budget.");
        const scale = Math.min(1, textureSide / Math.max(width, height));
        const decodedWidth = Math.max(1, Math.floor(width * scale)), decodedHeight = Math.max(1, Math.floor(height * scale));
        if (pixels + decodedWidth * decodedHeight > pixelBudget) throw new Error("Original world textures exceed the private view's graphics budget.");
        pixels += decodedWidth * decodedHeight;
        const options = { colorSpaceConversion: "none", premultiplyAlpha: "none" };
        if (scale < 1) Object.assign(options, { resizeWidth: decodedWidth, resizeHeight: decodedHeight, resizeQuality: "high" });
        const image = await decode(new Blob([bytes], { type: "image/png" }), options);
        if (controller.signal.aborted || image.width !== decodedWidth || image.height !== decodedHeight) {
          image.close();
          controller.signal.throwIfAborted();
          throw new Error("An original world texture decoded at the wrong dimensions.");
        }
        textures.set(original, image);
        progress(++loaded / entries.length);
      }
    });
    try { await Promise.all(workers); }
    catch (error) { controller.abort(error); await Promise.allSettled(workers); throw error; }
    signal.throwIfAborted();
    return { bindings: materials.bindings, normalBindings: materials.normalBindings, normalIssues: materials.normalIssues,
      diffusePaths: new Set(materials.bindings.values()), normalPaths: new Set(materials.normalBindings.values()),
      unsupported: materials.unsupported, textureSide, decodedPixels: pixels, textures, dispose };
  } catch (error) {
    dispose();
    throw error;
  } finally {
    signal.removeEventListener("abort", abort);
  }
}
