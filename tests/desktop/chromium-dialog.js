// @usage Exercise the local fixture. Input {"button":"Open chooser"}
const app = desktop.window();
const { button } = desktop.input;
if (typeof button !== "string" || !app.title.includes("Wayland fixture"))
  throw Error("Expected the private test page");
const start = { role: "button", name: button };
desktop.waitFor(() => app.controls(start).items.length === 1);
app.click(start);
desktop.waitFor(() => app.controls({ role: "dialog", contains: "localhost" }).items[0]);
app.press("Esc");
return desktop.waitFor(() => app.title.includes("Closed NotAllowedError"));
