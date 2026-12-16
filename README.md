# Wayland Use

Finally give your agent access to use your Hyprland/Wayland desktop computer at blazingly fast speeds with unlimited parallelism without them stealing your cursor and interrupting your work. 

An agent can edit a spreadsheet on another workspace while you type in
Neovim. Wayland Use runs JavaScript or TypeScript in your existing Wayland
session, so your apps stay signed in.

![Wayland Use showing ten background windows with a separate cursor in each](docs/ten.webp)

[Ten windows, paced for viewing](https://raw.githubusercontent.com/OneNoted/wayland-use/main/docs/demo.mp4) · [Neovim in real time](https://raw.githubusercontent.com/OneNoted/wayland-use/main/docs/neovim.mp4) · [Xournal++ and Mousepad in real time](https://raw.githubusercontent.com/OneNoted/wayland-use/main/docs/peaks.mp4)

## Install

Download and extract the [Linux x86_64 release](https://github.com/OneNoted/wayland-use/releases/latest).
Choose glibc 2.28+ for Omarchy or musl for Alpine.

The installer builds the plugin against your Hyprland headers. You need
Hyprland 0.57.1+ and the [build dependencies](docs/testing.md#install).
Run the installer in the extracted directory. Add `--typescript` for TypeScript.

```sh
./install --plugin
export PATH="$HOME/.local/bin:$PATH"
```

**The experimental plugin runs inside Hyprland. A crash can end your session.**
Load it for this session and rebuild it after Hyprland updates.

```sh
hyprctl plugin load "$HOME/.local/lib/wayland-use/wayland-use-hyprland.so"
wayland-use doctor
wayland-use windows
```

## Give an agent a window

Leave the app in the background. Replace `ID` with its window ID.
This lists up to eight controls in an app that supports AT-SPI.

```sh
echo 'return desktop.window().controls({limit: 8}).items' | wayland-use run --allow-window ID
```

For an [MCP client](docs/scripting.md), start the server with the same window ID.

```sh
wayland-use mcp --allow-window ID --name Ada
```

The server has one tool, `run`. An agent can [fill a form, click 100 times
and check the result](examples/form.js) in one call. Add `--text-only` to
keep screenshots on your machine.

## Watch agents work

Start the viewer before running a script. Agent cursors appear in the
previews. Your desktop pointer stays under your control.

```sh
wayland-use watch --allow-window ID --allow-window SECOND_ID
```

One server can run ten scripts at once. Give each a separate app process.
If you focus an app, Wayland Use stops sending it input. An app can still
change the clipboard or open a dialog that takes focus.

[Scripts and examples](docs/scripting.md) · [API](src/wayland-use.d.ts) · [Build and test](docs/testing.md) · [MIT license](LICENSE)
