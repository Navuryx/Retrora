import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { prepareWorldScene, readWorldGeometry, worldBatches } from "../winterfest/world.js";
import { worldBounds } from "../winterfest/world-view.js";
import { prepareWorldMaterials, loadWorldTextures } from "../winterfest/world-materials.js";
import { prepareTerrainPatch, readTerrainComponent, terrainSeams, terrainHeight, terrainModels } from "../winterfest/world-terrain.js";

const root = new URL("../../", import.meta.url);
const reportUrl = new URL("qa/winterfest-centre-cell-materials.json", root);
const resolvedUrl = new URL("qa/winterfest-centre-cell-resolved.json", root);
const hasFixtures = existsSync(reportUrl) && existsSync(resolvedUrl);
const report = hasFixtures ? JSON.parse(await readFile(reportUrl)) : null;
const resolved = hasFixtures ? JSON.parse(await readFile(resolvedUrl)) : null;

test("original terrain patch preserves full-resolution heights, shared edges and grid vertices", { skip: !hasFixtures }, async () => {
  const scene = prepareWorldScene(resolved, report);
  const source = JSON.parse(await readFile(new URL("qa/winterfest-centre-terrain/terrain.json", root)));
  const patch = prepareTerrainPatch(source, scene);
  const components = [];
  for (const asset of patch.components) {
    const bytes = new Uint8Array(await readFile(new URL("qa/winterfest-centre-terrain/" + asset.path, root)));
    const component = await readTerrainComponent(bytes, asset);
    assert.equal(component.heights.length, 128 * 128);
    components.push(component);
    const changed = bytes.slice();
    changed[0] ^= 1;
    await assert.rejects(readTerrainComponent(changed, asset), /hash/);
  }
  assert.equal(components.length, 4);
  assert.equal(terrainSeams(components), 4);
  const terrain = { ...patch, components };
  const meshes = terrainModels(terrain);
  assert.equal(meshes.reduce((sum, mesh) => sum + mesh.parts[0].positions.length / 3, 0), 65536);
  for (let index = 0; index < components.length; index++) {
    const component = components[index], part = meshes[index].parts[0];
    assert.ok(part.normals.every(Number.isFinite));
    assert.equal(terrainHeight(terrain, ...component.origin), component.heights[0]);
    assert.deepEqual([...part.positions.slice(0, 3)], [...component.origin, component.heights[0]]);
  }
  assert.equal(terrainHeight(terrain, 1e9, 1e9), null);
  const broken = { ...components[2], heights: components[2].heights.slice() };
  broken.heights[0] += 1;
  assert.throws(() => terrainSeams([components[0], components[1], broken, components[3]]), /shared edge/);
  for (const change of [value => { value.components[0].path = "../other.bin"; }, value => { value.source_build = "1.8.1"; },
    value => { value.full_resolution = false; }, value => { value.components[0].step[0] = 64; },
    value => { value.components.push(structuredClone(value.components[0])); }, value => { value.native_triangle_topology_verified = true; },
    value => { value.cell_id = "OTHER000000000000000000000"; }, value => { value.cell_package = null; }]) {
    const invalid = structuredClone(source);
    change(invalid);
    assert.throws(() => prepareTerrainPatch(invalid, scene));
  }
});

test("terrain height queries follow the inspection triangles without filling missing regions", () => {
  const terrain = { components: [{ origin: [0, 0], step: [1, 1], quads: 1, heights: new Float32Array([0, 0, 0, 100]) }] };
  assert.equal(terrainHeight(terrain, 0.25, 0.25), 0);
  assert.equal(terrainHeight(terrain, 0.75, 0.75), 50);
  assert.equal(terrainHeight(terrain, -0.1, 0.5), null);
  assert.equal(terrainHeight(terrain, NaN, 0.5), null);
});

test("original world diffuse bindings use inherited native parameters and verified exports", { skip: !hasFixtures }, () => {
  const scene = prepareWorldScene(resolved, report);
  const materials = prepareWorldMaterials(scene, resolved, report);
  const chest = scene.placements.find(placement => placement.source_index === 5);
  const texture = materials.bindings.get(chest.materials[0]);
  assert.equal(texture, "/Game/Gadgets/Assets/Chest_Mark_III/Textures/T_Gadget_Chest_Mark_III_D");
  assert.equal(materials.assets.get(texture).sha256, "ece9330526671f7207d366b9a8f445ed6c7794db36493bb10dc4241a8ca025c6");
  assert.equal(materials.normalBindings.get(chest.materials[0]), "/Game/Gadgets/Assets/Chest_Mark_III/Textures/T_Gadget_Chest_Mark_III_N");
  assert.equal(materials.assets.get(materials.normalBindings.get(chest.materials[0])).kind, "normal");
  assert.ok(materials.assets.size > 10);
  assert.ok(materials.normalBindings.size > 10);
  assert.ok(materials.assets.size <= 128);
  for (const change of [value => { delete value.material_parameters[chest.materials[0]]; }, value => { value.material_parameters[chest.materials[0]].textures.Diffuse = "/Game/../fake"; }]) {
    const invalid = structuredClone(resolved);
    change(invalid);
    assert.throws(() => prepareWorldMaterials(scene, invalid, report));
  }
});

