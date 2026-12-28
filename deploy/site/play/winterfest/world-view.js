import { cameraMatrix } from "./lobby.js";
import { renderBudget } from "../frontend.js?v=c638533f9604";
import { worldBatches } from "./world.js";
import { terrainModels, terrainHeight } from "./world-terrain.js";

export function worldBounds(scene, models) {
  const bounds = new Map();
  for (const [mesh, parts] of models) {
    const low = [Infinity, Infinity, Infinity], high = [-Infinity, -Infinity, -Infinity];
    for (const part of parts) for (let vertex = 0; vertex < part.positions.length; vertex += 3) for (let axis = 0; axis < 3; axis++) {
      const value = part.positions[vertex + axis];
      low[axis] = Math.min(low[axis], value);
      high[axis] = Math.max(high[axis], value);
    }
    bounds.set(mesh, { low, high });
  }
  const low = [Infinity, Infinity, Infinity], high = [-Infinity, -Infinity, -Infinity];
  for (const placement of scene.placements) {
    const bound = bounds.get(placement.mesh);
    if (!bound || bound.low.some(value => !Number.isFinite(value))) throw new Error("The original world bounds require decoded model geometry.");
    const matrix = placement.world_matrix;
    for (let corner = 0; corner < 8; corner++) for (let axis = 0; axis < 3; axis++) {
      const value = matrix[3][axis] + [0, 1, 2].reduce((sum, row) => sum + matrix[row][axis] * ((corner >> row) & 1 ? bound.high[row] : bound.low[row]), 0);
      low[axis] = Math.min(low[axis], value);
      high[axis] = Math.max(high[axis], value);
    }
  }
  if (low.some(value => !Number.isFinite(value))) throw new Error("The original world bounds are unavailable.");
  return { low, high, center: low.map((value, axis) => (value + high[axis]) / 2) };
}

