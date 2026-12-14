PREFIX ?= $(HOME)/.local
CARGO_TARGET_DIR ?= target
export CARGO_TARGET_DIR
PROFILE ?= release
BIN := $(CARGO_TARGET_DIR)/$(if $(filter dev,$(PROFILE)),debug,$(PROFILE))
RUN := cargo build --profile $(PROFILE) --locked
LINT := --locked --workspace --all-targets --all-features

.PHONY: all core plugin typescript install check test desktop-test measure duet package dist release-test clean

all:
	$(RUN) --bins --features viewer
	install -Dm755 -t build $(BIN)/wayland-use $(BIN)/wayland-use-watch

core:
	$(RUN) --bin wayland-use
	install -Dm755 $(BIN)/wayland-use build/wayland-use

plugin:
	$(RUN) -p wayland-use-hyprland
	tools/plugin $(BIN)/libwayland_use_hyprland.a build/wayland-use-hyprland.so

typescript: build/typescript/lib/tsc
build/typescript/lib/tsc: tools/typescript
	tools/typescript build/typescript build/downloads

install:
	./install --prefix "$(PREFIX)" $(INSTALL_FLAGS)

check:
	cargo fmt --all --check
	cargo clippy $(LINT) -- -D warnings

test: all
	cargo test --locked --workspace --all-features
	python3 -m unittest discover -s tests

desktop-test measure duet: all plugin
	$(RUN) -p testkbd
	install -m755 -t build $(BIN)/testkbd $(BIN)/meter
	tests/desktop/run $(if $(filter desktop-test,$@),integration,$@)

package:
	tools/dist source

dist:
	tools/dist all

release-test: dist
	tests/release

clean:
	cargo clean
	rm -rf build
