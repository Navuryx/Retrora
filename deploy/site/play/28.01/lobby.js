import { lobbyMaterials, platformGlow } from "./materials.js";
import { renderBudget } from "../frontend.js?v=c0eb24b2cea9";
import { settleImage } from "./startup.js";
import { readEmote, readIdle, readMatchEmote, readRig, poseRig, posedBounds } from "./character.js?v=c0eb24b2cea9";
import { pakFilesBase } from "../frontend.js?v=c0eb24b2cea9";
import { readRadiance, skyIrradiance } from "./environment.js";

const text = new TextDecoder();

export function occupiedPlatform(scene) {
  const origin = scene.character?.world_matrix?.[3];
  if (!origin) return null;
  if (!Array.isArray(origin) || origin.length !== 4 || origin.some(value => !Number.isFinite(value))) throw new Error("The lobby character position is invalid.");
  let closest = null, distance = Infinity;
  for (const placement of scene.placements) {
    if (!placement.visible || !placement.mesh?.endsWith(".SM_LobbyLightDisc_Floating")) continue;
    const position = placement.world_matrix?.[3];
    if (!Array.isArray(position) || position.length !== 4 || position.some(value => !Number.isFinite(value))) throw new Error("The lobby platform position is invalid.");
    const squared = (origin[0] - position[0]) ** 2 + (origin[1] - position[1]) ** 2;
    if (squared < distance) { closest = placement; distance = squared; }
  }
  return closest;
}

export function projectLobbyPoint(camera, point, width, height) {
  if (!Array.isArray(point) || point.length !== 3 || point.some(value => !Number.isFinite(value)) || !Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) throw new Error("The lobby projection is invalid.");
  const matrix = cameraMatrix(camera, width / height);
  const clip = [0, 0, 0, 0].map((_, row) => matrix[row] * point[0] + matrix[row + 4] * point[1] + matrix[row + 8] * point[2] + matrix[row + 12]);
  if (clip[3] <= 0) return null;
  const x = (clip[0] / clip[3] * 0.5 + 0.5) * width;
  const y = (0.5 - clip[1] / clip[3] * 0.5) * height;
  return { x, y, visible: x >= 0 && x <= width && y >= 0 && y <= height };
}

export function readGeometry(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.byteLength < 28 || bytes.byteLength > 32 * 1024 * 1024) throw new Error("Invalid Winterfest model size.");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const jsonLength = view.getUint32(12, true);
  const binaryStart = 28 + jsonLength;
  if (view.getUint32(0, true) !== 0x46546c67 || view.getUint32(4, true) !== 2 || view.getUint32(8, true) !== bytes.length
      || view.getUint32(16, true) !== 0x4e4f534a || binaryStart > bytes.length
      || view.getUint32(24 + jsonLength, true) !== 0x004e4942
      || view.getUint32(20 + jsonLength, true) + binaryStart !== bytes.length) throw new Error("The Winterfest model is not a valid binary glTF.");
  const document = JSON.parse(text.decode(bytes.subarray(20, 20 + jsonLength)));
  if (document.buffers?.length !== 1 || document.buffers[0].uri || !Array.isArray(document.meshes)
      || document.meshes.length !== 1 || document.skins?.length || document.animations?.length) throw new Error("This lobby model requires an unsupported geometry adapter.");
  if (!Number.isSafeInteger(document.buffers[0].byteLength) || document.buffers[0].byteLength > bytes.length - binaryStart
      || bytes.length - binaryStart - document.buffers[0].byteLength > 3) throw new Error("The original lobby binary buffer length is invalid.");
  const node = document.nodes?.[0];
  if (document.nodes?.length !== 1 || node.mesh !== 0 || node.skin !== undefined
      || node.translation?.some(value => value !== 0) || node.scale?.some(value => value !== 1)
      || node.rotation?.some((value, index) => value !== [0, 0, 0, 1][index])
      || node.matrix?.some((value, index) => value !== (index % 5 === 0 ? 1 : 0))) throw new Error("The original lobby node transform requires an explicit adapter.");
  const binary = bytes.subarray(binaryStart);
  const accessor = index => {
    const value = document.accessors?.[index];
    const source = document.bufferViews?.[value?.bufferView];
    const components = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 }[value?.type];
    const size = { 5121: 1, 5123: 2, 5125: 4, 5126: 4 }[value?.componentType];
    if (!value || !source || source.buffer !== 0 || value.sparse || !components || !size
        || !Number.isSafeInteger(value.count) || value.count < 1 || value.count > 1500000) throw new Error("Invalid original lobby geometry stream.");
    const stride = source.byteStride ?? components * size;
    const start = (source.byteOffset ?? 0) + (value.byteOffset ?? 0);
    if (!Number.isSafeInteger(stride) || stride < components * size || !Number.isSafeInteger(start) || start < 0
        || start + (value.count - 1) * stride + components * size > binary.length
        || (value.byteOffset ?? 0) + (value.count - 1) * stride + components * size > source.byteLength) throw new Error("Original lobby geometry stream exceeds its buffer.");
    if (value.normalized && ![5121, 5123].includes(value.componentType)) throw new Error("The original normalized geometry stream is unsupported.");
    const result = value.componentType === 5126 || value.normalized ? new Float32Array(value.count * components) : new Uint32Array(value.count * components);
    const data = new DataView(binary.buffer, binary.byteOffset, binary.byteLength);
    for (let row = 0; row < value.count; row++) for (let column = 0; column < components; column++) {
      const offset = start + row * stride + column * size;
      result[row * components + column] = value.componentType === 5126 ? data.getFloat32(offset, true)
        : value.componentType === 5125 ? data.getUint32(offset, true) : value.componentType === 5123 ? data.getUint16(offset, true) : data.getUint8(offset);
      if (value.normalized) result[row * components + column] /= value.componentType === 5121 ? 255 : 65535;
    }
    if (result.some(number => !Number.isFinite(number))) throw new Error("Original lobby geometry contains invalid numbers.");
    return result;
  };
  if (document.meshes[0].primitives.length > 64) throw new Error("The original lobby model has too many sections.");
  return document.meshes[0].primitives.map(primitive => {
    if ((primitive.mode ?? 4) !== 4) throw new Error("The original lobby model is not a triangle mesh.");
    const positions = accessor(primitive.attributes.POSITION);
    const normals = accessor(primitive.attributes.NORMAL);
    const uv = primitive.attributes.TEXCOORD_0 === undefined ? new Float32Array(positions.length / 3 * 2) : accessor(primitive.attributes.TEXCOORD_0);
    const colors = primitive.attributes.COLOR_0 === undefined ? new Float32Array(positions.length / 3 * 4).fill(1) : accessor(primitive.attributes.COLOR_0);
    const indices = accessor(primitive.indices);
    if (!(positions instanceof Float32Array) || !(normals instanceof Float32Array) || indices instanceof Float32Array
        || positions.length % 3 || positions.length !== normals.length || uv.length !== positions.length / 3 * 2 || indices.length % 3
        || colors.length !== positions.length / 3 * 4 || colors.some(value => value < 0 || value > 1)
        || indices.some(index => index >= positions.length / 3)) throw new Error("The original lobby model has inconsistent geometry.");
    return { positions, normals, uv, colors, indices, material: document.materials?.[primitive.material]?.name || "" };
  });
}