export function openWorldGeometry(canvas, scene, models, onError = () => {}, materials = null, terrain = null) {
  const actorCount = scene.placements.length, modelCount = models.size;
  const ground = terrain ? terrainModels(terrain) : [];
  const renderModels = new Map(models);
  const placements = [...scene.placements];
  for (const model of ground) {
    renderModels.set(model.key, model.parts);
    placements.push({ mesh: model.key, materials: [], mirrored: false,
      world_matrix: [[1,0,0,0], [0,1,0,0], [0,0,1,0], [0,0,0,1]] });
  }
  const renderScene = { ...scene, placements };
  const bounds = worldBounds(renderScene, renderModels);
  const origin = bounds.center;
  const batches = worldBatches(renderScene, renderModels, origin);
  const radius = Math.max(1000, Math.hypot(...bounds.low.map((value, axis) => bounds.high[axis] - value)) * 0.5);
  const gl = canvas.getContext("webgl2", { alpha: false, antialias: true, powerPreference: "high-performance" });
  if (!gl) throw new Error("The private original-geometry view requires WebGL2.");
  const resources = [];
  let program;
  const disposeGpu = () => {
    for (const [type, object] of resources) {
      if (type === "buffer") gl.deleteBuffer(object);
      else if (type === "texture") gl.deleteTexture(object);
      else gl.deleteVertexArray(object);
    }
    if (program) gl.deleteProgram(program);
  };
  const shader = (type, source) => {
    const object = gl.createShader(type);
    gl.shaderSource(object, source);
    gl.compileShader(object);
    if (!gl.getShaderParameter(object, gl.COMPILE_STATUS)) {
      gl.deleteShader(object);
      throw new Error("The private geometry inspection shader could not compile.");
    }
    return object;
  };
  const compiled = [];
  const draws = [];
  const textures = new Map();
  let neutralTexture;
  try {
    compiled.push(shader(gl.VERTEX_SHADER, `#version 300 es
layout(location=0) in vec3 position;
layout(location=1) in vec3 normal;
layout(location=2) in vec4 vertexColor;
layout(location=3) in mat4 world;
layout(location=7) in vec2 uv;
uniform mat4 camera;
out vec3 surfaceNormal;
out vec4 sourceColor;
out vec2 textureUv;
out vec3 worldPosition;
void main() {
  vec4 placed = world * vec4(position, 1.0);
  gl_Position = camera * vec4(placed.xyz * 0.01, 1.0);
  surfaceNormal = transpose(inverse(mat3(world))) * normal;
  sourceColor = vertexColor;
  textureUv = uv;
  worldPosition = placed.xyz * 0.01;
}`));
    compiled.push(shader(gl.FRAGMENT_SHADER, `#version 300 es
precision highp float;
in vec3 surfaceNormal;
in vec4 sourceColor;
in vec2 textureUv;
in vec3 worldPosition;
uniform sampler2D diffuseMap;
uniform sampler2D normalMap;
uniform bool textured;
uniform bool normalMapped;
out vec4 color;
void main() {
  vec3 n = normalize(surfaceNormal);
  if (normalMapped) {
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
  float light = 0.25 + 0.75 * abs(dot(n, normalize(vec3(-0.3, -0.4, 0.85))));
  vec3 base = textured ? texture(diffuseMap, textureUv).rgb : sourceColor.rgb;
  color = vec4(base * light, 1.0);
}`));
    program = gl.createProgram();
    for (const object of compiled) gl.attachShader(program, object);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error("The private geometry inspection renderer could not link.");
    const upload = image => {
      if (image && Math.max(image.width, image.height) > gl.getParameter(gl.MAX_TEXTURE_SIZE)) throw new Error("An original world texture exceeds this device's graphics limit.");
      const texture = gl.createTexture();
      resources.push(["texture", texture]);
      gl.bindTexture(gl.TEXTURE_2D, texture);
      if (image) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
      else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([255,255,255,255]));
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.REPEAT);
      gl.generateMipmap(gl.TEXTURE_2D);
      return texture;
    };
    neutralTexture = upload(null);
    for (const [path, image] of materials?.textures || []) textures.set(path, upload(image));
    const uploaded = new Map();
    const buffer = (target, data) => {
      const object = gl.createBuffer();
      resources.push(["buffer", object]);
      gl.bindBuffer(target, object);
      gl.bufferData(target, data, gl.STATIC_DRAW);
      return object;
    };
    for (const batch of batches) {
      if (!uploaded.has(batch.mesh)) uploaded.set(batch.mesh, renderModels.get(batch.mesh).map(part => {
        const vao = gl.createVertexArray();
        resources.push(["vertexArray", vao]);
        gl.bindVertexArray(vao);
        for (const [location, values, width] of [[0, part.positions, 3], [1, part.normals, 3], [2, part.colors, 4], [7, part.uv, 2]]) {
          buffer(gl.ARRAY_BUFFER, values);
          gl.enableVertexAttribArray(location);
          gl.vertexAttribPointer(location, width, gl.FLOAT, false, 0, 0);
        }
        buffer(gl.ELEMENT_ARRAY_BUFFER, part.indices);
        return { vao, count: part.indices.length, materialSlot: part.materialSlot };
      }));
      draws.push({ parts: uploaded.get(batch.mesh), materials: batch.materials, instances: buffer(gl.ARRAY_BUFFER, batch.matrices), count: batch.count });
    }
    gl.bindVertexArray(null);
  } catch (error) {
    disposeGpu();
    throw error;
  } finally {
    for (const object of compiled) gl.deleteShader(object);
  }
  const camera = gl.getUniformLocation(program, "camera");
  const textured = gl.getUniformLocation(program, "textured");
  const diffuseMap = gl.getUniformLocation(program, "diffuseMap");
  const normalMap = gl.getUniformLocation(program, "normalMap");
  const normalMapped = gl.getUniformLocation(program, "normalMapped");
  const stats = { models: modelCount, placements: actorCount, batches: batches.length, draws: 0,
    terrain_components: ground.length, terrain_vertices: ground.reduce((sum, model) => sum + model.parts[0].positions.length / 3, 0),
    verified_terrain_seams: terrain?.seams || 0, terrain_collision_installed: false, native_terrain_materials: false,
    native_triangle_topology_verified: false,
    original_diffuse_textures: [...(materials?.diffusePaths || [])].filter(path => textures.has(path)).length,
    original_normal_textures: [...(materials?.normalPaths || [])].filter(path => textures.has(path)).length,
    textured_draws: 0, normal_mapped_draws: 0, unsupported_materials: materials?.unsupported.size || 0,
    unresolved_normal_bindings: materials?.normalIssues.size || 0,
    texture_max_side: materials?.textureSide || 0, decoded_texture_pixels: materials?.decodedPixels || 0,
    native_materials: false, runtime_textures_ready: scene.runtime_textures_ready, playable: false };
  let disposed = false, yaw = -130, pitch = 37, distance = radius * 2.5;
  const render = () => {
    if (disposed || document.hidden) return;
    const rect = canvas.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const budget = renderBudget();
    const scale = Math.min(devicePixelRatio || 1, budget.dpr, Math.sqrt(budget.pixels / (rect.width * rect.height)));
    const width = Math.max(1, Math.round(rect.width * scale)), height = Math.max(1, Math.round(rect.height * scale));
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.enable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);
    gl.clearColor(0.025, 0.04, 0.065, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.useProgram(program);
    gl.activeTexture(gl.TEXTURE0);
    gl.uniform1i(diffuseMap, 0);
    gl.uniform1i(normalMap, 1);
    const radians = Math.PI / 180;
    const direction = [Math.cos(pitch*radians)*Math.cos(yaw*radians), Math.cos(pitch*radians)*Math.sin(yaw*radians), Math.sin(pitch*radians)];
    const view = { position: direction.map(value => value * distance * 0.01), rotation: [-pitch, yaw + 180, 0], horizontal_fov: 75 };
    gl.uniformMatrix4fv(camera, false, cameraMatrix(view, rect.width / rect.height));
    stats.draws = 0;
    stats.textured_draws = 0;
    stats.normal_mapped_draws = 0;
    for (const draw of draws) for (const part of draw.parts) {
      const reference = draw.materials[part.materialSlot];
      const texture = textures.get(materials?.bindings.get(reference));
      const normalTexture = textures.get(materials?.normalBindings.get(reference));
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, texture || neutralTexture);
      gl.uniform1i(textured, texture ? 1 : 0);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, normalTexture || neutralTexture);
      gl.uniform1i(normalMapped, normalTexture ? 1 : 0);
      if (texture) stats.textured_draws++;
      if (normalTexture) stats.normal_mapped_draws++;
      gl.bindVertexArray(part.vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, draw.instances);
      for (let column = 0; column < 4; column++) {
        gl.enableVertexAttribArray(3 + column);
        gl.vertexAttribPointer(3 + column, 4, gl.FLOAT, false, 64, column * 16);
        gl.vertexAttribDivisor(3 + column, 1);
      }
      gl.drawElementsInstanced(gl.TRIANGLES, part.count, gl.UNSIGNED_INT, 0, draw.count);
      stats.draws++;
    }
    gl.bindVertexArray(null);
    if (gl.getError() !== gl.NO_ERROR) throw new Error("The original geometry inspection encountered a graphics error.");
    canvas.dataset.worldPlacements = String(stats.placements);
    canvas.dataset.worldDraws = String(stats.draws);
  };
  const redraw = () => { try { render(); } catch (error) { onError(error); } };
  let drag = null;
  const down = event => { if (drag !== null || event.button !== 0) return; drag = { id: event.pointerId, x: event.clientX, y: event.clientY }; canvas.setPointerCapture(event.pointerId); };
  const move = event => {
    if (event.pointerId !== drag?.id) return;
    yaw -= (event.clientX - drag.x) * 0.3;
    pitch = Math.max(5, Math.min(85, pitch + (event.clientY - drag.y) * 0.3));
    drag.x = event.clientX;
    drag.y = event.clientY;
    redraw();
  };
  const up = event => { if (event.pointerId === drag?.id) drag = null; };
  const wheel = event => { event.preventDefault(); distance = Math.max(radius * 0.25, Math.min(radius * 8, distance * Math.exp(Math.max(-200, Math.min(200, event.deltaY)) * 0.002))); redraw(); };
  const lost = event => { event.preventDefault(); onError(new Error("The private world graphics context was interrupted. Reload the inspection view.")); };
  const observer = new ResizeObserver(redraw);
  observer.observe(canvas);
  canvas.addEventListener("pointerdown", down);
  canvas.addEventListener("pointermove", move);
  canvas.addEventListener("pointerup", up);
  canvas.addEventListener("pointercancel", up);
  canvas.addEventListener("lostpointercapture", up);
  canvas.addEventListener("wheel", wheel, { passive: false });
  canvas.addEventListener("webglcontextlost", lost);
  document.addEventListener("visibilitychange", redraw);
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    if (drag && canvas.hasPointerCapture(drag.id)) canvas.releasePointerCapture(drag.id);
    drag = null;
    observer.disconnect();
    for (const [name, handler] of [["pointerdown", down], ["pointermove", move], ["pointerup", up], ["pointercancel", up], ["lostpointercapture", up], ["wheel", wheel], ["webglcontextlost", lost]]) canvas.removeEventListener(name, handler);
    document.removeEventListener("visibilitychange", redraw);
    disposeGpu();
  };
  try { render(); }
  catch (error) { dispose(); throw error; }
  return { stats, bounds, render, ground: (x, y) => terrain ? terrainHeight(terrain, x, y) : null, dispose };
}
