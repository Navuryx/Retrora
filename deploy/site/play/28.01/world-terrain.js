import { loadAsset } from "./startup.js";
import { openAssetCache } from "./asset-cache.js";

const SOURCE = "++Fortnite+Release-28.01-CL-30313795";
const TERRAIN = "de5f9495fa06f27b71ba2007c0194208ae9aa5e1966e8d7691091f226fb84006";

export function prepareTerrainPatch(report, scene) {
  const packagePath = typeof report?.cell_package === "string" && report.cell_package.startsWith("FortniteGame/Content/")
    ? "/Game/" + report.cell_package.slice(21).replace(/\.umap$/, "") : null;
  if (report?.source_build !== SOURCE || scene.source_build !== SOURCE || report.terrain_sha256 !== TERRAIN
      || packagePath === null || typeof report.cell_id !== "string" || !/^[A-Z0-9]{20,32}$/.test(report.cell_id)
      || !report.cell_package.endsWith("/" + report.cell_id + ".umap")
      || packagePath !== scene.package || report.full_resolution !== true || report.playable !== false
      || report.native_materials !== false || report.collision_installed !== false || report.visibility_holes_supported !== false
      || report.inspection_triangle_diagonal !== "b-c" || report.native_triangle_topology_verified !== false
      || !Array.isArray(report.components) || !report.components.length || report.components.length > 32) throw new Error("The private terrain patch requires matching verified original Winterfest source data.");
  if (!Array.isArray(report.bounds) || report.bounds.length !== 2
      || report.bounds.some(row => !Array.isArray(row) || row.length !== 2 || row.some(value => !Number.isFinite(value) || Math.abs(value) > 10000000))
      || report.bounds[0].some((value, axis) => value >= report.bounds[1][axis])) throw new Error("Original terrain patch bounds are invalid.");
  const indices = new Set(), origins = new Set();
  const components = report.components.map(component => {
    if (!Number.isSafeInteger(component.source_index) || component.source_index < 0 || component.source_index >= 12771
        || indices.has(component.source_index) || component.path !== `landscape-${component.source_index}.heights.bin`
        || component.quads !== 127 || component.bytes !== 128 * 128 * 4 || !/^[a-f0-9]{64}$/.test(component.sha256 || "")
        || !Array.isArray(component.origin) || component.origin.length !== 2
        || component.origin.some(value => !Number.isSafeInteger(value) || Math.abs(value) > 10000000)
        || !Array.isArray(component.step) || component.step.length !== 2 || component.step.some(value => value !== 128)) throw new Error("An original terrain component identity or grid is invalid.");
    const key = component.origin.join(",");
    if (origins.has(key)) throw new Error("Original terrain components overlap at the same origin.");
    const end = component.origin.map((value, axis) => value + component.step[axis] * component.quads);
    if (component.origin.some((value, axis) => value > report.bounds[1][axis] || end[axis] < report.bounds[0][axis])) throw new Error("An original terrain component lies outside the requested cell.");
    indices.add(component.source_index);
    origins.add(key);
    return { ...component, origin: [...component.origin], step: [...component.step], url: component.path };
  });
  return { source_build: SOURCE, terrain_sha256: TERRAIN, package: scene.package, bounds: report.bounds.map(row => [...row]),
    playable: false, collision_installed: false, components };
}

export async function readTerrainComponent(bytes, asset) {
  if (!(bytes instanceof Uint8Array) || bytes.length !== asset.bytes) throw new Error("Original terrain component length is invalid.");
  const hash = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(value => value.toString(16).padStart(2, "0")).join("");
  if (hash !== asset.sha256) throw new Error("Original terrain component hash differs from its verified source.");
  const reader = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const heights = new Float32Array(bytes.length / 4);
  for (let index = 0; index < heights.length; index++) {
    const height = reader.getFloat32(index * 4, true);
    if (!Number.isFinite(height) || Math.abs(height) > 10000000) throw new Error("An original terrain height is invalid.");
    heights[index] = height;
  }
  return { ...asset, heights };
}

