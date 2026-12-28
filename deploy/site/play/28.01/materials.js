const decoder = new TextDecoder();

export function lobbyMaterials(manifest, cache) {
  const paths = new Map();
  for (const asset of manifest.assets.values()) for (const path of asset.source_paths || []) {
    const key = path.toLowerCase();
    if (paths.has(key) && paths.get(key) !== asset.id) throw new Error("Original material asset paths are ambiguous.");
    paths.set(key, asset.id);
  }
  const texture = reference => {
    if (!reference) return null;
    const path = reference.ObjectPath;
    if (typeof path !== "string" || !/^\/(Game|Engine)\/.+\.\d+$/.test(path) || path.includes("..")) throw new Error("An original material texture reference is invalid.");
    const original = path.startsWith("/Game/") ? "FortniteGame/Content/" + path.slice(6) : "Engine/Content/" + path.slice(8);
    const id = paths.get((original.replace(/\.\d+$/, "") + ".png").toLowerCase());
    if (!id || manifest.assets.get(id).kind !== "image" || !cache.has(id)) throw new Error("An original lobby material texture is missing.");
    return id;
  };
  const scalar = (material, names, fallback) => {
    for (const name of names) if (Object.hasOwn(material.Scalars || {}, name)) {
      const number = material.Scalars[name];
      if (!Number.isFinite(number) || Math.abs(number) > 1000) throw new Error("An original lobby material scalar is invalid.");
      return number;
    }
    return fallback;
  };
  const color = (material, name, fallback) => {
    const value = material.Colors?.[name];
    if (!value) return fallback;
    const result = [value.R, value.G, value.B];
    if (result.some(number => !Number.isFinite(number) || number < 0 || number > 32)) throw new Error("An original lobby material color is invalid.");
    return result;
  };
  const materials = new Map();
  for (const asset of manifest.assets.values()) {
    if (asset.kind !== "material") continue;
    const source = asset.source_paths?.[0] || "";
    const name = source.split("/").at(-1).replace(/\.json$/, "");
    if (!["M_Lobby_Floor", "M_Lobby_Pad_Floating", "F_MED_Commando_01", "F_MED_Commando_Hair_01", "F_MED_Commando_Head_01"].includes(name)) continue;
    const bytes = cache.get(asset.id);
    if (!bytes || bytes.byteLength > 2 * 1024 * 1024) throw new Error("Original lobby material data is unavailable.");
    const original = JSON.parse(decoder.decode(bytes));
    if (original.BlendMode !== 0 || original.IsNull === true || materials.has(name)) throw new Error("The original opaque lobby material requires a different adapter.");
    materials.set(name, {
      diffuse: texture(original.Textures?.PM_Diffuse), normal: texture(original.Textures?.PM_Normals),
      emissive: texture(original.Textures?.PM_Emissive), tint: color(original, "DiffuseColor01", [1, 1, 1]),
      glow: color(original, "EmissiveColorX", [1, 1, 1]),
      metalness: Math.min(1, Math.max(0, scalar(original, ["Metalness", "Metal"], 0))),
      roughness: Math.min(1, Math.max(0.05, scalar(original, ["RoughnessM1", "Roughness1"], 0.6))),
      brightness: Math.max(0, scalar(original, ["BrightnessDiffuse"], 1)),
      glowPower: Math.max(0, scalar(original, ["EmissiveOffState"], 0)),
      platform: name === "M_Lobby_Pad_Floating" ? {
        surface: texture(original.Textures?.PM_SpecularMasks),
        gradientLow: color(original, "IconGradColor_RChan_A", [0, 0, 0]),
        gradientHigh: color(original, "IconGradColor_RChan_B", [0, 0, 0]),
        emptyMidtone: Math.min(1, Math.max(0, scalar(original, ["MidtoneBlendUnoccupied"], 0))),
        mask: texture(original.Textures?.T_Lobby_Character_PadSmall_E_LargeParties),
        center: Math.max(0, scalar(original, ["BrightnessCenter"], 0)),
        edge: Math.max(0, scalar(original, ["BrightnessEdge"], 0)),
        emptyCenter: Math.max(0, scalar(original, ["BrightnessCenterUnoccupied"], 0)),
        emptyEdge: Math.max(0, scalar(original, ["BrightnessEdgeUnoccupied"], 0)),
        ring: Math.max(0, scalar(original, ["GlowRing"], 0)),
        selectedPower: Math.max(0, scalar(original, ["SelectedEmissivePower"], 1)),
        selectedMultiplier: Math.max(0, scalar(original, ["SelectedEmissiveMult"], 1)),
      } : null,
    });
  }
  return materials;
}

export function platformGlow(material, occupied, selected) {
  if (!material?.platform || typeof occupied !== "boolean" || typeof selected !== "boolean" || (selected && !occupied)) throw new Error("The lobby platform state is invalid.");
  const source = material.platform;
  const multiplier = selected ? source.selectedPower * source.selectedMultiplier : 1;
  return [(occupied ? source.center : source.emptyCenter) * multiplier, (occupied ? source.edge : source.emptyEdge) * multiplier, source.ring];
}
