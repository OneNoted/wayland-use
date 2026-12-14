// Compare frames 250 ms apart. Send only the changed region.
const app = desktop.window();
app.capture();
desktop.sleep(250);
const frame = app.capture();
const { changed } = frame;
if (desktop.images && changed) frame.show(changed, 640);
return { changed };
