import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { createHash } from "node:crypto";
import { readLandscapeWeights, landscapeWeightsAt } from "../winterfest/world-landscape.js";

const reportUrl = new URL("../../qa/winterfest-centre-landscape-weights.json", import.meta.url);
const patchUrl = new URL("../../qa/winterfest-centre-terrain/terrain.json", import.meta.url);
const hasFixtures = existsSync(reportUrl) && existsSync(patchUrl);
const report = hasFixtures ? JSON.parse(await readFile(reportUrl)) : null;
const patch = hasFixtures ? new Uint8Array(await readFile(patchUrl)) : null;
const payload = async name => new Uint8Array(await readFile(new URL(`../../qa/winterfest-centre-landscape-weights-weightmaps/${name}`, import.meta.url)));

test("original landscape material dependencies retain every exported texture and explicit runtime resource", { skip: !hasFixtures }, async () => {
  const source = JSON.parse(await readFile(new URL("../../qa/winterfest-centre-landscape-assets.json", import.meta.url)));
  assert.equal(source.source_build, report.source_build);
  assert.equal(source.terrain_sha256, report.terrain_sha256);
  assert.equal(source.playable, false);
  assert.equal(source.native_landscape_materials_rendered, false);
  const assets = source.source_assets;
  assert.equal(assets.files.length, 96);
  assert.equal(assets.assets.length, 96);
  assert.equal(assets.runtime_textures_ready, false);
  assert.equal(Object.keys(assets.runtime_textures).length, 3);
  assert.ok(Object.keys(assets.runtime_textures).some(path => path.endsWith("/RVT_Apollo_Landscape.RVT_Apollo_Landscape")));
  assert.ok(Object.keys(assets.runtime_textures).some(path => path.endsWith("/RVT_Apollo_Landscape_Height.RVT_Apollo_Landscape_Height")));
  assert.ok(Object.keys(assets.runtime_textures).some(path => path.endsWith("/LandscapeGrassRenderTarget.LandscapeGrassRenderTarget")));
  let png = 0, hdr = 0, total = 0;
  const stored = new Set();
  for (const asset of assets.files) {
    const path = asset.path.replaceAll("\\", "/");
    assert.ok(/^(FortniteGame|Engine)\/Content\//.test(path));
    assert.ok(!path.split("/").includes(".."));
    assert.ok(!stored.has(path));
    stored.add(path);
    const bytes = await readFile(new URL(`../../qa/winterfest-centre-landscape-assets-assets/${path}`, import.meta.url));
    assert.equal(bytes.length, asset.bytes);
    assert.equal(createHash("sha256").update(bytes).digest("hex"), asset.sha256);
    total += bytes.length;
    if (path.endsWith(".png")) {
      assert.deepEqual([...bytes.subarray(0, 8)], [137, 80, 78, 71, 13, 10, 26, 10]);
      assert.ok(bytes.readUInt32BE(16) > 0 && bytes.readUInt32BE(16) <= 8192);
      assert.ok(bytes.readUInt32BE(20) > 0 && bytes.readUInt32BE(20) <= 8192);
      png++;
    } else {
      assert.ok(path.endsWith(".hdr"));
      assert.ok(bytes.subarray(0, 64).toString().startsWith("#?RADIANCE"));
      hdr++;
    }
  }
  assert.equal(png, 95);
  assert.equal(hdr, 1);
  assert.equal(total, 195954420);
  for (const asset of assets.assets) {
    assert.ok(/^(FortniteGame|Engine)\/Content\//.test(asset.source));
    for (const path of asset.files) assert.ok(stored.has(path.replaceAll("\\", "/")));
  }
  const instance = Object.entries(assets.parameters).find(([path]) => path.endsWith("/MI_Helios_Base.MI_Helios_Base"))[1];
  assert.equal(instance.Textures.Cliff_01_D.ObjectPath, "/Game/Environments/Helios/Terrain/Textures/T_Helios_Chap_Cliff_02_D.0");
  assert.equal(instance.Textures.Cliff_01_N.ObjectPath, "/Game/Environments/Helios/Terrain/Textures/T_Helios_Chap_Cliff_02_N.0");
});

test("original landscape layers retain their source component coordinates and linear BGRA channels", { skip: !hasFixtures }, async () => {
  const landscape = await readLandscapeWeights(report, patch, payload);
  assert.equal(landscape.components.length, 4);
  assert.equal(landscape.textures.size, 7);
  assert.equal([...landscape.textures.values()].reduce((sum, texture) => sum + texture.bytes, 0), 458752);
  assert.equal(landscape.nativeMaterialsRendered, false);
  const definitions = Object.entries(report.material_definitions);
  assert.equal(definitions.length, 10);
  assert.ok(definitions.some(([path, definition]) => path.endsWith("/MI_Helios_Base.MI_Helios_Base") && definition.Type === "MaterialInstanceConstant"));
  assert.ok(definitions.some(([path, definition]) => path.endsWith("/M_Helios_Base.M_Helios_Base") && definition.Type === "Material"));
  const component = landscape.components[0];
  const x = component.origin[0] + 64 * component.step[0], y = component.origin[1] + 64 * component.step[1];
  const weights = landscapeWeightsAt(landscape, x, y);
  assert.equal(weights.find(layer => layer.path.includes("Gravel_LayerInfo")).weight, 1);
  assert.equal(weights.find(layer => layer.path.includes("Sand_LayerInfo")).weight, 0);
  for (const component of landscape.components) {
    for (const [gx, gy] of [[0.25, 0.25], [19.25, 40.75], [64, 64], [126.5, 126.5]]) {
      const weights = landscapeWeightsAt(landscape, component.origin[0] + gx * component.step[0], component.origin[1] + gy * component.step[1]);
      for (const layer of component.layers) {
        const texture = landscape.textures.get(layer.texture);
        const get = (x, y) => texture.pixels[(y * texture.width + x) * 4 + layer.channel] / 255;
        const left = Math.floor(gx), top = Math.floor(gy), fx = gx - left, fy = gy - top;
        const expected = get(left, top) * (1 - fx) * (1 - fy) + get(left + 1, top) * fx * (1 - fy)
          + get(left, top + 1) * (1 - fx) * fy + get(left + 1, top + 1) * fx * fy;
        assert.ok(Math.abs(weights.find(value => value.path === layer.path).weight - expected) < 1e-12);
      }
    }
  }
  assert.equal(landscapeWeightsAt(landscape, 1e9, 1e9), null);
  assert.equal(landscapeWeightsAt(landscape, NaN, 0), null);
});

test("landscape layer reads reject changed sources, invalid atlas mappings and corrupted weightmap bytes", { skip: !hasFixtures }, async () => {
  const changed = patch.slice();
  changed[0] ^= 1;
  await assert.rejects(readLandscapeWeights(report, changed, payload), /verified original/);
  for (const change of [
    value => { value.source_build = "1.8.1"; },
    value => { value.components[0].definition.Properties.WeightmapLayerAllocations[0].WeightmapTextureChannel = 4; },
    value => { value.components[0].definition.Properties.NumSubsections = 2; },
    value => { value.components[0].definition.Properties.WeightmapScaleBias.Z = 0; },
    value => { value.textures[0].payload = "../outside.pixels"; },
    value => { value.textures[0].color_space = "srgb"; },
    value => { value.components[0].weightmap_exports[0] = -1; },
    value => { value.components.push(value.components[0]); },
  ]) {
    const value = structuredClone(report);
    change(value);
    await assert.rejects(readLandscapeWeights(value, patch, payload));
  }
  await assert.rejects(readLandscapeWeights(report, patch, async name => {
    const bytes = await payload(name);
    bytes[0] ^= 1;
    return bytes;
  }), /source hash/);
});
