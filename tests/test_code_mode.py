"""Offline tests. The native CLI receives no display grants."""
import json
import os
from pathlib import Path
import select
import shutil
import subprocess as sp
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
CODE = Path(os.environ.get("WAYLAND_USE_BIN", ROOT / "build" / "wayland-use"))
WATCH = [CODE, "watch"]
TYPED = any((root / "typescript/lib/tsc").is_file() for root in
            (CODE.parent, CODE.parent.parent / "lib/wayland-use"))
META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientInfo": {"name": "tests", "version": "1"},
    "io.modelcontextprotocol/clientCapabilities": {},
}
ENV = {key: value for key, value in os.environ.items()
       if key not in {"DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "HYPRLAND_INSTANCE_SIGNATURE",
                      "DBUS_SESSION_BUS_ADDRESS"}}


@unittest.skipUnless(CODE.is_file(), "build the native runner with make first")
class Programs(unittest.TestCase):
    def run_js(self, script, *args, status=0):
        proc = sp.run([CODE, "run", *args], input=script, text=True, capture_output=True, timeout=4, env=ENV)
        self.assertEqual(proc.returncode, status, (proc.stderr, proc.stdout[:300]))
        return json.loads(proc.stdout)

    def test_help_matches_runtime_and_checked_examples(self):
        types = (ROOT / "src/wayland-use.d.ts").read_text()
        self.assertEqual(sp.check_output([CODE, "api"], text=True, env=ENV), types)
        self.assertEqual(self.run_js("return desktop.help()")["result"], types)
        self.assertEqual(self.run_js("return Object.keys(desktop).sort()")["result"],
                         ["help", "images", "input", "sleep", "waitFor", "window", "windows"])
        self.assertTrue(self.run_js("return desktop.images")["result"])
        self.assertFalse(self.run_js("return desktop.images", "--text-only")["result"])
        self.assertEqual(self.run_js("return desktop.waitFor(() => 42)")["result"], 42)
        self.assertIn("synchronous", self.run_js("desktop.waitFor(async () => true)", status=1)["error"])
        self.assertIn("timed out", self.run_js("desktop.waitFor(() => false, 1)", status=1)["error"])

    @unittest.skipUnless(TYPED, "make typescript enables optional type checks")
    def test_typescript_examples_and_file_input(self):
        for example in (ROOT / "examples").rglob("*.[jt]s"):
            with self.subTest(example=example):
                sp.run([CODE, "check", example], env=ENV, check=True, stdout=sp.DEVNULL, timeout=5)
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "count.ts"
            file.write_text("const ids: string[] = desktop.windows().map(w => w.id); return ids.length;")
            self.assertEqual(self.run_js("", file), {"actions": 0, "calls": 1, "result": 0})
        self.assertEqual(self.run_js("const n: number = 42; return await Promise.resolve(n)", "--ts")["result"], 42)
        self.assertEqual(self.run_js("return desktop.windows()", "--check")["result"], [])

    @unittest.skipUnless(TYPED, "make typescript enables optional type checks")
    def test_diagnostics_before_execution(self):
        prefix = "const app = desktop.window();\napp.click('Store');\n"
        for bad in ["app.clik('Store')", "app.scroll(1,2,'diagonal')", "app.fill('Message')",
                    "app.read({label:'Message'})", "app.capture().changed[0]",
                    "desktop.waitFor(async () => true)"]:
            with self.subTest(source=bad):
                reply = self.run_js(prefix + bad, "--check", status=1)
                self.assertEqual((reply["actions"], reply["calls"]), (0, 0))
                self.assertIn("program.js(3,", reply["error"])
        invalid = self.run_js("const n: number = 'text';", "--ts", status=1)
        self.assertIn("program.ts(1,", invalid["error"])
        self.assertIn("TS2322", invalid["error"])

    @unittest.skipUnless(TYPED, "make typescript enables optional type checks")
    def test_type_check_does_not_read_sibling_files(self):
        with tempfile.TemporaryDirectory() as path:
            sibling = Path(path) / "host.d.ts"
            sibling.write_text("export type Label = string;")
            source = f"const text: import('{sibling.with_suffix('').with_suffix('')}').Label = 'hello'; return text"
            self.assertIn("Cannot find module", self.run_js(source, "--ts", status=1)["error"])

    @unittest.skipUnless(TYPED, "make typescript enables optional type checks")
    def test_compiler_follows_bubblewrap_on_path(self):
        with tempfile.TemporaryDirectory() as path:
            env = dict(ENV, PATH=path)
            cmd = [CODE, "run", "--ts"]
            no = sp.run(cmd, input="return 42", text=True, capture_output=True, env=env, timeout=5)
            self.assertIn("bubblewrap", json.loads(no.stdout)["error"])
            (Path(path) / "bwrap").symlink_to(shutil.which("bwrap"))
            yes = sp.check_output(cmd, input="const n: number = 42; return n", text=True, env=env, timeout=5)
            self.assertEqual(json.loads(yes)["result"], 42)

    def test_large_program_emits_only_summary(self):
        value = self.run_js("let n = 0;\n" + "n++;\n" * 25000 + "return await Promise.resolve(n)")
        self.assertEqual(value, {"result": 25000, "actions": 0, "calls": 0})

    def test_script_input_is_data(self):
        data = {"message": "'); throw Error('unexpected'); // 🐢", "rows": [1, 2], "__proto__": {"test": 1}}
        source = "return [desktop.input, Object.isFrozen(desktop.input), typeof __waylandUseInput, ({}).test]"
        self.assertEqual(self.run_js(source, "--input", json.dumps(data))["result"], [data, True, "undefined", None])
        self.assertEqual(self.run_js("return desktop.input")["result"], {})
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "report.js"
            file.write_text("return desktop.input")
            self.assertEqual(self.run_js(json.dumps(data), "--input", "-", file)["result"], data)
        for value in ("[]", "false", "null", "{", json.dumps({"a": "x"*65536})):
            reply = self.run_js("desktop.window()", "--input", value, status=1)
            self.assertEqual((reply["actions"], reply["calls"]), (0, 0))
            self.assertIn("input", reply["error"].lower())

    def test_local_loops_and_empty_grants(self):
        value = self.run_js("for(let i=0;i<1000;i++) desktop.windows(); return desktop.windows()")
        self.assertEqual(value, {"result": [], "actions": 0, "calls": 1001})
        self.assertIn("outside the grant", self.run_js('desktop.window("123")', status=1)["error"])
        self.assertIn("--allow-window", self.run_js("desktop.window()", status=1)["error"])
        self.assertIn("window ID", self.run_js("desktop.window(42)", status=1)["error"])
        self.assertIn("milliseconds", self.run_js("desktop.sleep('1s')", status=1)["error"])

    def test_error_locations_use_original_source(self):
        value = self.run_js("const n = 0;\n\ndesktop.window('123')", status=1)
        self.assertIn("program.js:3:", value["error"])
        self.assertNotIn("wayland-use.js", value["error"])

    def test_no_host_modules(self):
        value = self.run_js("""return [typeof process, typeof fetch, typeof os, typeof std,
                               typeof __waylandUse, typeof WebSocket, typeof require, typeof loadScript]""")
        self.assertEqual(value["result"], ["undefined"] * 8)

    def test_bounded_scripts_and_values(self):
        for script, message in [
            ("return 'x'.repeat(65537)", "output limit"),
            ("return Array.from({length:5e6})", "memory"),
            ("return BigInt(123)", "BigInt"),
            ("return await new Promise(()=>{})", "Unresolved Promise"),
            ("let n={};n.n=n;return n", "circular"),
            ("const x=[];for(let i=0;i<90;i++)x[0]=[x[0]];return x", "levels"),
            ("throw new Error('test')", "test"),
            ("throw null", "null"),
            ("if (", "SyntaxError"),
        ]:
            with self.subTest(script=script):
                self.assertIn(message, self.run_js(script, status=1)["error"])

    def test_wall_time_and_calls(self):
        for script in ("for (;;) {}", "while (true) await Promise.resolve(0)", "desktop.sleep(20)"):
            self.assertIn("timed out", self.run_js(script, "--timeout-ms", "20", status=1)["error"])
        value = self.run_js("for(;;) desktop.windows()", "--max-calls", "10", status=1)
        self.assertIn("host call limit", value["error"])
        self.assertEqual(value["actions"], 0)

    def test_no_overwrites(self):
        with tempfile.TemporaryDirectory() as path:
            target = Path(path) / "existing"
            target.write_text("untouched")
            for name in (target, Path(path) / "link"):
                if name != target:
                    name.symlink_to(target)
                proc = sp.run([CODE, "run", "--trace", name], input=b"return 1", capture_output=True, env=ENV)
                self.assertEqual(proc.returncode, 2)
                self.assertEqual(target.read_text(), "untouched")

    def test_option_rejections(self):
        for cmd in ([CODE, "run", "--allow-window", "../abc"], [CODE, "mcp", "--trace", "/tmp/file"],
                    [CODE, "run", "--timeout-ms", "0"], [CODE, "run", "--max-calls", "1.5"],
                    [CODE, "run", "--name", "bad\nname"], [CODE, "run", "--name", "  "],
                    [CODE, "run", "--text-only", "--images", "/tmp"],
                    [CODE, "run", "/nonexistent/program.js"],
                    [*WATCH, "--allow-window", "a", "--fps", "15"],
                    [*WATCH, "--seconds", "0"], [*WATCH, "--no-overlay", "--allow-window", "a"]):
            self.assertEqual(sp.run(cmd, input=b"", capture_output=True, env=ENV, timeout=2).returncode, 2)


