import { readGeometry } from "./lobby.js";
import { loadAsset } from "./startup.js";
import { openAssetCache } from "./asset-cache.js";

const SOURCE = "++Fortnite+Release-28.01-CL-30313795";
const decoder = new TextDecoder();

function originalPath(path) {
  return typeof path === "string" && /^\/(Game|Engine|FortniteFoliage)\//.test(path)
    && path.length <= 512 && !path.includes("\\") && !path.includes("\0")
    && !path.split("/").some(part => part === "." || part === "..");
}

function exportFile(path) {
  const packagePath = path.slice(0, path.lastIndexOf("."));
  if (!originalPath(packagePath)) throw new Error("The original world model path is invalid.");
  const mounted = packagePath.startsWith("/Game/") ? "FortniteGame/Content/" + packagePath.slice(6)
    : packagePath.startsWith("/Engine/") ? "Engine/Content/" + packagePath.slice(8)
      : "FortniteGame/Plugins/GameFeatures/FortniteFoliage/Content/" + packagePath.slice(17);
  return mounted + ".glb";
}

export function prepareWorldScene(resolved, report) {
  if (resolved?.source_build !== SOURCE || report?.source_build !== SOURCE || resolved.playable !== false
      || report.playable !== false || report.serialization_errors_fatal !== true
      || report.export_scope !== "original_world_cell_geometry" || report.failures !== 0 || report.geometry?.failures !== 0
      || resolved.source_cell_sha256 !== report.sha256 || !/^[a-f0-9]{64}$/.test(report.sha256 || "")
      || !originalPath(resolved.package) || report.asset !== "FortniteGame/Content/" + resolved.package.slice(6) + ".umap"
      || !Array.isArray(resolved.placements) || resolved.placements.length > 100000) throw new Error("The world view requires matching verified original Winterfest cell reports.");
  const files = new Map();
  for (const file of report.geometry.files || []) {
    const path = file.path?.replaceAll("\\", "/");
    if (typeof path !== "string" || path.startsWith("/") || path.split("/").some(part => !part || part === "." || part === "..")
        || path.includes(":") || files.has(path) || !Number.isSafeInteger(file.bytes) || file.bytes < 1
        || file.bytes > 64 * 1024 * 1024 || !/^[a-f0-9]{64}$/.test(file.sha256 || "")) throw new Error("An original world export identity is invalid.");
    files.set(path, { ...file, path });
  }
  const models = new Map();
  const placements = [];
  for (const placement of resolved.placements) {
    if (typeof placement.visible !== "boolean") throw new Error("Original world visibility is missing.");
    if (!placement.visible) continue;
    const definition = report.geometry.meshes?.[placement.mesh];
    const file = files.get(exportFile(placement.mesh));
    const slots = definition?.Properties?.StaticMaterials;
    if (!definition || definition.Type !== "StaticMesh" || !file || !Array.isArray(slots) || !slots.length || slots.length > 32
        || !Array.isArray(placement.materials) || placement.materials.length !== slots.length
        || placement.materials.some(path => path !== null && (!originalPath(path.slice(0, path.lastIndexOf("."))) || !/\.\d+$/.test(path)))) throw new Error("An original world model or material binding is unavailable.");
    const rows = placement.world_matrix;
    if (!Array.isArray(rows) || rows.length !== 4 || rows.some(row => !Array.isArray(row) || row.length !== 4 || row.some(value => !Number.isFinite(value)))
        || rows[0][3] !== 0 || rows[1][3] !== 0 || rows[2][3] !== 0 || rows[3][3] !== 1
        || rows.slice(0, 3).some(row => row.slice(0, 3).some(value => Math.abs(value) > 10000))
        || rows[3].slice(0, 3).some(value => Math.abs(value) > 10000000)) throw new Error("An original world placement matrix is invalid.");
    const [[a,b,c], [d,e,f], [g,h,i]] = rows;
    const determinant = a * (e*i-f*h) - b * (d*i-f*g) + c * (d*h-e*g);
    if (Math.abs(determinant) < 0.000001 || placement.mirrored !== (determinant < 0)) throw new Error("Original world placement orientation is inconsistent.");
    const materialNames = slots.map(slot => slot.MaterialInterface?.ObjectPath?.split("/").at(-1).replace(/\.\d+$/, ""));
    if (materialNames.some(name => typeof name !== "string" || !name)) throw new Error("Original world material identities are missing.");
    models.set(placement.mesh, { ...file, materialCount: slots.length, materialNames });
    placements.push({ ...placement, world_matrix: rows.map(row => [...row]) });
  }
  if (!models.size || resolved.visible_placements !== placements.length) throw new Error("The original world cell has no verified visible placements.");
  return { source_build: SOURCE, package: resolved.package, source_cell_sha256: report.sha256, playable: false,
    runtime_textures_ready: report.geometry.runtime_textures_ready === true, models, placements };
}

