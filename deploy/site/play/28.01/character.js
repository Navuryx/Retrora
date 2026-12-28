const decoder = new TextDecoder();

function product(a, b) {
  const result = new Float32Array(16);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) result[c * 4 + r] += a[k * 4 + r] * b[c * 4 + k];
  return result;
}

function transform(t, q, s) {
  const [x, y, z, w] = q;
  return new Float32Array([
    (1 - 2 * (y * y + z * z)) * s[0], 2 * (x * y + z * w) * s[0], 2 * (x * z - y * w) * s[0], 0,
    2 * (x * y - z * w) * s[1], (1 - 2 * (x * x + z * z)) * s[1], 2 * (y * z + x * w) * s[1], 0,
    2 * (x * z + y * w) * s[2], 2 * (y * z - x * w) * s[2], (1 - 2 * (x * x + y * y)) * s[2], 0,
    t[0], t[1], t[2], 1,
  ]);
}

export function readRig(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length < 28 || bytes.length > 32 * 1024 * 1024) throw new Error("Invalid character model size.");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const jsonLength = view.getUint32(12, true), start = jsonLength + 28;
  if (view.getUint32(0, true) !== 0x46546c67 || view.getUint32(4, true) !== 2 || view.getUint32(8, true) !== bytes.length
      || view.getUint32(16, true) !== 0x4e4f534a || start > bytes.length || view.getUint32(start - 4, true) !== 0x004e4942
      || view.getUint32(start - 8, true) + start !== bytes.length) throw new Error("Invalid character binary glTF.");
  const source = JSON.parse(decoder.decode(bytes.subarray(20, 20 + jsonLength)));
  if (source.buffers?.length !== 1 || source.buffers[0].uri || source.buffers[0].byteLength > bytes.length - start
      || bytes.length - start - source.buffers[0].byteLength > 3 || source.skins?.length !== 1
      || source.meshes?.length !== 1 || !source.nodes?.length || source.nodes.length > 512 || source.animations?.length) throw new Error("Unsupported original character rig.");
  const stream = index => {
    const a = source.accessors?.[index], b = source.bufferViews?.[a?.bufferView];
    const width = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 }[a?.type];
    const size = { 5121: 1, 5123: 2, 5125: 4, 5126: 4 }[a?.componentType];
    if (!a || !b || b.buffer !== 0 || a.sparse || a.normalized || !width || !size || !Number.isSafeInteger(a.count)
        || a.count < 1 || a.count > 200000) throw new Error("Invalid character vertex stream.");
    const offset = (b.byteOffset ?? 0) + (a.byteOffset ?? 0), stride = b.byteStride ?? width * size;
    const length = (a.count - 1) * stride + width * size;
    if (![offset, stride, b.byteLength, a.byteOffset ?? 0].every(Number.isSafeInteger) || offset < 0 || (a.byteOffset ?? 0) < 0
        || stride < width * size || offset + length > source.buffers[0].byteLength || (a.byteOffset ?? 0) + length > b.byteLength) throw new Error("Character stream exceeds its original buffer.");
    const result = a.componentType === 5126 ? new Float32Array(a.count * width) : new Uint32Array(a.count * width);
    for (let i = 0; i < a.count; i++) for (let j = 0; j < width; j++) {
      const position = start + offset + i * stride + j * size;
      result[i * width + j] = a.componentType === 5126 ? view.getFloat32(position, true)
        : size === 4 ? view.getUint32(position, true) : size === 2 ? view.getUint16(position, true) : view.getUint8(position);
    }
    if (result.some(value => !Number.isFinite(value))) throw new Error("Character stream contains nonfinite numbers.");
    return result;
  };
  const skin = source.skins[0], nodes = source.nodes;
  if (!Array.isArray(skin.joints) || !skin.joints.length || skin.joints.length > 256 || new Set(skin.joints).size !== skin.joints.length
      || skin.joints.some(index => !Number.isSafeInteger(index) || !nodes[index])) throw new Error("Invalid character skeleton joints.");
  const parents = new Int32Array(nodes.length).fill(-1), names = new Set();
  for (let index = 0; index < nodes.length; index++) {
    const node = nodes[index];
    const anonymousMesh = node.name === undefined && node.mesh === 0 && node.skin === 0 && !skin.joints.includes(index) && !node.children?.length;
    if (node.matrix || (!anonymousMesh && (typeof node.name !== "string" || names.has(node.name.toLowerCase())))) throw new Error("Invalid character skeleton node.");
    if (node.name) names.add(node.name.toLowerCase());
    for (const [value, length] of [[node.translation ?? [0, 0, 0], 3], [node.rotation ?? [0, 0, 0, 1], 4], [node.scale ?? [1, 1, 1], 3]]) {
      if (!Array.isArray(value) || value.length !== length || value.some(number => !Number.isFinite(number))) throw new Error("Invalid character rest transform.");
    }
    if (node.weights?.some(value => value !== 0)) throw new Error("Character facial weights need an explicit adapter.");
    for (const child of node.children || []) {
      if (!Number.isSafeInteger(child) || !nodes[child] || child === index || parents[child] !== -1) throw new Error("Invalid character skeleton hierarchy.");
      parents[child] = index;
    }
  }
  for (let index = 0; index < nodes.length; index++) {
    let parent = index, depth = 0;
    while (parent !== -1) {
      if (++depth > nodes.length) throw new Error("Character skeleton contains a cycle.");
      parent = parents[parent];
    }
  }
  const inverse = stream(skin.inverseBindMatrices);
  if (!(inverse instanceof Float32Array) || inverse.length !== skin.joints.length * 16 || source.meshes[0].weights?.some(value => value !== 0)) throw new Error("Invalid character bind pose.");
  if (source.meshes[0].primitives.length > 32) throw new Error("Too many character material sections.");
  const parts = source.meshes[0].primitives.map(primitive => {
    if ((primitive.mode ?? 4) !== 4) throw new Error("Character section is not triangles.");
    const positions = stream(primitive.attributes.POSITION), normals = stream(primitive.attributes.NORMAL);
    const uv = stream(primitive.attributes.TEXCOORD_0), joints = stream(primitive.attributes.JOINTS_0), weights = stream(primitive.attributes.WEIGHTS_0);
    const indices = stream(primitive.indices), count = positions.length / 3;
    if (!(positions instanceof Float32Array) || !(normals instanceof Float32Array) || !(uv instanceof Float32Array)
        || joints instanceof Float32Array || !(weights instanceof Float32Array) || indices instanceof Float32Array
        || !Number.isSafeInteger(count) || normals.length !== positions.length || uv.length !== count * 2 || weights.length !== count * 4
        || joints.length !== weights.length || indices.length % 3 || indices.some(index => index >= count)
        || joints.some(index => index >= skin.joints.length)) throw new Error("Character section streams do not agree.");
    for (let vertex = 0; vertex < count; vertex++) {
      const values = weights.subarray(vertex * 4, vertex * 4 + 4);
      if (values.some(value => value < 0 || value > 1) || Math.abs(values.reduce((a, b) => a + b, 0) - 1) > 0.01) throw new Error("Invalid character joint weights.");
    }
    return { positions, normals, uv, joints: new Float32Array(joints), weights, indices, material: source.materials?.[primitive.material]?.name || "" };
  });
  return { parts, nodes, parents, inverse, joints: skin.joints };
}

