"""Checks app-side effects, not just IPC acknowledgements."""
import base64
import json
from pathlib import Path
import shutil
import struct
import subprocess as sp
import time

from desktop import LIB, ROOT, events, hypr, launch, run, runner, state, until, watch, windows
from bystander import check_bystander
from chromium import check_browser
from sealed import check_secrets

def driver_status():
    return sp.check_output(["wayland-use", "doctor"], text=True)


assert "loaded (" in driver_status()
typed = (LIB / "typescript/lib/tsc").exists()
apps = {"Alpha": "gtk", "Beta": "qt", "Examples": "gtk", "Vault": "gtk"}
if typed:
    apps["Typed"] = "gtk"
apps["Hints"] = "gtk"
ids, baseline = launch(apps)
a, b = ids["Alpha"], ids["Beta"]
check_bystander(a)

hints = ids["Hints"]
assert run(hints, """
    const w = desktop.window();
    if (w.controls("Decoy").items.length) throw Error("Searched the popup");
    w.fill("Message", "Renamed").click("Store");
    desktop.waitFor(() => w.title === "Renamed");
    const text = w.read("Message");
    w.fill("Message", "Details").click("Store");
    desktop.waitFor(() => w.title === "Details");
    return text;
""") == "Renamed"
assert run(hints, 'desktop.window().fill("Message", "wrong")', error="Ambiguous AT-SPI")["actions"] == 0
assert events("Hints", "text")[-1][1] == "Details"
print("PASS  named controls survive a popup and title change, duplicate titles stop input")

check_secrets(ids["Vault"], hints, baseline)
assert [row["id"] for row in run(a, "return desktop.windows()")] == [a]
run(a, f'desktop.window("{b}")', error="outside the grant")
run(ids["person"], "desktop.window().press('Enter')", error="focus")
run(a, "desktop.window().click(12, 12)", error="app.capture()")
run(a, 'desktop.window().click("Missing")', error="No matching control")
run(a, "desktop.window().capture();desktop.window().click(-1, 0)", error="integer point")
run(a, "desktop.window().capture().show([0,0,5000,4])", error="Crop")
run(a, "desktop.window().type('👍')", error="keyboard layout")
run(a, "desktop.window().press('Ctrl+Nonsense')", error="Unknown key")
run(a, "desktop.window().press('Escape').press('ArrowDown')")
run(a, 'desktop.window().fill("Message","x".repeat(65537))', error="64 KiB")
for limit in (0, 101, 200):
    run(a, f"desktop.window().controls({{limit:{limit}}})", error="1 to 100")
run(a, "desktop.window().controls({nth:1})", error="instead of nth")
run(a, "desktop.window().controls({contains:''})", error="selector")
run(a, r"desktop.window().controls({contains:'\0'})", error="selector")
run(a, "desktop.window().controls({focused:false})", error="selector")
for step in ["click(1,2,'unknown')", "drag(0,0,1.5,50)", "scroll(10,10,'inside')", "type('bad',null)"]:
    result = run(a, f"const w=desktop.window(); w.capture(); w.{step}", error="")
    assert result.get("error") and result["actions"] == 0, result
assert not events("Alpha", "text")
assert run(a, "return desktop.window().controls({contains:'tOr',role:'button'})") == {
    "items": [{"role": "button", "name": "Store"}], "more": False}
assert run(a, "desktop.window().type('bad','Store')", error="focused editable")["actions"] == 0
run(a, "desktop.window().fill('Message')", error="fill(control, text)")
assert run(a, "return desktop.window().controls('Store').items[0].name") == "Store"
assert run(a, "return desktop.window().controls({limit:1}).more")
assert run(a, "return desktop.window().controls({role:'button',limit:100}).items")[0]["name"] == "Store"

run(a, "const old = desktop.window().capture(); desktop.window().capture(); old.pixel(0,0)", error="expired")
assert run(a, "return desktop.window().screenshot([10,10,40,30], 20)") == {
    "image": 0, "rect": [10, 10, 40, 30], "width": 20, "height": 15}
if typed:
    bad = """const app = desktop.window();
             app.fill('Message', 'must not run').click('Store');
             app.clik('Store');"""
    for mode in ("--ts", "--check"):
        result = run(ids["Typed"], bad, mode, error="clik")
        assert result["actions"] == result["calls"] == 0
    assert not events("Typed", "text") and not events("Typed", "store")
    program = ROOT.parents[1] / "examples/batch.ts"
    reply = json.loads(sp.check_output(runner(ids["Typed"], program)))
    assert reply["result"] == {"stored": 3, "last": "🐢"} and reply["actions"] == 6, reply
    assert [row[2] for row in events("Typed", "store")] == ["Hello", "Zürich", "🐢"]
    print("PASS  invalid programs caused no events, typed batch verified all three edits")

