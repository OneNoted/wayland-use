import json
from pathlib import Path
import subprocess as sp

from desktop import events, run, runner, state, until, watch


def check_secrets(target, popup, baseline):
    app = run(target, "return desktop.window().app")
    value = "test-only-🐢"

    def seal(alias, field, application=app):
        result = sp.run(["wayland-use", "secret", "--keys", "keys", "--app", application,
                         "--field", field, f"{alias}.wu"], input=value, text=True, capture_output=True)
        assert not result.returncode and not result.stdout and not result.stderr, result.stderr
        return ["--secret", f"{alias}.wu", "--keys", "keys"]

    options = seal("demo", "Private")
    multiple = seal("popup", "Private", run(popup, "return desktop.window().app"))
    assert not run(popup, 'desktop.window().fillSecret("popup")', *multiple, error="one AT-SPI")["actions"]
    bad = seal("wrong", "Private", "not-the-app")
    plain = seal("ordinary", "Message")
    run(target, 'desktop.window().fillSecret("wrong")', *bad, error="another app")
    run(target, 'desktop.window().fillSecret("ordinary")', *plain, error="No matching control")
    run(target, 'desktop.window().fillSecret("demo")', error="outside the grant")
    run(target, 'desktop.window().read("Private")', *options, error="No matching control")
    run(target, 'desktop.window().screenshot()', *options, error="Capture is disabled")
    assert not events("Vault", "text") and not events("Vault", "sealed")
    result = run(target, """
        const w = desktop.window();
        w.fillSecret("demo");
        return w.controls().items;
    """, *options, "--trace", "private.jsonl")
    assert all(c["name"] != "Private" for c in result)
    until(lambda: events("Vault", "sealed") and events("Vault", "sealed")[-1][1])
    trace = Path("private.jsonl").read_text()
    assert json.loads(trace)["op"] == "secret"
    assert not any(v in trace for v in (value, "demo", "Private"))
    with sp.Popen(["wayland-use", "mcp", "--allow-window", target, *options],
                  stdin=sp.PIPE, stdout=sp.PIPE, text=True) as server:
        def request(method, **params):
            print(json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                  file=server.stdin, flush=True)
            data = server.stdout.readline()
            assert value not in data and "Private" not in data
            return json.loads(data)["result"]

        request("initialize", protocolVersion="2025-11-25")
        reply = request("tools/call", name="run", arguments={"code": 'desktop.window().fillSecret("demo")'})
        assert not reply["isError"] and len(reply["content"]) == 1, reply
        assert json.loads(reply["content"][0]["text"])["actions"] == 1
    viewer = watch([target])
    try:
        run(target, 'desktop.window()', *options, error="viewer")
    finally:
        viewer.terminate()
        assert viewer.wait(timeout=2) == 0
    with sp.Popen(runner(target, *options), stdin=sp.PIPE, stdout=sp.PIPE, text=True) as private:
        private.stdin.write('desktop.window().fill("Message","busy"); desktop.sleep(3000)')
        private.stdin.close()
        until(lambda: events("Vault", "text"))
        blocked = sp.run(["wayland-use", "watch", "--allow-window", target, "--record", "refused.mp4"],
                         timeout=2, capture_output=True, text=True)
        assert blocked.returncode == 2 and "private grant" in blocked.stderr
        assert not Path("refused.mp4").exists()
        private.terminate()
    assert state() == baseline
    print("PASS  sealed GTK password, app and field binding, trace and MCP redaction")