export function readIdle(metadata, bytes) {
  if (metadata.source_build !== "++Fortnite+Release-28.01-CL-30313795" || metadata.sequence !== "Female_Commando_Idle_01"
      || !Number.isFinite(metadata.duration) || metadata.duration <= 0 || metadata.duration > 120
      || !Number.isSafeInteger(metadata.frames) || metadata.frames < 2 || metadata.frames > 1800
      || !Array.isArray(metadata.bones) || !metadata.bones.length || metadata.bones.length > 1024
      || !(bytes instanceof Uint8Array) || bytes.length !== metadata.frames * metadata.bones.length * 40 || bytes.length !== metadata.bytes) throw new Error("Invalid original lobby idle.");
  const names = new Map();
  metadata.bones.forEach((bone, index) => {
    if (typeof bone.name !== "string" || names.has(bone.name.toLowerCase()) || !Number.isSafeInteger(bone.parent)
        || bone.parent < -1 || bone.parent >= index) throw new Error("Invalid original animation skeleton.");
    names.set(bone.name.toLowerCase(), index);
  });
  const values = new Float32Array(bytes.length / 4), view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  for (let index = 0; index < values.length; index++) values[index] = view.getFloat32(index * 4, true);
  for (let offset = 0; offset < values.length; offset += 10) {
    const pose = values.subarray(offset, offset + 10), magnitude = Math.hypot(...pose.subarray(3, 7));
    if (pose.some(value => !Number.isFinite(value) || Math.abs(value) > 100000) || Math.abs(magnitude - 1) > 0.02) throw new Error("Invalid original animation pose.");
  }
  return { ...metadata, names, values };
}