# The same process cannot receive input from two programs at once. Check
# that killing the first writer releases the lock, without an unlock command.
holder = sp.Popen(runner(a), stdin=sp.PIPE, stdout=sp.PIPE, text=True)
holder.stdin.write('desktop.window().fill("Message","leased"); desktop.sleep(8000)')
holder.stdin.close()
until(lambda: events("Alpha", "text") and events("Alpha", "text")[-1][1] == "leased")
run(a, "desktop.window()", error="busy")
assert run(b, "return desktop.window().title") == "Beta"
holder.kill()
holder.wait()
assert run(a, 'return desktop.window().read("Message")') == "leased"

viewer = watch([a, b])
assert run(a, """
    const w=desktop.window();
    w.fill('Message','');
    const before=w.capture();
    w.click(...w.center('Message')).type('Hello42').press('End');
    desktop.waitFor(()=>w.read('Message')==='Hello42');
    w.drag(95,285,320,305).scroll(110,300,'down');
    w.click(...w.center('Store'));
    desktop.waitFor(()=>w.read('Status')==='Stored 1');
    return [w.read('Message'),w.read('Status')];
""", "--trace", "/tmp/input.jsonl") == ["Hello42", "Stored 1"]
assert events("Alpha", "button-press-event")[-1][1:3] == [20, 20]
assert events("Alpha", "button-release-event")[-1][1:3] == [245, 40]
assert events("Alpha", "scroll-event")[-1][1:3] == [35, 35]
trace = Path("/tmp/input.jsonl")
assert trace.stat().st_mode & 0o777 == 0o600
assert not any(item in trace.read_text() for item in ["Message", "Hello42", "End", "Alpha"])
assert [json.loads(e)["n"] for e in trace.read_text().splitlines()] == list(range(1, 8))
assert run(b, """
    const w=desktop.window();
    w.fill("Message","Zürich 🐢");
    for(let i=0;i<5;i++) w.click("Store");
    return desktop.waitFor(()=>w.read({role:"label"})==="Stored 5");
""")
assert [r[2] for r in events("Beta", "store")] == ["Zürich 🐢"] * 5
assert viewer.poll() is None
assert state() == baseline
viewer.terminate()
assert viewer.wait(timeout=2) == 0

# Check the actual MCP response, cropped pixels, and control flow after errors.
server = sp.Popen(["wayland-use", "mcp", "--allow-window", a, "--allow-window", b],
                  stdin=sp.PIPE, stdout=sp.PIPE, text=True)


def request(i, code, **options):
    message = {"jsonrpc": "2.0", "id": i, "method": "tools/call", "params": {
        "name": "run", "arguments": {"code": code, **options},
        "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                  "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
                  "io.modelcontextprotocol/clientCapabilities": {}}}}
    server.stdin.write(json.dumps(message) + "\n")
    server.stdin.flush()


for i, window in enumerate((a, b)):
    request(i, f"""
        const w=desktop.window("{window}"), frame=w.capture();
        const sample=frame.pixel(75,65);
        const region=frame.pixels([75,65,21,17]);
        if (!(region instanceof Uint32Array) || sample!==region[0] || region[356]!==frame.pixel(95,81))
            throw Error("Pixel region mismatch");
        region[0] ^= 0x00ffffff;
        if(frame.pixel(75,65)!==sample) throw Error("Frame must be immutable");
        frame.show([70,55,320,60],160);
        return [sample, w.controls({{role:'button'}}).items.length];
    """, **({"language": "typescript"} if typed and i == 1 else {}))
responses = [json.loads(server.stdout.readline()) for _ in range(2)]
assert {reply["id"] for reply in responses} == {0, 1}
for reply in responses:
    assert not reply["result"]["isError"], reply
    summary, image = reply["result"]["content"]
    assert json.loads(summary["text"])["result"][1] == 1
    png = base64.b64decode(image["data"])
    assert image["mimeType"] == "image/png" and png.startswith(b"\x89PNG")
    assert struct.unpack_from(">II", png, 16) == (160, 30)
server.stdin.close()
assert server.wait(timeout=2) == 0
server = sp.Popen(["wayland-use", "mcp", "--text-only", "--allow-window", a],
                  stdin=sp.PIPE, stdout=sp.PIPE, text=True)
