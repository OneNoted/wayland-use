// A native Wayland Electron test app. Runs only inside the private desktop.
const { app, BrowserWindow } = require("electron");
const { appendFileSync } = require("node:fs");
const { join } = require("node:path");

if (process.env.XDG_RUNTIME_DIR !== "/run/sandbox") process.exit(2);
app.setPath("userData", "/tmp/electron-demo");
app.whenReady().then(async () => {
  const window = new BrowserWindow({
    width: 720, height: 540, frame: false,
    webPreferences: { contextIsolation: true, sandbox: true }
  });
  window.webContents.on("console-message", event => {
    if (event.message.startsWith("fixture "))
      appendFileSync("/tmp/ElectronFixture.jsonl", event.message.slice(8) + "\n");
  });
  await window.loadFile(join(__dirname, "electron.html"));
});
