"""Check real Chromium browser UI inside the network-isolated test desktop."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess as sp
from threading import Thread
import time

from desktop import ROOT, run, state, until, windows

# Chromium requires a secure context for WebAuthn. The only reachable site
# here is localhost. No credentials, authenticator, or host profile are used.
PAGE = b"""<!doctype html><meta charset=utf-8><title>Wayland fixture</title>
<input aria-label="Note" id="note">
<button onclick="edit('Note')">Edit note</button>
<button onclick="edit('Other')">Switch field</button>
<button style="position:absolute;top:150vh"
        onclick="document.title = 'Wayland fixture ' + document.querySelector('#note').value">Save note</button>
<button id="start">Open chooser</button>
<script>
function edit(label) {
    setTimeout(() => {
        const field = document.querySelector("#note");
        field.setAttribute("aria-label", label);
        field.focus();
    }, 75);
}
document.querySelector("#start").onclick = async () => {
    document.title = "Requested";
    try {
        await navigator.credentials.get({publicKey: {
            challenge: crypto.getRandomValues(new Uint8Array(32)), timeout: 35000
        }});
        document.title = "Unexpected";
    } catch (e) { document.title = "Closed " + e.name; }
};
</script>"""


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *args):
        pass


def check_browser(baseline):
    binary = Path("/usr/lib/chromium/chromium")
    if not binary.is_file():
        return
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as site:
        Thread(target=site.serve_forever, kwargs={"poll_interval": .05}, daemon=True).start()
        try:
            # A fresh profile in the sandbox's tmpfs. No keyring prompt, remote
            # debugger, extension, external network or renderer accessibility flag.
            cmd = (f"exec {binary} --ozone-platform=wayland --user-data-dir=/tmp/fixture-profile "
                   "--no-first-run --no-default-browser-check --disable-gpu --disable-dev-shm-usage "
                   "--disable-background-networking --disable-sync --password-store=basic --lang=en-US "
                   f"http://localhost:{site.server_port} >/tmp/chromium.log 2>&1")
            dispatch = f'hl.dsp.exec_cmd("{cmd}", {{ workspace = "97 silent", no_initial_focus = true }})'
            sp.run(["hyprctl", "dispatch", dispatch], check=True, stdout=sp.DEVNULL)
            target = until(lambda: next((v for t, v in windows().items() if "Wayland fixture" in t), None),
                           seconds=8)
            assert state() == baseline
            start = time.monotonic()
            assert run(target, """
                const app = desktop.window();
                desktop.waitFor(() => app.controls("Edit note").items.length);
                app.click("Edit note").type("blue sky", "Note");
                desktop.waitFor(() => app.read("Note") === "blue sky");
                app.click("Save note");
                return desktop.waitFor(() => app.title.includes("Wayland fixture blue sky"));
            """, "--text-only", "--trace", "form.jsonl")
            edit, field, save = map(json.loads, Path("form.jsonl").read_text().splitlines())
            assert field["start"] != edit["start"] and "start" not in save
            assert state() == baseline
            print(f"PASS  Chromium named form with delayed focus in {round((time.monotonic() - start) * 1000)} ms")
            refused = run(target, 'desktop.window().click("Switch field").type("wrong", "Note")',
                          error="focused editable")
            assert refused["actions"] == 1
            assert run(target, 'return desktop.window().read("Other")') == "blue sky"
            print("PASS  no typing into a field renamed during focus transfer")
            command = ["wayland-use", "mcp", "--allow-window", target, "--script", ROOT / "chromium-dialog.js"]
            with sp.Popen(command, stdin=sp.PIPE, stdout=sp.PIPE, text=True) as proc:
                def request(i, method, params):
                    print(json.dumps({"jsonrpc": "2.0", "method": method, "id": i, "params": params}),
                          file=proc.stdin, flush=True)
                    return json.loads(proc.stdout.readline())["result"]

                request(1, "initialize", {"protocolVersion": "2025-11-25"})
                start = time.monotonic()
                reply = request(2, "tools/call", {"name": "run", "arguments": {
                    "script": "chromium-dialog", "input": {"button": "Open chooser"}}})
                elapsed_ms = round((time.monotonic() - start) * 1000)
                assert not reply["isError"] and len(reply["content"]) == 1, reply
                result = json.loads(reply["content"][0]["text"])
                assert result["result"] is True and result["actions"] == 2, result
            assert state() == baseline
            assert "Closed NotAllowedError - Chromium" in windows()
            print(f"PASS  Chromium native WebAuthn prompt, cancel and page verification in {elapsed_ms} ms")
        finally:
            site.shutdown()
