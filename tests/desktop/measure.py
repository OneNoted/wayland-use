"""Repeat a six-agent workload and count what each app actually received."""
import json
import os
from pathlib import Path
import socket
import statistics
import subprocess as sp
import time

from desktop import events, launch, runner, state, watch

apps = {"Ada": "gtk", "Lin": "qt", "Kit": "gtk", "Ren": "qt", "Max": "gtk", "Ivy": "qt"}
ids, baseline = launch(apps)
session = Path(os.environ["XDG_RUNTIME_DIR"]) / "hypr" / os.environ["HYPRLAND_INSTANCE_SIGNATURE"]
activity = socket.socket(socket.AF_UNIX)
activity.connect(str(session / ".socket2.sock"))
activity.setblocking(False)
pending = bytearray()
clock = os.sysconf("SC_CLK_TCK")
hyprland = next(p.parent for p in Path("/proc").glob("[0-9]*/comm") if p.read_text().strip() == "Hyprland")


def ticks(proc):
    stat = (proc / "stat").read_text().split(") ", 1)[1].split()
    return int(stat[11]) + int(stat[12])


def resident(proc):
    status = (proc / "status").read_text()
    return int(status.split("VmRSS:")[1].split()[0])


def foreground(when):
    observed = state()
    assert observed == baseline, (when, baseline, observed)
    while True:
        try:
            data = activity.recv(65536)
        except BlockingIOError:
            break
        assert data, "Hyprland event stream closed"
        pending.extend(data)
    lines = pending.split(b"\n")
    pending[:] = lines.pop()
    for line in lines:
        event, _, value = line.decode(errors="replace").partition(">>")
        if event == "activewindowv2":
            assert value.removeprefix("0x") == baseline[0].removeprefix("0x"), (when, baseline, value)
        if event == "workspacev2":
            assert value.split(",")[0] == str(baseline[1]), (when, baseline, value)


def batch(index, viewer):
    commands = []
    for name in apps:
        value = f"{name}-{index}"
        # Get the button's center by name once. Every subsequent click is
        # still validated against the original window and frame geometry.
        expected = 100 * (index + 1)
        script = f"""
            const w=desktop.window();
            w.capture();
            const p=w.center("Store");
            w.fill("Message","{value}");
            for(let i=0;i<100;i++) w.click(...p);
            return desktop.waitFor(()=>w.read({{role:"label"}})==="Stored {expected}");
        """
        commands.append((runner(ids[name], "--name", name), script))
    foreground(f"before batch {index}")
    start_ticks = ticks(hyprland)
    start = time.perf_counter()
    jobs = []
    for args, script in commands:
        p = sp.Popen(["meter", *args], stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE, text=True)
        p.stdin.write(script)
        p.stdin.close()
        p.stdin = None
        jobs.append(p)

    reports = []
    for job in jobs:
        output, stats = job.communicate(timeout=10)
        assert not job.returncode, (job.returncode, output, stats)
        cpu_us, rss = map(int, stats.splitlines()[-1].split())
        reply = json.loads(output)
        assert reply["actions"] == 101 and reply["result"] is True, reply
        if not index and not reports:
            Path("/out/batch.json").write_text(output)
        reports.append({"cpu_ms": cpu_us / 1000, "peak_rss_kib": rss, "reply_bytes": len(output)})
    wall = (time.perf_counter() - start) * 1000
    hypr_cpu = (ticks(hyprland) - start_ticks) * 1000 / clock
    foreground(f"after batch {index}")
    for name in apps:
        received = events(name, "store")
        assert len(received) == expected, (name, len(received), expected)
        assert {r[2] for r in received[-100:]} == {f"{name}-{index}"}, name
    return {"wall_ms": round(wall, 2), "hyprland_cpu_ms": hypr_cpu,
            "viewer": viewer is not None, "processes": reports}


# A virtual seat types in the foreground app during the hidden-window batches.
typing = "thepersonkeepsworking" * 4
keyboard = sp.Popen(["testkbd", typing])
runs = []
viewer = None
for i in range(10):
    if i == 3:
        viewer = watch([ids[name] for name in apps])
        watcher = Path(f"/proc/{viewer.pid}")
        start = ticks(watcher)
    if i == 8:
        # Include the viewer's final animation and release of captured pixels.
        time.sleep(2.9)
        after = ticks(watcher)
        report = {"active_cpu_ms": (after - start) * 1000 / clock, "idle_rss_kib": resident(watcher)}
        time.sleep(1)
        report["idle_cpu_ticks_1s"] = ticks(watcher) - after
        viewer.terminate()
        assert viewer.wait(timeout=2) == 0
        viewer = None
    runs.append(batch(i, viewer))

assert keyboard.wait(timeout=6) == 0
assert events("person", "text")[-1][1] == typing
assert not events("person", "store")
foreground("after typing")
activity.close()


def summary(with_viewer):
    trials = [r for r in runs if r["viewer"] == with_viewer]
    jobs = [job for trial in trials for job in trial["processes"]]
    return {"wall_ms": statistics.median(r["wall_ms"] for r in trials),
            "runner_cpu_ms": statistics.median(r["cpu_ms"] for r in jobs),
            "max_runner_rss_kib": max(r["peak_rss_kib"] for r in jobs),
            "max_reply_bytes": max(r["reply_bytes"] for r in jobs),
            "hyprland_cpu_ms": statistics.median(r["hyprland_cpu_ms"] for r in trials)}


result = {"off": summary(False), "on": summary(True), "viewer": report,
          "verified_clicks": len(runs) * len(apps) * 100, "foreground_characters": len(typing)}
print(json.dumps(result, indent=2))
Path("/out/measurements.json").write_text(json.dumps({"summary": result, "runs": runs}, indent=2) + "\n")