request(10, """
    const w=desktop.window(), frame=w.capture();
    return [desktop.images, w.read("Message"), frame.pixels([1,1,1,1])[0]===frame.pixel(1,1)];
""")
reply = json.loads(server.stdout.readline())["result"]
assert len(reply["content"]) == 1
assert json.loads(reply["content"][0]["text"])["result"] == [False, "Hello42", True], reply
request(11, "desktop.window().screenshot()")
reply = json.loads(server.stdout.readline())["result"]
assert reply["isError"] and len(reply["content"]) == 1 and "Images disabled" in reply["content"][0]["text"]
server.stdin.close()
assert server.wait(timeout=2) == 0
print("PASS  text-only MCP controls and local pixels")
assert state() == baseline
examples = ROOT.parent.parent / "examples"
for example in ("inspect", "pixels", "changes", "form"):
    result = run(ids["Examples"], (examples / (example + ".js")).read_text())
assert result is True and len(events("Examples", "store")) == 100

# Exercise an independently packaged GTK4 app when installed. Match
# same-named controls by role and confirm the dialog's actual output.
if shutil.which("zenity"):
    command = "LANG=C.UTF-8 zenity --entry --title=Field --text=Message > /tmp/field.txt"
    dispatcher = f'hl.dsp.exec_cmd("{command}", {{ workspace = "97 silent", no_initial_focus = true }})'
    sp.run(["hyprctl", "dispatch", dispatcher], check=True)
    field = until(lambda: windows().get("Field"))
    time.sleep(.4)
    run(field, 'desktop.window().read("Message")', error="Ambiguous control")
    assert run(field, """
        const w = desktop.window();
        w.fill({role: "text", name: "Message"}, "Hello, Wayland");
        const value = w.read({role: "text"});
        w.click({name: "OK", role: "button"});
        return value;
    """) == "Hello, Wayland"
    until(lambda: Path("/tmp/field.txt").read_text().strip() == "Hello, Wayland")
    until(lambda: "Field" not in windows())
    run(field, "desktop.window()", error="unavailable")
    print("PASS  Zenity entry, ambiguity, and closed-window refusal")

# Use the binary directly so the launch rule follows the app's PID.
# Launcher scripts can spawn a child outside that rule.
electron = Path("/usr/lib/electron43/electron")
if electron.is_file():
    command = (f"exec {electron} --ozone-platform=wayland --disable-gpu --disable-dev-shm-usage "
               f"--force-renderer-accessibility {ROOT / 'electron.js'} > /tmp/electron.log 2>&1")
    dispatcher = f'hl.dsp.exec_cmd("{command}", {{ workspace = "98 silent", no_initial_focus = true }})'
    sp.run(["hyprctl", "dispatch", dispatcher], check=True)
    target = until(lambda: windows().get("ElectronFixture"), seconds=8)
    time.sleep(.45)
    assert state() == baseline
    assert run(target, """
        const w = desktop.window();
        w.capture();
        const store = w.center("Store");
        w.click(...w.center("Message")).type("Hello42").press("End");
        desktop.waitFor(() => w.read("Message") === "Hello42");
        w.click({name: "Store", role: "button"});
        desktop.sleep(100);
        w.drag(92,269,290,370).scroll(125,318,"down");
        for (let i=0; i<100; ++i) w.click(...store);
        return w.read("Message");
    """) == "Hello42"
    until(lambda: len(events("ElectronFixture", "store")) == 101)
    assert all(value == "Hello42" for _, _, value in events("ElectronFixture", "store"))
    for event, point in [("pointerdown", [92, 269]), ("pointerup", [290, 370]), ("wheel", [125, 318])]:
        assert any(row[1:] == point for row in events("ElectronFixture", event)), event
    print("PASS  Electron 43 capture, controls, text, drag, wheel and 101 clicks")
    # A hidden client must keep painting after a script ends, without a
    # screen capture or viewer to advance its animation.
    run(target, 'desktop.window().click({name:"Animate",role:"button"})')
    until(lambda: events("ElectronFixture", "painted"), seconds=1.5)
    assert events("ElectronFixture", "painted") == [["painted", 6]]
    print("PASS  hidden Electron animation without a viewer or screenshot")
    assert run(target, """
        const w = desktop.window();
        const draft = {name:"Draft", role:"entry"};
        w.click(...w.center(draft));
        desktop.waitFor(() => w.focused()?.name === "Draft");
        if (w.read(draft) !== "") throw Error("Unexpected draft");
        w.type("draft 42",draft);
        return desktop.waitFor(() => w.read(draft) === "draft 42");
    """)
    assert run(target, 'desktop.window().type("wrong", "Message")', error="focused editable")["actions"] == 0
    assert events("ElectronFixture", "draft")[-1] == ["draft", "draft 42"]
    assert run(target, 'return desktop.window().read("Message")') == "Hello42"
    print("PASS  rich-text readback, automatic capture and guarded typing")
    assert run(target, """
        const w = desktop.window();
        const search = { role: "combo box", focused: true };
        w.click(...w.center("Query"));
        desktop.waitFor(() => w.focused()?.name === "Query");
        w.type("Ada", search);
        desktop.waitFor(() => w.focused()?.name === "Search Ada");
        w.type("42", search);
        return desktop.waitFor(() => w.read(search) === "Ada42");
    """)
    assert events("ElectronFixture", "search")[-1] == ["search", "Ada42"]
    print("PASS  guarded typing after a focused search field changes its label")

