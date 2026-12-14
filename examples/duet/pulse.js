const app = desktop.window();
const {width, height} = app.capture();
const tap = (x, y) => app.click(Math.round(x * width / 1200), Math.round(y * height / 660));
const pattern = [5, 4, 3, 1, 4, 3, 2, 0, 5, 3, 4, 1];
for (const [step, pitch] of pattern.entries()) {
  tap(170 + step * 85, 180 + pitch * 73);
  desktop.sleep(245);
  if (step === 3) {
    tap(1093, 64);
    desktop.sleep(315);
  }
}
for (const [step, pitch] of [[0, 2], [4, 1], [8, 2], [2, 0], [6, 5], [10, 1]]) {
  tap(170 + step * 85, 180 + pitch * 73);
  desktop.sleep(460);
}
return pattern.length + 6;