@unittest.skipUnless(CODE.is_file(), "build the native runner with make first")
class Stdio(unittest.TestCase):
    def setUp(self):
        self.server = sp.Popen([CODE, "mcp"], bufsize=0, stdin=sp.PIPE, stdout=sp.PIPE, env=ENV)

    def tearDown(self):
        self.server.stdin.close()
        self.assertEqual(self.server.wait(timeout=3), 0)
        self.server.stdout.close()

    def send(self, ident, method, params=None, modern=True):
        contents = dict(params or {})
        if modern:
            contents.setdefault("_meta", META)
        packet = {"jsonrpc": "2.0", "method": method, "params": contents}
        if ident is not None:
            packet["id"] = ident
        self.server.stdin.write((json.dumps(packet) + "\n").encode())

    def read(self):
        ready, _, _ = select.select([self.server.stdout], [], [], 3)
        self.assertTrue(ready, "timeout waiting for server")
        return json.loads(self.server.stdout.readline())

    def execute(self, ident, code, modern=True):
        self.send(ident, "tools/call", {"name": "run", "arguments": {"code": code}}, modern)

    def test_per_request_metadata(self):
        self.send(1, "server/discover")
        info = self.read()["result"]
        self.assertIn("2026-07-28", info["supportedVersions"])
        self.assertEqual(info["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "wayland-use")
        self.assertEqual((info["ttlMs"], info["cacheScope"]), (60000, "private"))
        self.assertEqual(info["resultType"], "complete")
        self.send(2, "tools/list")
        response = self.read()["result"]
        self.assertEqual([x["name"] for x in response["tools"]], ["run"])
        self.assertEqual((response["ttlMs"], response["cacheScope"]), (60000, "private"))
        self.execute(3, "return await Promise.resolve(42)")
        result = self.read()["result"]
        self.assertFalse(result["isError"])
        self.assertEqual(json.loads(result["content"][0]["text"])["result"], 42)

    def test_optional_client_name_and_invalid_metadata(self):
        anonymous = {k: v for k, v in META.items() if not k.endswith("clientInfo")}
        self.send(1, "tools/list", {"_meta": anonymous})
        self.assertEqual(self.read()["result"]["resultType"], "complete")
        for key in ("protocolVersion", "clientCapabilities", "clientInfo"):
            self.send(2, "tools/list", {"_meta": {**META, "io.modelcontextprotocol/" + key: None}})
            self.assertEqual(self.read()["error"]["code"], -32602)
        self.send(3, "tools/call", {"name": "run", "arguments": []})
        self.assertEqual(self.read()["error"]["code"], -32602)
        self.send(4, "tools/call", {"name": "run"})
        self.assertTrue(self.read()["result"]["isError"])
        self.server.stdin.write(b'{"jsonrpc":"2.0","id":42}\n')
        self.assertEqual(self.read()["id"], 42)

    def test_schema_and_optional_type_check(self):
        self.send(1, "tools/list")
        schema = self.read()["result"]["tools"][0]["inputSchema"]
        fields = {"code", "language", "check"} if TYPED else {"code"}
        self.assertEqual(set(schema["properties"]), fields)
        for option in ({"language": "python"}, {"check": "yes"}):
            self.send(2, "tools/call", {"name": "run", "arguments": {"code": "return 1", **option}})
            self.assertTrue(self.read()["result"]["isError"])
        if TYPED:
            self.send(3, "tools/call", {"name": "run", "arguments": {
                "code": "const n: number = 42; return n", "language": "typescript"}})
            result = self.read()["result"]
            self.assertEqual(json.loads(result["content"][0]["text"])["result"], 42, result)
            self.send(4, "tools/call", {"name": "run", "arguments": {
                "code": "desktop.window().clik('Save')", "check": True}})
            result = self.read()["result"]
            self.assertTrue(result["isError"])
            self.assertIn("click", result["content"][0]["text"])

    def test_legacy_and_worker_reuse(self):
        self.send(1, "initialize", {"protocolVersion": "2025-06-18"}, modern=False)
        self.assertEqual(self.read()["result"]["protocolVersion"], "2025-06-18")
        self.send(None, "notifications/initialized", modern=False)
        self.execute(2, "globalThis.cache=1; throw new Error('stop')", modern=False)
        self.assertTrue(self.read()["result"]["isError"])
        self.execute(3, "return typeof cache", modern=False)
        result = self.read()["result"]
        self.assertNotIn("resultType", result)
        self.assertEqual(json.loads(result["content"][0]["text"])["result"], "undefined")

    def test_only_named_tool_accepts_programs(self):
        self.send("a", "tools/list", {"_meta": {**META, "io.modelcontextprotocol/protocolVersion": "future"}})
        self.assertEqual(self.read()["error"]["code"], -32022)
        self.send(1, "tools/call", {"name": "run", "arguments": {"code": "return 123", "id": "extra"}})
        self.assertTrue(self.read()["result"]["isError"])
        self.send(2, "tools/call", {"name": "bad"})
        self.assertEqual(self.read()["error"]["code"], -32602)
        self.server.stdin.write(b"bad json\n")
        error = self.read()
        self.assertNotIn("id", error)
        self.assertEqual(error["error"]["code"], -32700)
        self.send(3, "unknown")
        self.assertEqual(self.read()["error"]["code"], -32601)

    def test_parallelism_and_cancellation(self):
        started = time.monotonic()
        self.execute("slow", "desktop.sleep(1500); return 'never'")
        self.execute("fast", "return 42")
        self.assertEqual(self.read()["id"], "fast")
        self.assertLess(time.monotonic() - started, 1)
        self.send(None, "notifications/cancelled", {"requestId": "slow"})
        self.send("after", "ping")
        self.assertEqual(self.read()["id"], "after")
        self.assertEqual(select.select([self.server.stdout], [], [], .08)[0], [])

    def test_bad_packets_do_not_break_later_calls(self):
        for msg in (b'[]', b'{"jsonrpc":"2.0","id":42}', b'x' * (2 * 1024 * 1024 + 1)):
            self.server.stdin.write(msg + b'\n')
            self.assertEqual(self.read()["error"]["code"], -32600)
        self.server.stdin.write(b'{"jsonrpc":"2.0","method":"ping","id":1,"params":false}\n')
        self.assertEqual(self.read()["error"]["code"], -32602)
        self.execute("done", "return 42")
        self.assertEqual(self.read()["id"], "done")

    def test_worker_limit_and_duplicate_requests(self):
        for i in range(10):
            self.execute(i, "desktop.sleep(2500)")
        self.execute(0, "return false")
        self.assertEqual(self.read()["error"]["code"], -32600)
        self.send(0, "ping")
        self.assertEqual(self.read()["error"]["code"], -32600)
        self.execute(10, "return false")
        self.assertIn("concurrent", self.read()["result"]["content"][0]["text"])
        for i in range(10):
            self.send(None, "notifications/cancelled", {"requestId": i})
        self.send("responsive", "ping")
        self.assertEqual(self.read()["id"], "responsive")


class SavedScripts(unittest.TestCase):
    def test_concurrent_inputs_are_isolated(self):
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "job.js"
            file.write_text("desktop.sleep(75); return desktop.input.id")
            with sp.Popen([CODE, "mcp", "--script", file], stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0, env=ENV) as proc:
                for i in range(10):
                    req = {"jsonrpc": "2.0", "id": i, "method": "tools/call",
                           "params": {"_meta": META, "name": "run",
                                      "arguments": {"script": "job", "input": {"id": 100+i}}}}
                    proc.stdin.write((json.dumps(req) + "\n").encode())
                replies = {}
                for _ in range(10):
                    self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
                    reply = json.loads(proc.stdout.readline())
                    replies[reply["id"]] = json.loads(reply["result"]["content"][0]["text"])["result"]
                self.assertEqual(replies, {i: 100+i for i in range(10)})

    def test_named_script_is_loaded_once_with_fresh_input(self):
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "count.js"
            file.write_text("// @usage Input {value: number}\nreturn [desktop.input.value ?? 0, typeof globalThis.test]")
            with sp.Popen([CODE, "mcp", "--script", file], stdin=sp.PIPE, stdout=sp.PIPE, text=True, env=ENV) as proc:
                def request(method, **params):
                    msg = {"jsonrpc": "2.0", "id": 1, "method": method, "params": {"_meta": META, **params}}
                    print(json.dumps(msg), file=proc.stdin, flush=True)
                    self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
                    return json.loads(proc.stdout.readline())

                schema = request("tools/list")["result"]["tools"][0]["inputSchema"]
                self.assertEqual(schema["properties"]["script"]["enum"], ["count"])
                self.assertEqual(schema["properties"]["script"]["description"].strip(), "count Input {value: number}")
                self.assertNotIn("code", schema.get("required", []))
                self.assertFalse({"oneOf", "allOf", "anyOf"} & schema.keys())
                file.unlink()
                for args, result in [({"script": "count", "input": {"value": 7}}, [7, "undefined"]),
                                     ({"code": "globalThis.test=1;return desktop.input", "input": {"x": 1}}, {"x": 1}),
                                     ({"script": "count"}, [0, "undefined"])]:
                    reply = request("tools/call", name="run", arguments=args)["result"]
                    self.assertEqual(json.loads(reply["content"][0]["text"])["result"], result)
                for bad in [{"script": "../count.js"}, {"script": "count", "input": 1}, {"script": "missing"},
                            {"script": "count", "code": "return 1"}, {"script": "count", "check": True}, {}]:
                    self.assertTrue(request("tools/call", name="run", arguments=bad)["result"]["isError"])

    def test_invalid_registration(self):
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "report.js"
            file.write_text("return 1")
            for args in (["--script", file, "--script", file], ["--script", file.with_suffix(".txt")],
                         ["--script", file.parent / "missing.js"]):
                result = sp.run([CODE, "mcp", *args], input=b"", capture_output=True, timeout=3, env=ENV)
                self.assertEqual(result.returncode, 2)

    @unittest.skipUnless(TYPED, "make typescript enables optional type checks")
    def test_saved_typescript(self):
        with tempfile.TemporaryDirectory() as path:
            file = Path(path) / "typed.ts"
            file.write_text("const n: number = Number(desktop.input.n); return n * 2")
            req = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"_meta": META, "name": "run", "arguments": {"script": "typed", "input": {"n": 21}}}}
            with sp.Popen([CODE, "mcp", "--script", file], stdin=sp.PIPE, stdout=sp.PIPE, text=True, env=ENV) as proc:
                print(json.dumps(req), file=proc.stdin, flush=True)
                self.assertTrue(select.select([proc.stdout], [], [], 5)[0])
                reply = json.loads(proc.stdout.readline())["result"]
                self.assertEqual(json.loads(reply["content"][0]["text"])["result"], 42)
