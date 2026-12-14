// @usage Draft a Slack bot DM in English. Input {"recipient":"Example Bot","text":"Hello"}
const { recipient, text } = desktop.input;
if (typeof recipient !== "string" || !recipient.trim() || typeof text !== "string" || !text.trim())
  throw Error("Provide a recipient and text");
if ([recipient, text].some(value => [...value].length > 256 || /[\x00-\x1f\x7f]/.test(value)))
  throw Error("Use at most 256 printable characters in each field");

const app = desktop.window();
if (app.app.toLowerCase() !== "slack") throw Error("Grant the Slack Desktop window");
const item = { role: "list item", name: `${recipient} (agent), Direct Message` };
const field = { role: "entry", name: `Message to ${recipient}` };
const active = { role: "list", name: `${recipient} (direct message, active)` };
const unique = selector => {
  const { items, more } = app.controls(selector);
  return items.length === 1 && !more;
};
const inDM = () => app.title.includes(`${recipient} (DM)`) && unique(active);

if (!inDM()) {
  app.press("Ctrl+K");
  const search = Object.freeze({ role: "combo box", focused: true });
  desktop.waitFor(() => {
    const f = app.focused();
    return f?.role === search.role && /^(Query|Search\b.*)$/i.test(f.name);
  });
  app.type(recipient, search);
  desktop.waitFor(() => app.read(search) === recipient && unique(item));
  app.click(item);
  desktop.waitFor(inDM, 4000, 40);
}

const prior = app.read(field);
if (prior === text) return { verified: true, changed: false };
if (prior !== "") throw Error("A different draft already exists");
desktop.waitFor(() => app.focused()?.name === field.name);
if (!inDM() || app.read(field) !== "") throw Error("Conversation or draft changed");
app.type(text, field);
return { verified: desktop.waitFor(() => app.read(field) === text), changed: true };
