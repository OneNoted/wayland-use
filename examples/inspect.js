// Look for controls locally. Return a short list and no pixels.
const app = desktop.window();
const { items, more } = app.controls({ limit: 12 });
return { app: app.app, controls: items, more };
