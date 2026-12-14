const app = desktop.window();
const {width, height} = app.capture();
const x = v => Math.round(v * width / 1200);
const y = v => Math.round(v * height / 660);
const knobs = [23, 62, 38];

function adjust(channel, percent) {
  const pos = n => x(56 + 374 * channel + n * 3.12);
  app.drag(pos(knobs[channel]), y(593), pos(percent), y(593));
  knobs[channel] = percent;
  desktop.sleep(470);
}
function palette(n) {
  app.click(x(1040 + n * 46), y(65));
  desktop.sleep(410);
}

adjust(0, 72);
adjust(2, 80);
adjust(1, 15);
palette(1);
adjust(0, 33);
adjust(1, 78);
adjust(2, 18);
palette(2);
adjust(1, 46);
adjust(0, 85);
adjust(2, 94);
palette(0);
adjust(0, 43);
adjust(2, 52);
adjust(1, 81);
return knobs;
