// The form in tests/desktop/fixture.py starts with an empty counter.
const app = desktop.window();
app.fill("Message", app.title);
app.capture();
const store = app.center("Store");
for (let i = 0; i < 100; ++i) app.click(...store);
return desktop.waitFor(() => app.read({ role: "label" }) === "Stored 100");
