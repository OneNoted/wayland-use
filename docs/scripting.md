# Connect an agent

Use any agent that can run a shell command or start a stdio MCP server.
Run `wayland-use windows` and replace `ID` with a background window’s ID.
For clients that read `mcpServers`, use this configuration.

```json
{
  "mcpServers": {
    "wayland-use": {
      "command": "wayland-use",
      "args": ["mcp", "--allow-window", "ID", "--text-only"]
    }
  }
}
```

Call the `run` tool with `{"code":"return desktop.window().controls({limit:8})"}`.
For multiple grants, use `desktop.windows()` and `desktop.window(id)`.
Start a separate server for each agent that needs different grants.

The server supports [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
and clients that use `initialize` from 2024-11-05 through 2025-11-25.

## Write a script

`wayland-use api` and `return desktop.help()` print the same [types](../src/wayland-use.d.ts).
JavaScript runs in QuickJS-NG without Node or Bun. For TypeScript, install
curl and bubblewrap and run `./install --typescript`. Use
`wayland-use check examples/batch.ts` to check a file offline.

Batch independent actions in one script. When the next step needs a result,
[wait for that result](../examples/form.js) with `desktop.waitFor(() => app.read("Status") === "Saved")`.
The check runs immediately and can repeat, so keep actions outside it.
Reserve `sleep` for deliberate pacing, such as a game that drops rapid keys.

## Save a task

```sh
wayland-use mcp --allow-window ID --script examples/slack-draft.js
```

```json
{"script":"slack-draft","input":{"recipient":"Example Bot","text":"Hello"}}
```

The [Slack example](../examples/slack-draft.js) checks the active conversation
and leaves an unsent draft. It preserves conflicting drafts. Labels depend on
the English desktop app.

The server reads each `--script` once at startup. The filename stem names
the script. Its first `// @usage` line appears in the tool schema. Inline
code remains available. Pass a JSON object as `desktop.input` with `--input -`
and a script file, or use MCP's `input`. Hosts may retain calls and replies.

## Controls and pixels

Use one mapped window and one AT-SPI top level per process. Start with a
unique name. If names repeat, use the role from `app.controls()` or a
zero-based `nth`. Roles vary by app. Use `contains` for a case-insensitive
match. `controls()` returns up to 40 matches by default. Set `limit` from
1 to 100. A lookup visits at most 1,024 nodes and skips password controls.

```js
const app = desktop.window();
app.fill("Message", "Hello");
return app.read("Message");
```

`fill` replaces up to 64 KiB of text and checks the result. Use `type` for
up to 256 printable keys on the current layout and `press` for chords or
named keys. In Vim, `app.press("Escape").type("gg")` jumps to the first line.

`app.type("Hello", "Message")` requires focus on that editable field. Some
background apps report no focus. A competing writer gets a busy error.
Check what the app received after an error or cancellation.

[Capture](../examples/pixels.js) keeps the latest frame per window. Call
`capture()` or `screenshot()` in the same script before a coordinate click,
straight drag or scroll. Use full-size coordinates even if the PNG is scaled.
For a 1:1 view of a small window, pass its width to `show`.

```js
const frame = desktop.window().capture();
if (desktop.images) frame.show(null, frame.width);
return [frame.width, frame.height];
```

With `--text-only`, read labels, sample pixels or compare frames locally.
Otherwise [attach a crop](../examples/changes.js) to keep replies small.
The CLI writes private files under `--images DIR` or
the session directory. `watch --record clip.mp4` records every granted
window throughout the clip. Traces omit keys and text. Treat output as private.

## Secrets

```sh
wayland-use secret --keys "$HOME/.wayland-use-keys" --app APP --field Password demo.wu
wayland-use mcp --allow-window ID --secret demo.wu --keys "$HOME/.wayland-use-keys"
```

Enter the value at the hidden prompt. Use the exact app class and accessible
password field name. `desktop.window().fillSecret("demo")` fills that field
without returning the value. Grant one window. Capture and recording are
disabled while that program holds it.

Store the files separately. The key file holds a fresh 256-bit key and a
random mask for the padded XChaCha20-Poly1305 ciphertext. Either file alone
is insufficient. Losing either file loses the value.

Trust the script, desktop and receiving app. The app gets plaintext. Its
class and field name cannot verify a website. Anyone with both files can
recover the value. A browser dialog can still require an authenticator touch.

## Limits

| Per program | Default |
| --- | ---: |
| Time | 30 s |
| Host calls | 4,096 |
| JavaScript heap | 32 MiB |
| Code | 256 KiB |
| Input and result | 64 KiB each |
| PNGs | 8 totaling 4 MiB |

A server runs up to ten programs at once. Set `--timeout-ms` and `--max-calls`
when starting the runner or server.
