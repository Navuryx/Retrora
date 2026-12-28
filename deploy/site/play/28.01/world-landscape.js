const SOURCE = "++Fortnite+Release-28.01-CL-30313795";
const TERRAIN = "de5f9495fa06f27b71ba2007c0194208ae9aa5e1966e8d7691091f226fb84006";
const hash = async bytes => [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map(value => value.toString(16).padStart(2, "0")).join("");

export async function readLandscapeWeights(report, patchBytes, readPayload) {
  if (report?.source_build !== SOURCE || report.terrain_sha256 !== TERRAIN || report.playable !== false
      || report.native_landscape_materials_rendered !== false || !(patchBytes instanceof Uint8Array)
      || patchBytes.length > 1024 * 1024 || await hash(patchBytes) !== report.patch_sha256) {
    throw new Error("Landscape weights do not identify the verified original terrain patch.");
  }
  const patch = JSON.parse(new TextDecoder().decode(patchBytes));
  if (patch.source_build !== SOURCE || patch.terrain_sha256 !== TERRAIN || patch.cell_id !== report.cell_id
      || patch.full_resolution !== true || !Array.isArray(patch.components) || patch.components.length < 1 || patch.components.length > 16
      || !Array.isArray(report.components) || report.components.length !== patch.components.length
      || !Array.isArray(report.textures) || report.textures.length < 1 || report.textures.length > 64) {
    throw new Error("Original landscape component selection is invalid.");
  }
  const textures = new Map();
  let total = 0;
  for (const asset of report.textures) {
    if (!Number.isSafeInteger(asset.export_index) || asset.export_index < 0 || textures.has(asset.export_index)
        || !Number.isSafeInteger(asset.width) || !Number.isSafeInteger(asset.height) || asset.width < 1 || asset.height < 1
        || asset.width > 4096 || asset.height > 4096 || asset.bytes !== asset.width * asset.height * 4
        || asset.full_resolution !== true || asset.color_space !== "linear_weights"
        || !["PF_B8G8R8A8", "PF_R8G8B8A8"].includes(asset.pixel_format)
        || !/^[a-f0-9]{64}$/.test(asset.sha256) || asset.payload !== `${asset.sha256}.pixels`) {
      throw new Error("Original landscape weightmap metadata is invalid.");
    }
    total += asset.bytes;
    if (total > 64 * 1024 * 1024) throw new Error("Landscape weightmaps exceed the inspection memory limit.");
    textures.set(asset.export_index, { ...asset });
  }
  const components = new Map();
  for (const source of report.components) {
    const tile = patch.components.find(tile => tile.source_index === source.source_index);
    const properties = source.definition?.Properties;
    if (!tile || components.has(source.source_index) || source.definition?.Type !== "LandscapeComponent"
        || properties?.NumSubsections !== 1 || properties.SubsectionSizeQuads !== tile.quads || properties.ComponentSizeQuads !== tile.quads
        || !Array.isArray(tile.origin) || tile.origin.length !== 2 || !tile.origin.every(Number.isFinite)
        || !Array.isArray(tile.step) || tile.step.length !== 2 || !tile.step.every(value => Number.isFinite(value) && value > 0)
        || !Array.isArray(source.weightmap_exports) || source.weightmap_exports.length !== properties.WeightmapTextures?.length
        || !Array.isArray(properties.WeightmapLayerAllocations) || properties.WeightmapLayerAllocations.length > 64) {
      throw new Error("Original landscape component grid or layer selection is unsupported.");
    }
    const scale = properties.WeightmapScaleBias;
    if (!scale || ![scale.X, scale.Y, scale.Z, scale.W].every(Number.isFinite)) throw new Error("Original landscape weightmap coordinates are invalid.");
    const channels = new Set();
    const layers = properties.WeightmapLayerAllocations.map(allocation => {
      const slot = allocation.WeightmapTextureIndex, channel = allocation.WeightmapTextureChannel;
      const texture = textures.get(source.weightmap_exports[slot]);
      const path = allocation.LayerInfo?.ObjectPath;
      const reference = properties.WeightmapTextures[slot]?.ObjectPath;
      if (!Number.isSafeInteger(slot) || slot < 0 || !texture || !Number.isSafeInteger(channel) || channel < 0 || channel > 3
          || reference !== `/Game/Athena/Helios/Maps/Helios_Terrain.${texture.export_index}`
          || typeof path !== "string" || !path.startsWith("/Game/") || path.includes("..") || channels.has(`${slot}:${channel}`)) {
        throw new Error("Original landscape layer channel is invalid.");
      }
      channels.add(`${slot}:${channel}`);
      if (scale.X !== 1 / texture.width || scale.Y !== 1 / texture.height
          || scale.Z !== 0.5 / texture.width || scale.W !== 0.5 / texture.height
          || texture.width !== tile.quads + 1 || texture.height !== tile.quads + 1 || properties.WeightmapSubsectionOffset !== 1) {
        throw new Error("Original landscape weightmap atlas is unsupported.");
      }
      return { path, texture: texture.export_index, channel: texture.pixel_format === "PF_B8G8R8A8" ? [2, 1, 0, 3][channel] : channel };
    });
    components.set(source.source_index, { ...tile, layers });
  }
  for (const texture of textures.values()) {
    const pixels = await readPayload(texture.payload);
    if (!(pixels instanceof Uint8Array) || pixels.length !== texture.bytes || await hash(pixels) !== texture.sha256) {
      throw new Error("Original landscape weightmap bytes differ from their source hash.");
    }
    texture.pixels = pixels;
  }
  return { components: [...components.values()], textures, nativeMaterialsRendered: false };
}

export function landscapeWeightsAt(landscape, x, y) {
  if (![x, y].every(Number.isFinite)) return null;
  for (const component of landscape.components) {
    const gx = (x - component.origin[0]) / component.step[0], gy = (y - component.origin[1]) / component.step[1];
    if (gx < 0 || gy < 0 || gx > component.quads || gy > component.quads) continue;
    const left = Math.floor(gx), top = Math.floor(gy), right = Math.min(left + 1, component.quads), bottom = Math.min(top + 1, component.quads);
    const fx = gx - left, fy = gy - top;
    return component.layers.map(layer => {
      const texture = landscape.textures.get(layer.texture);
      const sample = (sx, sy) => texture.pixels[(sy * texture.width + sx) * 4 + layer.channel] / 255;
      const a = sample(left, top) * (1 - fx) + sample(right, top) * fx;
      const b = sample(left, bottom) * (1 - fx) + sample(right, bottom) * fx;
      return { path: layer.path, weight: a * (1 - fy) + b * fy };
    });
  }
  return null;
}