export function readEmote(bytes) {
  if (bytes.length < 28 || bytes.length > 1024 * 1024) throw new Error("The lobby emote is invalid.");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const jsonLength = view.getUint32(12, true), start = jsonLength + 28;
  if (view.getUint32(0, true) !== 0x46546c67 || view.getUint32(4, true) !== 2 || view.getUint32(8, true) !== bytes.length
      || view.getUint32(16, true) !== 0x4e4f534a || start > bytes.length || view.getUint32(start - 4, true) !== 0x004e4942) {
    throw new Error("The lobby emote could not be read.");
  }
  const data = JSON.parse(decoder.decode(bytes.subarray(20, 20 + jsonLength)));
  const animation = data.animations?.[0];
  if (!animation || animation.channels.length > 64) throw new Error("The lobby emote has invalid tracks.");
  function readValues(index, style, width) {
    const accessor = data.accessors?.[index], buffer = data.bufferViews?.[accessor?.bufferView];
    const length = accessor?.count * width * 4;
    const offset = (accessor?.byteOffset ?? 0) + (buffer?.byteOffset ?? 0);
    if (!accessor || !buffer || buffer.buffer !== 0 || accessor.componentType !== 5126 || accessor.type !== style
        || !Number.isSafeInteger(accessor.count) || accessor.count < 2 || accessor.count > 600
        || !Number.isSafeInteger(offset) || offset < 0 || start + offset + length > bytes.length
        || buffer.byteStride || accessor.sparse) throw new Error("The lobby emote has invalid keyframes.");
    return Array.from({ length: accessor.count * width }, (_, i) => view.getFloat32(start + offset + i * 4, true));
  }
  const tracks = new Map();
  for (const channel of animation.channels) {
    const { node, path } = channel.target;
    if (!["rotation", "translation"].includes(path)) continue;
    const name = data.nodes[node]?.name?.toLowerCase();
    const sampler = animation.samplers[channel.sampler], rotation = path === "rotation", width = rotation ? 4 : 3;
    const times = readValues(sampler.input, "SCALAR", 1);
    const values = readValues(sampler.output, rotation ? "VEC4" : "VEC3", width);
    if (!name || (sampler.interpolation && sampler.interpolation !== "LINEAR") || values.length !== times.length * width
        || times[0] !== 0 || times.some((time, i) => !Number.isFinite(time) || (i && time <= times[i - 1]))
        || values.some(value => !Number.isFinite(value))) throw new Error("The lobby emote has invalid motion data.");
    const track = tracks.get(name) || {};
    track[path] = { times, values, width };
    tracks.set(name, track);
  }
  if (!tracks.size) throw new Error("The lobby emote has no motion data.");
  return { tracks, duration: 7, repeat: true };
}

export function readMatchEmote(value) {
  const { times, tracks: source } = value;
  if (!Array.isArray(times) || times.length < 2 || times.length > 500 || times[0] !== 0
      || times.some((time, i) => !Number.isFinite(time) || (i > 0 && time <= times[i - 1]))
      || times.at(-1) > 20 || !source || Object.keys(source).length > 512) throw new Error("The emote has an invalid timeline.");
  const tracks = new Map();
  for (const [name, original] of Object.entries(source)) {
    const track = {};
    for (const [key, width] of [["rotation", 4], ["translation", 3]]) {
      const part = original[key];
      if (!part) continue;
      const { values, reference } = part;
      if (!Array.isArray(values) || values.length !== times.length * width || values.some(value => !Number.isFinite(value))
          || (key === "rotation" && (!Array.isArray(reference) || reference.length !== 4 || reference.some(value => !Number.isFinite(value))))) {
        throw new Error("The emote has invalid keyframes.");
      }
      track[key] = { times, values, width, reference };
    }
    tracks.set(name, track);
  }
  if (!tracks.size) throw new Error("The emote has no tracks.");
  return { tracks, duration: times.at(-1), repeat: false };
}

function multiplyQuaternion([ax, ay, az, aw], [bx, by, bz, bw]) {
  return [
    aw * bx + ax * bw + ay * bz - az * by,
    aw * by - ax * bz + ay * bw + az * bx,
    aw * bz + ax * by - ay * bx + az * bw,
    aw * bw - ax * bx - ay * by - az * bz,
  ];
}

function emoteValue(track, elapsed, repeat) {
  const { times, values, width } = track;
  const at = repeat ? elapsed % times.at(-1) : Math.min(elapsed, times.at(-1));
  if (at === times.at(-1)) return values.slice(-width);
  const next = times.findIndex(time => time > at);
  const previous = next - 1, blend = (at - times[previous]) / (times[next] - times[previous]);
  const first = values.slice(previous * width, (previous + 1) * width);
  const second = values.slice(next * width, (next + 1) * width);
  const sign = width === 4 && first.reduce((sum, value, i) => sum + value * second[i], 0) < 0 ? -1 : 1;
  return first.map((value, i) => value * (1 - blend) + second[i] * sign * blend);
}

