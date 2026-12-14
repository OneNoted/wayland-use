// A fresh form from tests/desktop/fixture.py. Verify each edit in the app.
const app = desktop.window();
const messages: string[] = ["Hello", "Zürich", "🐢"];
for (const [index, message] of messages.entries()) {
  app.fill("Message", message).click("Store");
  desktop.waitFor(() => app.read("Status") === `Stored ${index + 1}`);
}
return { stored: messages.length, last: app.read("Message") };