export function terrainSeams(components) {
  const indexed = new Map(components.map(component => [component.origin.join(","), component]));
  let edges = 0;
  for (const component of components) {
    const side = component.quads + 1;
    for (const axis of [0, 1]) {
      const origin = [...component.origin];
      origin[axis] += component.step[axis] * component.quads;
      const neighbor = indexed.get(origin.join(","));
      if (!neighbor) continue;
      if (neighbor.quads !== component.quads || neighbor.step.some((value, index) => value !== component.step[index])) throw new Error("Original terrain neighbor grids differ.");
      for (let offset = 0; offset < side; offset++) {
        const left = axis === 0 ? offset * side + component.quads : component.quads * side + offset;
        const right = axis === 0 ? offset * side : offset;
        if (Math.abs(component.heights[left] - neighbor.heights[right]) > 0.01) throw new Error("Original terrain samples disagree at a shared edge.");
      }
      edges++;
    }
  }
  return edges;
}

export function terrainHeight(terrain, x, y) {
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
  for (const component of terrain.components) {
    const u = (x - component.origin[0]) / component.step[0], v = (y - component.origin[1]) / component.step[1];
    if (u < 0 || v < 0 || u > component.quads || v > component.quads) continue;
    const column = Math.min(component.quads - 1, Math.floor(u)), row = Math.min(component.quads - 1, Math.floor(v));
    const side = component.quads + 1, at = row * side + column;
    const a = component.heights[at], b = component.heights[at + 1], c = component.heights[at + side], d = component.heights[at + side + 1];
    const fx = u - column, fy = v - row;
    return fx + fy <= 1 ? a + (b - a) * fx + (c - a) * fy : d + (c - d) * (1 - fx) + (b - d) * (1 - fy);
  }
  return null;
}

export function terrainModels(terrain) {
  const samples = new Map();
  for (const component of terrain.components) for (let row = 0; row <= component.quads; row++) for (let column = 0; column <= component.quads; column++) {
    samples.set(`${component.origin[0] + column * component.step[0]},${component.origin[1] + row * component.step[1]}`, component.heights[row * (component.quads + 1) + column]);
  }
  return terrain.components.map(component => {
    const side = component.quads + 1, count = side * side;
    const positions = new Float32Array(count * 3), normals = new Float32Array(count * 3), uv = new Float32Array(count * 2), colors = new Float32Array(count * 4);
    for (let row = 0; row < side; row++) for (let column = 0; column < side; column++) {
      const vertex = row * side + column, height = component.heights[vertex];
      const x = component.origin[0] + column * component.step[0], y = component.origin[1] + row * component.step[1];
      const left = samples.get(`${x - component.step[0]},${y}`), right = samples.get(`${x + component.step[0]},${y}`);
      const down = samples.get(`${x},${y - component.step[1]}`), up = samples.get(`${x},${y + component.step[1]}`);
      const dx = left === undefined ? (right - height) / component.step[0] : right === undefined ? (height - left) / component.step[0] : (right - left) / (2 * component.step[0]);
      const dy = down === undefined ? (up - height) / component.step[1] : up === undefined ? (height - down) / component.step[1] : (up - down) / (2 * component.step[1]);
      const length = Math.hypot(dx, dy, 1);
      positions.set([x, y, height], vertex * 3);
      normals.set([-dx / length, -dy / length, 1 / length], vertex * 3);
      uv.set([column / component.quads, row / component.quads], vertex * 2);
      colors.set([0.45, 0.45, 0.45, 1], vertex * 4);
    }
    const indices = new Uint32Array(component.quads * component.quads * 6);
    let at = 0;
    for (let row = 0; row < component.quads; row++) for (let column = 0; column < component.quads; column++) {
      const a = row * side + column, b = a + 1, c = a + side, d = c + 1;
      indices.set([a, c, b, b, c, d], at);
      at += 6;
    }
    return { key: `terrain/${component.source_index}`, parts: [{ positions, normals, uv, colors, indices, materialSlot: 0 }] };
  });
}

export async function loadTerrainPatch(patch, scene, base, signal, fetcher = fetch, storage) {
  const store = await openAssetCache(scene.source_cell_sha256.slice(0, 12), storage);
  const components = [];
  for (const asset of patch.components) {
    signal.throwIfAborted();
    const bytes = await loadAsset(asset, base, signal, () => {}, fetcher, store);
    components.push(await readTerrainComponent(bytes, asset));
  }
  signal.throwIfAborted();
  const seams = terrainSeams(components);
  return { ...patch, components, seams };
}