export async function readWorldGeometry(bytes, asset) {
  if (!(bytes instanceof Uint8Array) || bytes.length !== asset.bytes || !/^[a-f0-9]{64}$/.test(asset.sha256 || "")) throw new Error("The original world model byte length is invalid.");
  const hash = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(value => value.toString(16).padStart(2, "0")).join("");
  if (hash !== asset.sha256) throw new Error("The original world model hash does not match its verified export.");
  const parts = readGeometry(bytes);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const length = view.getUint32(12, true);
  const document = JSON.parse(decoder.decode(bytes.subarray(20, 20 + length)));
  if (!Array.isArray(document.materials) || !document.materials.length || document.materials.length > asset.materialCount
      || asset.materialNames?.length !== asset.materialCount) throw new Error("The original world material slot count changed.");
  const materialSlots = document.materials.map((material, index) => {
    if (material.name === asset.materialNames[index]) return index;
    const matches = asset.materialNames.flatMap((name, slot) => name === material.name ? [slot] : []);
    if (matches.length !== 1) throw new Error("An original world section material remap is missing or ambiguous.");
    return matches[0];
  });
  const binary = bytes.subarray(28 + length);
  const data = new DataView(binary.buffer, binary.byteOffset, binary.byteLength);
  return parts.map((part, index) => {
    const primitive = document.meshes[0].primitives[index];
    if (!Number.isInteger(primitive.material) || primitive.material < 0 || primitive.material >= asset.materialCount) throw new Error("An original world section material is missing.");
    const count = part.positions.length / 3;
    const colors = new Float32Array(count * 4).fill(1);
    if (primitive.attributes.COLOR_0 !== undefined) {
      const accessor = document.accessors?.[primitive.attributes.COLOR_0];
      const source = document.bufferViews?.[accessor?.bufferView];
      const width = { VEC3: 3, VEC4: 4 }[accessor?.type];
      const size = { 5121: 1, 5123: 2, 5126: 4 }[accessor?.componentType];
      const stride = source?.byteStride ?? width * size;
      const offset = (source?.byteOffset ?? 0) + (accessor?.byteOffset ?? 0);
      if (!accessor || !source || source.buffer !== 0 || accessor.sparse || accessor.count !== count || !width || !size
          || (size !== 4 && accessor.normalized !== true) || (size === 4 && accessor.normalized)
          || !Number.isSafeInteger(stride) || stride < width * size || !Number.isSafeInteger(offset) || offset < 0
          || offset + (count - 1) * stride + width * size > binary.length
          || (accessor.byteOffset ?? 0) + (count - 1) * stride + width * size > source.byteLength) throw new Error("Original world vertex color data is invalid.");
      for (let vertex = 0; vertex < count; vertex++) for (let channel = 0; channel < width; channel++) {
        const start = offset + vertex * stride + channel * size;
        const color = size === 1 ? data.getUint8(start) / 255 : size === 2 ? data.getUint16(start, true) / 65535 : data.getFloat32(start, true);
        if (!Number.isFinite(color) || color < 0 || color > 1) throw new Error("An original world vertex color is invalid.");
        colors[vertex * 4 + channel] = color;
      }
    }
    const positions = new Float32Array(part.positions.length);
    const normals = new Float32Array(part.normals.length);
    for (let vertex = 0; vertex < count; vertex++) {
      const start = vertex * 3;
      const [x,y,z] = part.positions.subarray(start, start + 3);
      const [nx,ny,nz] = part.normals.subarray(start, start + 3);
      if (Math.max(Math.abs(x), Math.abs(y), Math.abs(z)) > 10000 || nx*nx+ny*ny+nz*nz < 0.0001) throw new Error("An original world vertex coordinate is invalid.");
      positions.set([x * 100, z * 100, y * 100], start);
      normals.set([nx, nz, ny], start);
    }
    return { ...part, positions, normals, colors, materialSlot: materialSlots[primitive.material] };
  });
}

export function worldBatches(scene, models, origin = [0, 0, 0]) {
  if (!Array.isArray(origin) || origin.length !== 3 || origin.some(value => !Number.isFinite(value))) throw new Error("The world view origin is invalid.");
  const batches = new Map();
  for (const placement of scene.placements) {
    if (!models.has(placement.mesh)) throw new Error("An original world model has not been decoded.");
    const key = JSON.stringify([placement.mesh, placement.materials, placement.mirrored]);
    if (!batches.has(key)) batches.set(key, { mesh: placement.mesh, materials: placement.materials, mirrored: placement.mirrored, matrices: [] });
    const matrix = placement.world_matrix.flat();
    for (let axis = 0; axis < 3; axis++) matrix[12 + axis] -= origin[axis];
    batches.get(key).matrices.push(...matrix);
  }
  return [...batches.values()].map(batch => ({ ...batch, count: batch.matrices.length / 16, matrices: new Float32Array(batch.matrices) }));
}

export async function loadWorldModels(scene, base, signal, progress = () => {}, fetcher = fetch, storage) {
  const store = await openAssetCache(scene.source_cell_sha256.slice(0, 12), storage);
  const models = new Map();
  const entries = [...scene.models];
  let cursor = 0, loaded = 0;
  const controller = new AbortController();
  const abort = () => controller.abort(signal.reason);
  signal.addEventListener("abort", abort, { once: true });
  try {
    signal.throwIfAborted();
    const workers = Array.from({ length: Math.min(4, entries.length) }, async () => {
      while (cursor < entries.length) {
        controller.signal.throwIfAborted();
        const [mesh, asset] = entries[cursor++];
        const url = asset.path.split("/").map(encodeURIComponent).join("/");
        const bytes = await loadAsset({ ...asset, url }, base, controller.signal, () => {}, fetcher, store);
        const parts = await readWorldGeometry(bytes, asset);
        controller.signal.throwIfAborted();
        models.set(mesh, parts);
        progress(++loaded / entries.length);
      }
    });
    try { await Promise.all(workers); }
    catch (error) { controller.abort(error); await Promise.allSettled(workers); throw error; }
    signal.throwIfAborted();
    return models;
  } finally {
    signal.removeEventListener("abort", abort);
  }
}
