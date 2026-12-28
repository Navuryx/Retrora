const basis = (x, y, z) => [0.282095, 0.488603 * y, 0.488603 * z, 0.488603 * x, 1.092548 * x * y, 1.092548 * y * z, 0.315392 * (3 * z * z - 1), 1.092548 * x * z, 0.546274 * (x * x - y * y)];

export function readRadiance(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length < 32 || bytes.length > 8 * 1024 * 1024) throw new Error("The original sky texture has invalid data.");
  let offset = 0;
  const line = () => {
    const start = offset;
    while (offset < bytes.length && bytes[offset] !== 10 && offset - start < 1024) offset++;
    if (offset >= bytes.length || bytes[offset] !== 10) throw new Error("The sky texture header is incomplete.");
    return new TextDecoder().decode(bytes.subarray(start, offset++)).replace(/\r$/, "");
  };
  if (line() !== "#?RADIANCE") throw new Error("The original sky texture is not Radiance data.");
  let format = false, header = "";
  do {
    header = line();
    if (header === "FORMAT=32-bit_rle_rgbe") format = true;
    if (offset > 4096) throw new Error("The sky texture header exceeds its limit.");
  } while (header);
  const dimensions = /^-Y ([0-9]+) \+X ([0-9]+)$/.exec(line());
  const height = Number(dimensions?.[1]), width = Number(dimensions?.[2]);
  if (!format || !Number.isSafeInteger(width) || !Number.isSafeInteger(height) || width < 8 || width > 2048 || height < 1 || height > 1024 || width * height > 1048576) throw new Error("The sky texture dimensions are invalid.");
  const pixels = new Float32Array(width * height * 4), scan = new Uint8Array(width * 4);
  for (let row = 0; row < height; row++) {
    if (offset + 4 > bytes.length || bytes[offset++] !== 2 || bytes[offset++] !== 2 || (bytes[offset++] << 8 | bytes[offset++]) !== width) throw new Error("The sky texture scanline is invalid.");
    for (let channel = 0; channel < 4; channel++) {
      let column = 0;
      while (column < width) {
        if (offset >= bytes.length) throw new Error("The sky texture is truncated.");
        const packet = bytes[offset++], count = packet > 128 ? packet - 128 : packet;
        if (!count || column + count > width || offset + (packet > 128 ? 1 : count) > bytes.length) throw new Error("The sky texture run is invalid.");
        if (packet > 128) scan.fill(bytes[offset++], channel * width + column, channel * width + column + count);
        else { scan.set(bytes.subarray(offset, offset + count), channel * width + column); offset += count; }
        column += count;
      }
    }
    for (let column = 0; column < width; column++) {
      const exponent = scan[width * 3 + column], scale = exponent ? 2 ** (exponent - 136) : 0;
      const index = (row * width + column) * 4;
      for (let channel = 0; channel < 3; channel++) {
        const value = scan[channel * width + column] * scale;
        if (!Number.isFinite(value) || value > 65504) throw new Error("The sky texture radiance exceeds its supported range.");
        pixels[index + channel] = value;
      }
      pixels[index + 3] = 1;
    }
  }
  if (offset !== bytes.length) throw new Error("The sky texture has unexpected trailing data.");
  return { width, height, pixels };
}

export function skyIrradiance(image, degrees = 0) {
  if (!image || !Number.isSafeInteger(image.width) || !Number.isSafeInteger(image.height) || image.width < 1 || image.height < 1 || image.width * image.height > 1048576 || !(image.pixels instanceof Float32Array) || image.pixels.length !== image.width * image.height * 4 || image.pixels.some(value => !Number.isFinite(value) || value < 0) || !Number.isFinite(degrees)) throw new Error("The original sky environment is invalid.");
  const values = new Float64Array(27), rotation = degrees * Math.PI / 180;
  for (let y = 0; y < image.height; y++) {
    const theta = (y + 0.5) / image.height * Math.PI;
    const weight = Math.sin(theta) * Math.PI / image.height * 2 * Math.PI / image.width;
    for (let x = 0; x < image.width; x++) {
      const phi = ((x + 0.5) / image.width - 0.5) * 2 * Math.PI + rotation;
      const terms = basis(Math.sin(theta) * Math.cos(phi), Math.sin(theta) * Math.sin(phi), Math.cos(theta));
      for (let term = 0; term < 9; term++) {
        const convolution = term === 0 ? 1 : term < 4 ? 2 / 3 : 1 / 4;
        for (let channel = 0; channel < 3; channel++) values[term * 3 + channel] += image.pixels[(y * image.width + x) * 4 + channel] * terms[term] * weight * convolution;
      }
    }
  }
  return new Float32Array(values);
}

export function evaluateSky(coefficients, direction) {
  if (!(coefficients instanceof Float32Array) || coefficients.length !== 27 || coefficients.some(value => !Number.isFinite(value)) || !Array.isArray(direction) || direction.length !== 3 || direction.some(value => !Number.isFinite(value)) || Math.hypot(...direction) < 0.000001) throw new Error("The sky lighting sample is invalid.");
  const length = Math.hypot(...direction), terms = basis(...direction.map(value => value / length));
  return [0, 1, 2].map(channel => Math.max(0, terms.reduce((sum, value, index) => sum + value * coefficients[index * 3 + channel], 0)));
}