test("original world texture decoding stops on corruption and releases interrupted images", { skip: !hasFixtures }, async () => {
  const scene = prepareWorldScene(resolved, report);
  const materials = prepareWorldMaterials(scene, resolved, report);
  const entry = [...materials.assets][0];
  const selected = { ...materials, assets: new Map([entry]) };
  const bytes = new Uint8Array(await readFile(new URL("qa/winterfest-centre-cell-materials-meshes/" + entry[1].path, root)));
  const changed = bytes.slice();
  changed[changed.length - 1] ^= 1;
  let decoded = 0, closed = 0;
  const controller = new AbortController();
  const image = async () => {
    decoded++;
    controller.abort(new Error("Inspection interrupted"));
    const header = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    return { width: header.getUint32(16), height: header.getUint32(20), close() { closed++; } };
  };
  await assert.rejects(loadWorldTextures(scene, selected, new URL("http://127.0.0.1/"), controller.signal,
    () => {}, async () => new Response(changed), null, image), /verification/i);
  assert.equal(decoded, 0);
  await assert.rejects(loadWorldTextures(scene, selected, new URL("http://127.0.0.1/"), controller.signal,
    () => {}, async () => new Response(bytes), null, image), /Inspection interrupted/);
  assert.equal(decoded, 1);
  assert.equal(closed, 1);
});

test("original Winterfest browser scene preserves visible component and foliage placements", { skip: !hasFixtures }, () => {
  const scene = prepareWorldScene(resolved, report);
  assert.equal(scene.playable, false);
  assert.equal(scene.runtime_textures_ready, false);
  assert.equal(scene.placements.length, 197);
  assert.equal(scene.placements.filter(placement => placement.instance_index !== null).length, 137);
  assert.deepEqual(scene.placements.find(placement => placement.source_index === 5).world_matrix[3], [-6252.64404296875, 2408.38330078125, 1507.44189453125, 1]);
  assert.ok(scene.placements.every(placement => placement.visible));
  const batches = worldBatches(scene, new Map([...scene.models].map(([key]) => [key, []])), [100, 200, 300]);
  assert.equal(batches.reduce((total, batch) => total + batch.count, 0), 197);
  assert.ok(batches.length < 197);
  assert.deepEqual([...batches[0].matrices.slice(12, 16)], [-6352.64404296875, 2208.38330078125, 1207.44189453125, 1]);
  assert.deepEqual(resolved.placements[0].world_matrix[3], [-6252.64404296875, 2408.38330078125, 1507.44189453125, 1]);
});

test("original world scene rejects changed builds, source identity, matrices and missing model exports", { skip: !hasFixtures }, () => {
  for (const mutate of [value => { value.source_build = "1.8.1"; }, value => { value.source_cell_sha256 = "0".repeat(64); },
    value => { value.placements[0].world_matrix[3][0] = Infinity; }, value => { value.placements[0].mirrored = true; },
    value => { value.placements[0].mesh = "/Game/../Other.Other"; }, value => { value.placements[0].materials[0] = "https://example.com/fake.0"; },
    value => { value.visible_placements = 200; }]) {
    const changed = structuredClone(resolved);
    mutate(changed);
    assert.throws(() => prepareWorldScene(changed, report));
  }
  const changed = structuredClone(report);
  changed.geometry.files = changed.geometry.files.filter(file => !file.path.endsWith("Chest_Mark_III.glb"));
  assert.throws(() => prepareWorldScene(resolved, changed));
  assert.throws(() => worldBatches(prepareWorldScene(resolved, report), new Map()));
});

test("all original centre-cell GLBs decode in the browser with native material slots and vertex colors", { skip: !hasFixtures }, async () => {
  const scene = prepareWorldScene(resolved, report);
  const decoded = new Map();
  let originalModels = 0, coloredModels = 0;
  for (const file of report.geometry.files.filter(file => file.path.endsWith(".glb"))) {
    const key = Object.keys(report.geometry.meshes).find(key => {
      const packagePath = key.slice(0, key.lastIndexOf("."));
      return "FortniteGame/Content/" + packagePath.slice(6) + ".glb" === file.path.replaceAll("\\", "/");
    });
    assert.ok(key);
    const slots = report.geometry.meshes[key].Properties.StaticMaterials;
    const asset = { ...file, materialCount: slots.length, materialNames: slots.map(slot => slot.MaterialInterface.ObjectPath.split("/").at(-1).replace(/\.\d+$/, "")) };
    const bytes = new Uint8Array(await readFile(new URL("qa/winterfest-centre-cell-materials-meshes/" + file.path.replaceAll("\\", "/"), root)));
    const parts = await readWorldGeometry(bytes, asset);
    assert.ok(parts.length);
    assert.ok(parts.every(part => part.colors.length === part.positions.length / 3 * 4 && part.materialSlot < asset.materialCount));
    if (parts.some(part => part.colors.some(value => value !== 1))) coloredModels++;
    decoded.set(key, parts);
    originalModels++;
    if (originalModels === 1) {
      const changed = bytes.slice();
      changed[changed.length - 1] ^= 1;
      await assert.rejects(readWorldGeometry(changed, asset), /hash/);
      await assert.rejects(readWorldGeometry(bytes.subarray(0, bytes.length - 1), asset), /length/);
    }
  }
  assert.equal(originalModels, 47);
  assert.ok(coloredModels > 0);
  assert.equal(worldBatches(scene, decoded).reduce((sum, batch) => sum + batch.count, 0), 197);
  const bounds = worldBounds(scene, decoded);
  assert.ok(bounds.low.every((value, axis) => Number.isFinite(value) && value < bounds.high[axis]));
  assert.ok(bounds.center.every(value => Number.isFinite(value)));
  assert.ok(bounds.low[0] < -6000 && bounds.high[0] > 6000);
});
