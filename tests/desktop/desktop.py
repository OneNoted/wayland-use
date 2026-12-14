"""Helpers for tests/desktop/isolated. No live session entry point."""
import json
import os
from pathlib import Path
import subprocess as sp
import time

if (os.environ.get("XDG_RUNTIME_DIR"), os.environ.get("WAYLAND_DISPLAY")) != ("/run/sandbox", "wayland-1"):
    raise RuntimeError("Run under tests/desktop/isolated only")

ROOT = Path(__file__).parent
LIB = Path(os.environ["TEST_LIB"])


def hypr(command):
    return json.loads(sp.check_output(["hyprctl", "-j", command]))


def until(test, seconds=4):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if result := test():
            return result
        time.sleep(0.01)
    raise AssertionError(f"Condition timed out after {seconds}s")


def state():
    return (hypr("activewindow").get("address"), hypr("activeworkspace")["id"], hypr("cursorpos"))


def windows():
    return {entry["title"]: entry["id"] for entry in json.loads(sp.check_output(["wayland-use", "windows"]))}


def launch(apps, script="fixture.py"):
    person = sp.Popen(["python3", "-X", "faulthandler", str(ROOT / "fixture.py"), "gtk", "person"])
    until(lambda: hypr("activewindow").get("pid") == person.pid)
    baseline = state()
    for i, (name, toolkit) in enumerate(apps.items(), 91):
        command = f"/usr/bin/python3 {ROOT / script} {toolkit} {name}"
        dispatcher = f'hl.dsp.exec_cmd("{command}", {{ workspace = "{i} silent", no_initial_focus = true }})'
        sp.run(["hyprctl", "dispatch", dispatcher], check=True, stdout=sp.DEVNULL)
    until(lambda: apps.keys() <= windows().keys())
    time.sleep(0.45)  # settle the app startup animations before measuring
    observed = state()
    assert observed == baseline, ("after launch", baseline, observed)
    return windows(), baseline


def events(name, event):
    data = Path(f"/tmp/{name}.jsonl").read_text()
    return [row for line in data.splitlines(keepends=True)
            if line.endswith("\n") and (row := json.loads(line))[0] == event]


def runner(window, *args):
    return ["wayland-use", "run", "--allow-window", window, *args]


def run(window, script, *args, error=None):
    command = sp.run(runner(window, *args), input=script, capture_output=True, text=True)
    assert command.stdout, (command.returncode, command.stderr)
    value = json.loads(command.stdout)
    if error is None:
        assert command.returncode == 0 and "error" not in value, value
        return value.get("result")
    assert command.returncode == 1 and error in value.get("error", ""), value
    return value


def watch(ids, *args):
    command = ["wayland-use", "watch"]
    for window in ids:
        command += ["--allow-window", window]
    process = sp.Popen([*command, *args], stderr=sp.PIPE, text=True)
    status = process.stderr.readline()
    assert "ready" in status, status
    assert Path(f"/proc/{process.pid}/exe").samefile(LIB / "wayland-use-watch")
    return process