function multiply(left, right) {
  const result = new Float32Array(16);
  for (let column = 0; column < 4; column++) for (let row = 0; row < 4; row++) {
    for (let index = 0; index < 4; index++) result[column * 4 + row] += left[index * 4 + row] * right[column * 4 + index];
  }
  return result;
}

export function cameraMatrix(camera, aspect) {
  if (!camera || ![...camera.position, ...camera.rotation, camera.horizontal_fov, aspect].every(Number.isFinite)
      || camera.position.length !== 3 || camera.rotation.length !== 3 || aspect <= 0
      || camera.horizontal_fov < 10 || camera.horizontal_fov > 150
      || (camera.reference_aspect !== undefined && (!Number.isFinite(camera.reference_aspect) || camera.reference_aspect < 0.25 || camera.reference_aspect > 8))) throw new Error("Invalid Winterfest lobby camera.");
  const [pitch, yaw, roll] = camera.rotation.map(value => value * Math.PI / 180);
  const [sp, cp, sy, cy, sr, cr] = [Math.sin(pitch), Math.cos(pitch), Math.sin(yaw), Math.cos(yaw), Math.sin(roll), Math.cos(roll)];
  const forward = [cp * cy, cp * sy, sp];
  const right = [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, -sr * cp];
  const up = [-(cr * sp * cy + sr * sy), cy * sr - cr * sp * sy, cr * cp];
  const dot = vector => vector.reduce((sum, value, index) => sum + value * camera.position[index], 0);
  const view = [right[0], up[0], -forward[0], 0, right[1], up[1], -forward[1], 0,
    right[2], up[2], -forward[2], 0, -dot(right), -dot(up), dot(forward), 1];
  const x = Math.min(1, (camera.reference_aspect ?? 16 / 9) / aspect) / Math.tan(camera.horizontal_fov * Math.PI / 360);
  const near = 5, far = 10000;
  return multiply([x, 0, 0, 0, 0, aspect * x, 0, 0, 0, 0, -(far + near) / (far - near), -1, 0, 0, -2 * far * near / (far - near), 0], view);
}

