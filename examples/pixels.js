// Example of local image analysis. Return the brightest pixel in a patch.
const app = desktop.window();
const frame = app.capture();
const width = Math.min(frame.width, 320), height = Math.min(frame.height, 180);
const patch = frame.pixels([0, 0, width, height]);
let best = -1, index = 0;
for (let i = 0; i < patch.length; ++i) {
  const p = patch[i];
  const brightness = 3 * (p >> 16) + 6 * ((p >> 8) & 255) + (p & 255);
  if (brightness > best) {
    best = brightness;
    index = i;
  }
}
return { x: index % width, y: Math.floor(index / width), rgb: patch[index] };
