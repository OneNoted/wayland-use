# Build and test

## Install

The plugin needs Linux x86_64, Hyprland 0.57.1+ with matching headers,
Bash, a C++23 compiler, binutils, pkg-config and development files for
Wayland and xkbcommon. Rebuild the plugin after updating Hyprland.

The [binary release](https://github.com/OneNoted/wayland-use/releases/latest)
includes the runner, viewer and Rust library. To build them from source,
install Rust 1.100.1, a C compiler for QuickJS-NG and Cairo development files
for the viewer.

```sh
./install --plugin
```

Add `--typescript` to install the optional compiler. It needs curl,
bubblewrap and unprivileged user namespaces. Use `./install --core` for
just the runner and MCP server.

If bubblewrap reports `Failed RTM_NEWADDR` on Ubuntu 24.04, check the
[AppArmor rules for user namespaces](https://documentation.ubuntu.com/release-notes/24.04/#unprivileged-user-namespace-restrictions).
The CI runner uses the `bwrap-userns-restrict` profile from Ubuntu's
`apparmor-profiles` package. The installer leaves system policy alone.

Install the AT-SPI bus for controls, libevdev for key names, Cairo for
the viewer and FFmpeg with libx264 for recording. To record 15 seconds,
run `wayland-use watch --allow-window ID --record clip.mp4 --seconds 15`.

Follow the [loading instructions](../README.md#install) and check the
installed components with `wayland-use doctor`. To unload the plugin, run

```sh
hyprctl plugin unload "$HOME/.local/lib/wayland-use/wayland-use-hyprland.so"
```

## Local checks

```sh
make PROFILE=dev check typescript test
```

This runs formatting, Clippy, Rust tests and Python tests without a display.
Omit `typescript` to skip downloading the optional compiler.

## Isolated desktop

The [desktop tests](../tests/desktop) run a separate Hyprland under labwc.
Bubblewrap isolates the home directory, display, input devices, network and
session bus. The tests use a render node and never load the plugin into your session.

The Omarchy fixture needs bubblewrap, D-Bus, jq, xkbcli, Python, PyGObject,
GTK 3, Pycairo and PyQt6. On Arch the tests can unpack labwc with pacman,
curl and bsdtar. Install Zenity, Electron 43 and Chromium to include those
checks. The duet demo also uses grim.

```sh
make desktop-test
make measure
make duet
# Exercise installed files after building the test helpers
TEST_PREFIX="$HOME/.local" tests/desktop/run integration
```

`measure` runs ten batches, five with the viewer open. In each batch six
workers each capture a window, edit one field, click 100 times and read the
receipt. The test verifies all 6,000 clicks, 84 foreground characters and
the focus and workspace event stream.

On eight isolated Hyprland 0.57.2 desktops, a batch took 42.8 ms and a
worker used 3.43 ms of CPU. Peak worker RSS was 5.68 MiB. These are
medians across desktops for a local release build. The longest reply
was 42 bytes. See `build/demo/measurements.json` for your run.

`duet` records two instruments and builds the soundtrack from their event
logs. The [ten-window demo](../README.md) uses the same instruments.
The ten scripts pause between actions so you can follow them. A virtual
keyboard types in Neovim. The shorter clips of Neovim, Xournal++ and
Mousepad run at normal speed. Recording with `watch` captures no audio.

## Release

`make package` creates the source archive. `make dist` adds glibc 2.28+
and musl binaries. Install Zig, cargo-zigbuild, GNU binutils and the
following tools on a Linux x86_64 build host.

```sh
rustup component add rust-docs
rustup target add x86_64-unknown-linux-gnu x86_64-unknown-linux-musl
cargo install cargo-about --locked --features cli --version 0.9.3
make release-test
(cd build/dist && sha256sum -c SHA256SUMS)
```

Each binary archive includes the Rust static library and [source](../hyprland)
for the local bridge. `make release-test` builds the archives and checks the
runner and installer in rootless Podman on Debian, Ubuntu, Fedora and Alpine.
Use the isolated desktop tests for the viewer and bridge.