check_browser(baseline)
assert state() == baseline
print("PASS  desktop, leases, focus, GTK + Qt events, viewer, MCP images", flush=True)


# The foreground gesture must win while the mouse button is down.
holding = sp.Popen(["testkbd", "--hold"], stdin=sp.PIPE, stdout=sp.PIPE)
try:
    assert holding.stdout.read(1) == b"1"
    result = run(a, "desktop.window().click('Store')", error="gesture")
    assert result["actions"] == 0
finally:
    holding.communicate(b"0", timeout=2)
assert len(events("Alpha", "store")) == 1
assert run(a, 'return desktop.window().read("Status")') == "Stored 1"

# The user can take over a window with a program running. The next agent
# keystroke must be refused, and the foreground keyboard must work at once.
worker = sp.Popen(runner(a), stdin=sp.PIPE, stdout=sp.PIPE, text=True)
worker.stdin.write("""
    const app = desktop.window();
    app.fill("Message", "");
    app.capture();
    app.click(...app.center("Message")).type("ok");
    desktop.sleep(750);
    app.type("unexpected");
""")
worker.stdin.close()
until(lambda: events("Alpha", "text")[-1][1] == "ok")
sp.run(["hyprctl", "dispatch", "hl.dsp.focus({ workspace = 91 })"], check=True, stdout=sp.DEVNULL)
until(lambda: hypr("activewindow").get("title") == "Alpha")
sp.run(["testkbd", "person"], check=True)
result = json.loads(worker.stdout.readline())
assert worker.wait(timeout=2) == 1 and "focus" in result["error"], result
assert result["actions"] == 3 and events("Alpha", "text")[-1][1] == "okperson"
print("PASS  held mouse button and user takeover during active program")

with sp.Popen(runner(a, "--allow-window", ids["Examples"]), stdin=sp.PIPE, text=True) as other:
    other.stdin.write(f"""
        let refused = false;
        try {{ desktop.window("{a}"); }} catch (e) {{ refused = String(e).includes("focus"); }}
        if (!refused) throw Error("Expected user focus");
        desktop.window("{ids['Examples']}").fill("Message", "working");
        desktop.sleep(5000);
    """)
    other.stdin.close()
    until(lambda: events("Examples", "text")[-1][1] == "working")
    dispatch = f"hl.dsp.focus({{ workspace = {baseline[1]} }})"
    sp.run(["hyprctl", "dispatch", dispatch], check=True, stdout=sp.DEVNULL)
    until(lambda: hypr("activewindow").get("address") == baseline[0])
    assert run(a, "return desktop.window().read('Message')") == "okperson"
    assert other.poll() is None
    other.terminate()
print("PASS  a refused open leaves no lease while the program works elsewhere")

# Unload during a burst, then exercise the newly loaded copy. A stale
# callback from the previous module must never run after dlclose.
plugin = LIB / "wayland-use-hyprland.so"
trace = Path("/tmp/reload.jsonl")
pending = sp.Popen(runner(b, "--trace", trace), stdin=sp.PIPE, stdout=sp.PIPE, text=True)
pending.stdin.write("const w=desktop.window(); w.press('End'); desktop.sleep(1000); w.type('late');")
pending.stdin.close()
until(lambda: trace.is_file() and trace.stat().st_size)
sp.run(["hyprctl", "plugin", "unload", plugin], check=True, stdout=sp.DEVNULL)
assert "plugin not loaded" in driver_status()
time.sleep(.07)
sp.run(["hyprctl", "plugin", "load", plugin], check=True, stdout=sp.DEVNULL)
result = json.loads(pending.stdout.readline())
assert pending.wait(timeout=2) == 1 and "interrupted" in result["error"] and result["actions"] == 1, result
assert len(trace.read_text().splitlines()) == 1
assert run(b, "return desktop.window().read('Message')") == "Zürich 🐢"
print("PASS  plugin reload closes old channels without replaying input")