export function poseRig(rig, idle, elapsed, emote = null, emoteTime = 0) {
  if (!Number.isFinite(elapsed)) throw new Error("Invalid lobby animation time.");
  const frame = ((elapsed % idle.duration + idle.duration) % idle.duration) / idle.duration * (idle.frames - 1);
  const first = Math.floor(frame), second = Math.min(first + 1, idle.frames - 1), fraction = frame - first;
  const globals = new Array(rig.nodes.length), visiting = new Set();
  const global = index => {
    if (globals[index]) return globals[index];
    if (visiting.has(index)) throw new Error("Invalid character pose hierarchy.");
    visiting.add(index);
    const node = rig.nodes[index], bone = idle.names.get(node.name?.toLowerCase());
    let local;
    if (bone === undefined) local = transform(node.translation || [0, 0, 0], node.rotation || [0, 0, 0, 1], node.scale || [1, 1, 1]);
    else {
      const a = (first * idle.bones.length + bone) * 10, b = (second * idle.bones.length + bone) * 10;
      const mix = component => idle.values[a + component] * (1 - fraction) + idle.values[b + component] * fraction;
      const dot = [3, 4, 5, 6].reduce((sum, component) => sum + idle.values[a + component] * idle.values[b + component], 0);
      const sign = dot < 0 ? -1 : 1;
      const q = [3, 5, 4, 6].map(component => idle.values[a + component] * (1 - fraction) + sign * idle.values[b + component] * fraction);
      q[3] *= -1;
      const length = Math.hypot(...q);
      const position = [mix(0) / 100, mix(2) / 100, mix(1) / 100];
      let rotation = q.map(value => value / length);
      const motion = emote?.tracks.get(node.name.toLowerCase());
      if (motion?.rotation) {
        const [x, y, z, w] = motion.rotation.reference || motion.rotation.values;
        const sample = emoteValue(motion.rotation, emoteTime, emote.repeat);
        const sampleLength = Math.hypot(...sample);
        const inverse = [-x, -y, -z, w];
        if (sampleLength > 0.001) {
          const current = sample.map(value => value / sampleLength);
          rotation = motion.rotation.reference
            ? multiplyQuaternion(multiplyQuaternion(current, inverse), node.rotation || rotation)
            : multiplyQuaternion(rotation, multiplyQuaternion(inverse, current));
        }
      }
      if (motion?.translation) {
        const sample = emoteValue(motion.translation, emoteTime, emote.repeat);
        for (let axis = 0; axis < 3; axis++) position[axis] += sample[axis] - motion.translation.values[axis];
      }
      local = transform(position, rotation, [mix(7), mix(9), mix(8)]);
    }
    globals[index] = rig.parents[index] < 0 ? local : product(global(rig.parents[index]), local);
    visiting.delete(index);
    return globals[index];
  };
  const palette = new Float32Array(rig.joints.length * 16);
  rig.joints.forEach((node, index) => palette.set(product(global(node), rig.inverse.subarray(index * 16, index * 16 + 16)), index * 16));
  if (palette.some(value => !Number.isFinite(value))) throw new Error("Character animation produced an invalid pose.");
  return palette;
}

export function posedBounds(rig, palette) {
  if (!(palette instanceof Float32Array) || palette.length !== rig.joints.length * 16 || palette.some(value => !Number.isFinite(value))) throw new Error("The character bounds need a valid pose.");
  const min = [Infinity, Infinity, Infinity], max = [-Infinity, -Infinity, -Infinity];
  for (const part of rig.parts) for (let vertex = 0; vertex < part.positions.length / 3; vertex++) {
    const point = [0, 0, 0];
    for (let influence = 0; influence < 4; influence++) {
      const index = vertex * 4 + influence, weight = part.weights[index], joint = part.joints[index] * 16;
      for (let axis = 0; axis < 3; axis++) point[axis] += weight * (palette[joint + axis] * part.positions[vertex * 3]
        + palette[joint + 4 + axis] * part.positions[vertex * 3 + 1] + palette[joint + 8 + axis] * part.positions[vertex * 3 + 2] + palette[joint + 12 + axis]);
    }
    for (let axis = 0; axis < 3; axis++) { min[axis] = Math.min(min[axis], point[axis]); max[axis] = Math.max(max[axis], point[axis]); }
  }
  if (![...min, ...max].every(Number.isFinite)) throw new Error("The character has invalid posed bounds.");
  return { min, max };
}