export function createLobbyClock() {
  const interval = 1000 / 30;
  let previous = null, pending = interval, elapsed = 0;
  return (time, visible = true) => {
    if (!Number.isFinite(time)) throw new Error("Invalid lobby frame time.");
    if (!visible) {
      previous = null;
      pending = interval;
      return null;
    }
    const delta = previous === null ? 0 : Math.min(250, Math.max(0, time - previous));
    previous = previous === null ? time : Math.max(previous, time);
    elapsed += delta / 1000;
    pending += delta;
    if (pending + 0.000001 < interval) return null;
    pending = Math.max(0, pending - interval * Math.floor((pending + 0.000001) / interval));
    return elapsed;
  };
}

export async function openLobby(canvas, manifest, cache, onError, options = {}) {
  const scene = JSON.parse(text.decode(cache.get("lobby-scene")));
  if (scene.source_build !== manifest.source_build || !Array.isArray(scene.placements) || scene.placements.length > 1024) throw new Error("The Winterfest lobby scene is invalid.");
  const gl = canvas.getContext("webgl2", { alpha: true, antialias: true, powerPreference: "high-performance" });
  if (!gl) throw new Error("This browser cannot create a WebGL2 game view. Update your browser or enable hardware acceleration.");
  const shader = (type, source) => {
    const object = gl.createShader(type);
    gl.shaderSource(object, source);
    gl.compileShader(object);
    if (!gl.getShaderParameter(object, gl.COMPILE_STATUS)) {
      gl.deleteShader(object);
      throw new Error("The Winterfest lobby shader could not be compiled.");
    }
    return object;
  };
  const vertex = shader(gl.VERTEX_SHADER, `#version 300 es
in vec3 position;
in vec3 normal;
in vec2 uv;
in vec4 vertexColor;
in vec4 joints;
in vec4 weights;
uniform sampler2D bones;
uniform bool animated;
uniform mat4 world;
uniform mat4 camera;
out vec3 surfaceNormal;
out vec3 worldPosition;
out vec2 textureUv;
out vec4 meshColor;
mat4 bone(float index) {
  int row = int(index);
  return mat4(texelFetch(bones, ivec2(0, row), 0), texelFetch(bones, ivec2(1, row), 0),
    texelFetch(bones, ivec2(2, row), 0), texelFetch(bones, ivec2(3, row), 0));
}
void main() {
  mat4 skin = mat4(1.0);
  if (animated) skin = bone(joints.x) * weights.x + bone(joints.y) * weights.y + bone(joints.z) * weights.z + bone(joints.w) * weights.w;
  vec3 skinned = (skin * vec4(position, 1.0)).xyz;
  vec3 skinnedNormal = mat3(skin) * normal;
  vec4 placed = world * vec4(skinned.xzy * 100.0, 1.0);
  gl_Position = camera * placed;
  worldPosition = placed.xyz;
  textureUv = uv;
  meshColor = vertexColor;
  surfaceNormal = transpose(inverse(mat3(world))) * skinnedNormal.xzy;
}`);
  const fragment = shader(gl.FRAGMENT_SHADER, `#version 300 es
precision highp float;
in vec3 surfaceNormal;
in vec3 worldPosition;
in vec2 textureUv;
in vec4 meshColor;
uniform vec3 tint;
uniform vec3 eye;
uniform vec3 glowColor;
uniform sampler2D diffuseMap;
uniform sampler2D normalMap;
uniform sampler2D glowMap;
uniform sampler2D specularMap;
uniform sampler2D platformMap;
uniform sampler2D skyMap;
uniform vec3 skySH[9];
uniform float skyIntensity;
uniform float skyRotation;
uniform float skyLod;
uniform bool useSky;
uniform bool groundOcclusion;
uniform vec3 keyDirection;
uniform vec3 keyColor;
uniform float keyIntensity;
uniform vec4 surface;
uniform vec3 flags;
uniform vec3 padGlow;
uniform vec3 padGradientLow;
uniform vec3 padGradientHigh;
uniform vec2 padState;
out vec4 color;
vec3 filmic(vec3 value) {
  vec3 x = max(value, vec3(0.0));
  return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}
vec3 skyDiffuse(vec3 n) {
  return max(vec3(0.0), skySH[0] * 0.282095 + skySH[1] * (0.488603 * n.y)
    + skySH[2] * (0.488603 * n.z) + skySH[3] * (0.488603 * n.x)
    + skySH[4] * (1.092548 * n.x * n.y) + skySH[5] * (1.092548 * n.y * n.z)
    + skySH[6] * (0.315392 * (3.0 * n.z * n.z - 1.0)) + skySH[7] * (1.092548 * n.x * n.z)
    + skySH[8] * (0.546274 * (n.x * n.x - n.y * n.y))) * skyIntensity;
}
void main() {
  vec3 n = normalize(surfaceNormal);
  if (flags.x < 0.5) {
    float light = 0.35 + 0.65 * abs(dot(n, normalize(vec3(-0.3, -0.4, 0.85))));
    color = vec4(tint * light, 1.0);
    return;
  }
  if (flags.y > 0.5) {
    vec3 a = dFdx(worldPosition), b = dFdy(worldPosition);
    vec2 u = dFdx(textureUv), v = dFdy(textureUv);
    vec3 t = cross(b, n) * u.x + cross(n, a) * v.x;
    vec3 bt = cross(b, n) * u.y + cross(n, a) * v.y;
    float lengthSquared = max(dot(t, t), dot(bt, bt));
    if (lengthSquared > 0.000001) {
      vec2 xy = texture(normalMap, textureUv).rg * 2.0 - 1.0;
      vec3 sampled = vec3(xy, sqrt(max(0.0, 1.0 - dot(xy, xy))));
      n = normalize(mat3(t * inversesqrt(lengthSquared), bt * inversesqrt(lengthSquared), n) * sampled);
    }
  }
  vec3 base = pow(texture(diffuseMap, textureUv).rgb, vec3(2.2)) * tint * surface.z;
  vec3 packedSurface = flags.z > 0.5 ? texture(specularMap, textureUv).rgb : vec3(0.5, 1.0, 1.0);
  float metalness = surface.x * packedSurface.g;
  float roughness = max(0.05, surface.y * packedSurface.b);
  vec3 reflectance = mix(vec3(0.08 * packedSurface.r), base, metalness);
  vec3 l = normalize(keyDirection);
  vec3 viewDirection = normalize(eye - worldPosition);
  float diffuse = max(0.0, dot(n, l));
  float specular = pow(max(0.0, dot(n, normalize(l + viewDirection))), mix(96.0, 4.0, roughness));
  vec3 direct = keyColor * keyIntensity;
  vec3 radiance = base * (1.0 - metalness) * ((useSky ? skyDiffuse(n) : vec3(0.25)) + direct * diffuse)
    + reflectance * specular * direct;
  if (useSky) {
    vec3 reflected = reflect(-viewDirection, n);
    vec2 skyUv = vec2(fract(atan(reflected.y, reflected.x) / 6.28318530718 + 0.5 - skyRotation), acos(clamp(reflected.z, -1.0, 1.0)) / 3.14159265359);
    vec3 fresnel = reflectance;
    fresnel += (1.0 - fresnel) * pow(1.0 - max(dot(n, viewDirection), 0.0), 5.0);
    if (groundOcclusion && flags.z > 0.5 && reflected.z < 0.0) fresnel = vec3(0.0);
    radiance += textureLod(skyMap, skyUv, roughness * skyLod).rgb * fresnel * skyIntensity;
  }
  vec3 emission = texture(glowMap, textureUv).rgb;
  if (flags.z > 0.5) {
    vec3 topMask = texture(platformMap, textureUv).rgb;
    float top = meshColor.r * (1.0 - meshColor.g);
    float disc = top * (topMask.r * padGlow.x + topMask.g * padGlow.y * padGlow.z);
    vec3 padEmission = glowColor * (disc + emission.g * padGlow.x + emission.r * padGlow.y * padGlow.z);
    if (padState.x < 0.5) {
      vec3 unoccupied = mix(padGradientLow, padGradientHigh, clamp(topMask.r * padState.y, 0.0, 1.0));
      radiance = mix(radiance, unoccupied * surface.z, top);
      radiance += padEmission * surface.w;
    } else radiance += padEmission;
  }
  else radiance += pow(emission, vec3(2.2)) * glowColor * surface.w;
  color = vec4(pow(filmic(radiance), vec3(1.0 / 2.2)), 1.0);
}`);
  const program = gl.createProgram();
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  gl.deleteShader(vertex);
  gl.deleteShader(fragment);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error("The Winterfest lobby renderer could not start.");
  const resources = [];
  const lighting = manifest.lobby_lighting;
  const sky = lighting ? readRadiance(cache.get(lighting.environment)) : null;
  const skyCoefficients = sky ? skyIrradiance(sky, lighting.rotation) : new Float32Array(27);
  const skyMipmaps = sky && !!gl.getExtension("EXT_color_buffer_float");
  let skyTexture = null;
  if (sky) {
    skyTexture = gl.createTexture();
    resources.push(["texture", skyTexture]);
    gl.bindTexture(gl.TEXTURE_2D, skyTexture);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, sky.width, sky.height, 0, gl.RGBA, gl.FLOAT, sky.pixels);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, skyMipmaps ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    if (skyMipmaps) gl.generateMipmap(gl.TEXTURE_2D);
  }
  const materials = lobbyMaterials(manifest, cache);
  const textures = new Map();
  const textureIds = new Set([...materials.values()].flatMap(material => [material.diffuse, material.normal, material.emissive, material.platform?.mask, material.platform?.surface]).filter(Boolean));
  const uploadTexture = source => {
    const texture = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, texture);
    if (source instanceof Uint8Array) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, source);
    else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    resources.push(["texture", texture]);
    return texture;
  };
  const white = uploadTexture(new Uint8Array([255, 255, 255, 255]));
  const black = uploadTexture(new Uint8Array([0, 0, 0, 255]));
  for (const id of textureIds) {
    const bitmap = await createImageBitmap(new Blob([cache.get(id)], { type: "image/png" }), { colorSpaceConversion: "none", premultiplyAlpha: "none" });
    try {
      if (bitmap.width > 4096 || bitmap.height > 4096) throw new Error("An original lobby texture exceeds its GPU size limit.");
      textures.set(id, uploadTexture(bitmap));
    } finally { bitmap.close(); }
  }
  const models = new Map();
  const draws = [];
  const occupied = occupiedPlatform(scene);
  const groundOcclusion = scene.placements.some(placement => placement.visible && placement.mesh?.endsWith(".SM_Lobby_Floor"));
  const tints = { SM_Lobby_Floor: [0.28, 0.4, 0.53], SM_Lobby_Room: [0.16, 0.23, 0.35],
    SM_Lobby_wall: [0.23, 0.31, 0.44], SM_LobbyLightDisc_Floating: [0.43, 0.73, 0.89],
    // The stand is four meshes: the disc, the light ring around it, the FX sheet above it and the
    // shadow blob under the character. Only the disc was listed here, so the FX sheet was skipped
    // and the platform rendered as a thin cyan sliver with the character floating above it. The ring
    // and blob are authored `visible: false` in the scene and stay skipped; they are listed so a
    // scene that does mark them visible draws them.
    SM_Lobby_Character_Pad_Light_Ring: [0.43, 0.73, 0.89], SM_LobbyLightDisc_Floating_FX: [0.43, 0.73, 0.89],
    SM_Character_ShadowBlob: [0.05, 0.06, 0.09] };
  const stand = new Set(["SM_LobbyLightDisc_Floating", "SM_Lobby_Floor", "SM_Lobby_Character_Pad_Light_Ring",
    "SM_LobbyLightDisc_Floating_FX", "SM_Character_ShadowBlob"]);
  const position = gl.getAttribLocation(program, "position");
  const normal = gl.getAttribLocation(program, "normal");
  const uv = gl.getAttribLocation(program, "uv");
  const vertexColor = gl.getAttribLocation(program, "vertexColor");
  const joints = gl.getAttribLocation(program, "joints");
  const weights = gl.getAttribLocation(program, "weights");
  const uploadPart = part => {
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    resources.push(["vertexArray", vao]);
    const streams = [[position, part.positions, 3], [normal, part.normals, 3], [uv, part.uv, 2], [vertexColor, part.colors || new Float32Array(part.positions.length / 3 * 4).fill(1), 4]];
    if (part.joints) streams.push([joints, part.joints, 4], [weights, part.weights, 4]);
    for (const [attribute, data, width] of streams) {
      const buffer = gl.createBuffer();
      resources.push(["buffer", buffer]);
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, data, gl.STATIC_DRAW);
      gl.enableVertexAttribArray(attribute);
      gl.vertexAttribPointer(attribute, width, gl.FLOAT, false, 0, 0);
    }
    const indices = gl.createBuffer();
    resources.push(["buffer", indices]);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, indices);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, part.indices, gl.STATIC_DRAW);
    let minX = Infinity, minY = Infinity, minZ = Infinity, maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
    for (let index = 0; index < part.positions.length; index += 3) {
      const x = part.positions[index], y = part.positions[index + 1], z = part.positions[index + 2];
      if (x < minX) minX = x; if (x > maxX) maxX = x;
      if (y < minY) minY = y; if (y > maxY) maxY = y;
      if (z < minZ) minZ = z; if (z > maxZ) maxZ = z;
    }
    return { vao, count: part.indices.length, material: materials.get(part.material), bounds: { min: [minX, minY, minZ], max: [maxX, maxY, maxZ] } };
  };
  for (const placement of scene.placements) {
    const name = placement.mesh?.split(".").at(-1);
    if (!placement.visible || !tints[name] || (scene.background && !stand.has(name))) continue;
    if (!manifest.assets.has(placement.asset) || manifest.assets.get(placement.asset).kind !== "mesh"
        || !Array.isArray(placement.world_matrix) || placement.world_matrix.length !== 4
        || placement.world_matrix.some(row => !Array.isArray(row) || row.length !== 4 || row.some(value => !Number.isFinite(value)))) throw new Error("An original lobby placement is invalid.");
    if (!models.has(placement.asset)) {
      const parts = readGeometry(cache.get(placement.asset)).map(uploadPart);
      models.set(placement.asset, parts);
    }
    const world = new Float32Array(placement.world_matrix.flat());
    const depthOnly = Boolean(scene.background) && name === "SM_Lobby_Floor";
    if (depthOnly) world[14] -= 5;
    draws.push({ parts: models.get(placement.asset), world, tint: tints[name], occupied: placement === occupied, depthOnly });
  }
  draws.sort((left, right) => Number(right.depthOnly) - Number(left.depthOnly));
  let idle, headPoint = null, feetZ = null;
  if (scene.character) {
    const character = scene.character;
    if (!Array.isArray(character.rigs) || character.rigs.length !== 2 || character.rigs.some(id => manifest.assets.get(id)?.kind !== "rig")
        || manifest.assets.get(character.animation)?.kind !== "animation" || !Array.isArray(character.world_matrix)
        || character.world_matrix.length !== 4 || character.world_matrix.some(row => !Array.isArray(row) || row.length !== 4 || row.some(value => !Number.isFinite(value)))) throw new Error("The original lobby character placement is invalid.");
    const metadata = JSON.parse(text.decode(cache.get(character.animation)));
    if (manifest.assets.get(metadata.payload)?.kind !== "frames") throw new Error("The original lobby idle frames are missing.");
    idle = readIdle(metadata, cache.get(metadata.payload));
    for (const id of character.rigs) {
      const rig = readRig(cache.get(id));
      const texture = gl.createTexture();
      resources.push(["texture", texture]);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      const initialPose = poseRig(rig, idle, 0);
      const bounds = posedBounds(rig, initialPose);
      const local = [(bounds.min[0] + bounds.max[0]) * 50, (bounds.min[2] + bounds.max[2]) * 50, bounds.max[1] * 100];
      const matrix = character.world_matrix.flat();
      const point = [0, 1, 2].map(axis => matrix[axis] * local[0] + matrix[axis + 4] * local[1] + matrix[axis + 8] * local[2] + matrix[axis + 12]);
      if (!headPoint || point[2] > headPoint[2]) headPoint = point;
      const feetLocal = [(bounds.min[0] + bounds.max[0]) * 50, (bounds.min[2] + bounds.max[2]) * 50, bounds.min[1] * 100];
      const feet = [0, 1, 2].map(axis => matrix[axis] * feetLocal[0] + matrix[axis + 4] * feetLocal[1] + matrix[axis + 8] * feetLocal[2] + matrix[axis + 12]);
      if (feetZ === null || feet[2] < feetZ) feetZ = feet[2];
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, 4, rig.joints.length, 0, gl.RGBA, gl.FLOAT, initialPose);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      draws.push({ parts: rig.parts.map(uploadPart), rig, texture, world: new Float32Array(character.world_matrix.flat()), tint: [0.7, 0.6, 0.5] });
    }
  }
  const playerDisc = draws.find(draw => draw.occupied);
  if (playerDisc && feetZ !== null) {
    const top = Math.max(...playerDisc.parts.map(part => part.bounds.max[1]));
    const floorContact = playerDisc.world[14] + playerDisc.world[10] * top * 100;
    const correction = floorContact - feetZ;
    for (const draw of draws) if (draw.rig) draw.world[14] += correction;
    if (headPoint) headPoint[2] += correction;
  }
  if (!draws.length) throw new Error("Winterfest has no drawable lobby geometry.");
  const uniforms = Object.fromEntries(["world", "camera", "tint", "eye", "glowColor", "diffuseMap", "normalMap", "glowMap", "platformMap", "specularMap", "surface", "flags", "padGlow", "padGradientLow", "padGradientHigh", "padState", "animated", "bones", "skyMap", "skyIntensity", "skyRotation", "skyLod", "useSky", "groundOcclusion", "keyDirection", "keyColor", "keyIntensity"].map(name => [name, gl.getUniformLocation(program, name)]));
  const skyUniform = gl.getUniformLocation(program, "skySH[0]");
  let backgroundUrl = null;
  if (scene.background) {
    if (manifest.assets.get(scene.background)?.kind !== "image" || !cache.has(scene.background)) throw new Error("The Winterfest lobby background is unavailable.");
    backgroundUrl = URL.createObjectURL(new Blob([cache.get(scene.background)], { type: "image/jpeg" }));
    const image = new Image();
    image.src = backgroundUrl;
    try { await settleImage(image); } catch (error) { URL.revokeObjectURL(backgroundUrl); throw error; }
    canvas.style.background = `#17233a url("${backgroundUrl}") center / cover no-repeat`;
  }
  let disposed = false;
  let frameRequest = 0, elapsed = 0;
  let emote = null, emoteStarted = 0, emoteRequest = 0;
  let sourcePromise = null;
  const loadedEmotes = new Map();

  function stopEmote() {
    emote = null;
    delete canvas.dataset.emote;
    options.onEmoteFrame?.();
  }

  async function loadMotion(name, signal) {
    if (name === "hoppindih") {
      const response = await fetch(new URL("./ui/hoppindih-creator.glb", import.meta.url), { signal });
      if (!response.ok) throw new Error("The lobby emote could not load.");
      return readEmote(new Uint8Array(await response.arrayBuffer()));
    }
    if (!sourcePromise) {
      sourcePromise = (async () => {
        const folder = new URL("./pkg-lobby-motion/", import.meta.url);
        const engine = await import(new URL("retrora_web.js?v=c0eb24b2cea9", folder).href);
        await engine.default({ module_or_path: new URL("retrora_web_bg.wasm?v=c0eb24b2cea9", folder) });
        return engine.open_paks(pakFilesBase(new URLSearchParams("release=1.8.1")), true);
      })().catch(error => { sourcePromise = null; throw error; });
    }
    const source = await sourcePromise;
    return readMatchEmote(JSON.parse(await source.lobby_emote(name)));
  }
  const clock = createLobbyClock();
  const portraitCamera = { ...scene.camera, horizontal_fov: scene.camera.horizontal_fov * 0.86 };
  let layoutKey = "";
  function resize() {
    if (disposed || document.hidden) return;
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const insets = options.insets?.(rect) || { top: 0, bottom: 0 };
    if (![insets.top, insets.bottom].every(value => Number.isFinite(value) && value >= 0) || insets.top + insets.bottom >= rect.height) throw new Error("The lobby view has invalid screen margins.");
    const viewHeight = rect.height - insets.top - insets.bottom;
    const budget = renderBudget();
    const scale = Math.min(devicePixelRatio || 1, budget.dpr, Math.sqrt(budget.pixels / (rect.width * rect.height)));
    const width = Math.max(1, Math.round(rect.width * scale)), height = Math.max(1, Math.round(rect.height * scale));
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    gl.viewport(0, Math.round(insets.bottom * scale), canvas.width, Math.max(1, Math.round(viewHeight * scale)));
    gl.enable(gl.DEPTH_TEST);
    gl.colorMask(true, true, true, true);
    if (scene.background) gl.clearColor(0, 0, 0, 0);
    else gl.clearColor(0.07, 0.11, 0.19, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.useProgram(program);
    const portrait = rect.width < 600 && rect.width < viewHeight;
    const camera = portrait ? portraitCamera : scene.camera;
    gl.uniformMatrix4fv(uniforms.camera, false, cameraMatrix(camera, rect.width / viewHeight));
    const key = `${rect.width}:${rect.height}:${insets.top}:${insets.bottom}`;
    if (key !== layoutKey) {
      const project = point => {
        const result = projectLobbyPoint(camera, point, rect.width, viewHeight);
        return result ? { ...result, y: result.y + insets.top } : null;
      };
      const party = scene.placements.filter(placement => placement !== occupied && placement.visible && placement.mesh?.endsWith(".SM_LobbyLightDisc_Floating"))
        .map(placement => project([placement.world_matrix[3][0], placement.world_matrix[3][1], placement.world_matrix[3][2] + 130]))
        .filter(Boolean).sort((left, right) => left.x - right.x);
      options.onLayout?.({ character: headPoint ? project(headPoint) : null, party, width: rect.width, height: rect.height });
      layoutKey = key;
    }
    gl.uniform3fv(uniforms.eye, scene.camera.position);
    gl.uniform1i(uniforms.diffuseMap, 0);
    gl.uniform1i(uniforms.normalMap, 1);
    gl.uniform1i(uniforms.glowMap, 2);
    gl.uniform1i(uniforms.platformMap, 4);
    gl.uniform1i(uniforms.specularMap, 6);
    gl.uniform1i(uniforms.bones, 3);
    gl.uniform1i(uniforms.skyMap, 5);
    gl.uniform1i(uniforms.useSky, sky ? 1 : 0);
    gl.uniform1i(uniforms.groundOcclusion, groundOcclusion ? 1 : 0);
    gl.uniform1f(uniforms.skyIntensity, lighting?.intensity ?? 0);
    gl.uniform1f(uniforms.skyRotation, (lighting?.rotation ?? 0) / 360);
    gl.uniform1f(uniforms.skyLod, skyMipmaps ? Math.floor(Math.log2(Math.max(sky.width, sky.height))) : 0);
    gl.uniform3fv(skyUniform, skyCoefficients);
    gl.uniform3fv(uniforms.keyDirection, lighting?.directional.direction ?? [-0.648, 0.6, 0.47]);
    gl.uniform3fv(uniforms.keyColor, lighting?.directional.color ?? [1, 1, 1]);
    gl.uniform1f(uniforms.keyIntensity, lighting?.directional.intensity ?? 0.75);
    gl.activeTexture(gl.TEXTURE5);
    gl.bindTexture(gl.TEXTURE_2D, skyTexture || black);
    const characterTexture = draws.find(draw => draw.texture)?.texture;
    if (characterTexture) {
      gl.activeTexture(gl.TEXTURE3);
      gl.bindTexture(gl.TEXTURE_2D, characterTexture);
    }
    for (const draw of draws) {
      gl.colorMask(!draw.depthOnly, !draw.depthOnly, !draw.depthOnly, !draw.depthOnly);
      gl.uniformMatrix4fv(uniforms.world, false, draw.world);
      gl.uniform1i(uniforms.animated, draw.rig ? 1 : 0);
      if (draw.rig) {
        gl.activeTexture(gl.TEXTURE3);
        gl.bindTexture(gl.TEXTURE_2D, draw.texture);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 4, draw.rig.joints.length, gl.RGBA, gl.FLOAT, poseRig(draw.rig, idle, elapsed, emote, elapsed - emoteStarted));
      }
      for (const part of draw.parts) {
        const material = part.material;
        gl.uniform3fv(uniforms.tint, material?.tint || draw.tint);
        gl.uniform3fv(uniforms.glowColor, material?.glow || [0, 0, 0]);
        gl.uniform4fv(uniforms.surface, material ? [material.metalness, material.roughness, material.brightness, material.glowPower] : [0, 0.6, 1, 0]);
        gl.uniform3fv(uniforms.flags, [material ? 1 : 0, material?.normal ? 1 : 0, material?.platform ? 1 : 0]);
        gl.uniform3fv(uniforms.padGlow, material?.platform ? platformGlow(material, !!draw.occupied, false) : [0, 0, 0]);
        gl.uniform3fv(uniforms.padGradientLow, material?.platform?.gradientLow || [0, 0, 0]);
        gl.uniform3fv(uniforms.padGradientHigh, material?.platform?.gradientHigh || [0, 0, 0]);
        gl.uniform2fv(uniforms.padState, [draw.occupied ? 1 : 0, material?.platform?.emptyMidtone || 0]);
        for (const [unit, texture] of [[0, textures.get(material?.diffuse) || white], [1, textures.get(material?.normal) || white], [2, textures.get(material?.emissive) || black], [4, textures.get(material?.platform?.mask) || black], [6, textures.get(material?.platform?.surface) || white]]) {
          gl.activeTexture(gl.TEXTURE0 + unit);
          gl.bindTexture(gl.TEXTURE_2D, texture);
        }
        gl.bindVertexArray(part.vao);
        gl.drawElements(gl.TRIANGLES, part.count, gl.UNSIGNED_INT, 0);
      }
    }
    gl.bindVertexArray(null);
    canvas.dataset.animationTime = elapsed.toFixed(3);
  }
  const animate = time => {
    if (disposed) return;
    frameRequest = requestAnimationFrame(animate);
    const next = clock(time, !document.hidden);
    if (next === null) return;
    elapsed = next;
    if (emote) {
      const time = elapsed - emoteStarted;
      if (time >= emote.duration) stopEmote();
      else options.onEmoteFrame?.(time, canvas.dataset.emote);
    }
    try { resize(); } catch (error) { onError(error); }
  };
  if (idle) frameRequest = requestAnimationFrame(animate);
  const lost = event => {
    event.preventDefault();
    onError(new Error("The graphics connection was interrupted. Please try again."));
  };
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  canvas.addEventListener("webglcontextlost", lost);
  document.addEventListener("visibilitychange", resize);
  return { resize, async playEmote(name, signal) {
    const request = ++emoteRequest;
    if (name === "stop") {
      stopEmote();
      return;
    }
    if (!["dance", "pony", "hoppindih"].includes(name) || !idle) throw new Error("The lobby emote is unavailable.");
    if (!loadedEmotes.has(name)) {
      const pending = loadMotion(name, signal).catch(error => { loadedEmotes.delete(name); throw error; });
      loadedEmotes.set(name, pending);
    }
    const motion = await loadedEmotes.get(name);
    if (disposed || request !== emoteRequest) return;
    stopEmote();
    emote = motion;
    emoteStarted = elapsed;
    canvas.dataset.emote = name;
  }, dispose() {
    if (disposed) return;
    disposed = true;
    stopEmote();
    if (sourcePromise) {
      const source = sourcePromise;
      void Promise.allSettled(loadedEmotes.values()).then(() => source).then(paks => paks.free()).catch(() => {});
    }
    cancelAnimationFrame(frameRequest);
    if (backgroundUrl) URL.revokeObjectURL(backgroundUrl);
    canvas.style.background = "";
    observer.disconnect();
    canvas.removeEventListener("webglcontextlost", lost);
    document.removeEventListener("visibilitychange", resize);
    for (const [type, resource] of resources) {
      if (type === "buffer") gl.deleteBuffer(resource);
      else if (type === "texture") gl.deleteTexture(resource);
      else gl.deleteVertexArray(resource);
    }
    gl.deleteProgram(program);
  } };
}
