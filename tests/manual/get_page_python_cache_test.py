"""Exercise get_page Python processing and caching without external services.

    python tests/manual/get_page_python_cache_test.py path/to/advent-mcp.exe

Uses a temporary local HTTP proxy and isolated cookie/runtime directories.
"""

import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from urllib.parse import urlsplit


class Handler(http.server.BaseHTTPRequestHandler):
    calls = Counter()
    lock = threading.Lock()
    version = 1
    base = ("第一段正文 ABC 123。\n" * 4000) + "end-of-full-document"

    def do_GET(self):
        path = urlsplit(self.path).path
        with self.lock:
            self.calls[path] += 1
            version = self.version
        if path == "/missing":
            self.reply(404, "<html><title>Missing</title><body>Not found</body></html>", "text/html")
        elif path == "/links":
            self.reply(200, "<html><title>Links</title><main><p>"
                       + "A readable paragraph about the document. " * 5
                       + '<a href="https://target.example/important">visible link</a>'
                       + "</p></main></html>", "text/html")
        else:
            if path == "/simultaneous":
                time.sleep(0.5)
            self.reply(200, f"version={version}\n" + self.base, "text/plain")

    def reply(self, status, body, content_type):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_args):
        pass


def send(proc, request):
    proc.stdin.write(json.dumps(request) + "\n")
    proc.stdin.flush()


def receive(proc):
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError("MCP process ended without a response")
    return json.loads(line)


def tool(proc, ident, name, arguments):
    send(proc, {"jsonrpc": "2.0", "id": ident, "method": "tools/call", "params": {
        "name": name, "arguments": arguments,
    }})
    response = json.loads(receive(proc)["result"]["content"][0]["text"])
    if name == "get_page":
        assert "cached" not in response, response
        assert all("cached" not in item for item in response.get("results", [])), response
    return response


def process_is_alive(pid):
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
        kernel.OpenProcess.restype = wintypes.HANDLE
        kernel.GetExitCodeProcess.argtypes = (wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD))
        kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
        handle = kernel.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not handle:
            return False
        try:
            status = wintypes.DWORD()
            return bool(kernel.GetExitCodeProcess(handle, ctypes.byref(status))) and status.value == 259
        finally:
            kernel.CloseHandle(handle)
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    binary = str(pathlib.Path(sys.argv[1]).resolve())
    Handler.calls.clear()
    Handler.version = 1
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix="advent-python-cache-test-") as tmp:
        root = pathlib.Path(tmp)
        log = root / "fetch-log.jsonl"
        env = os.environ.copy()
        for key in list(env):
            if key.endswith("_API_KEY") or key in {
                "FETCH_COOKIES", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "ADVENT_PYTHON_PATH",
                "http_proxy", "https_proxy", "all_proxy", "CURL_IMPERSONATE_PATH",
            }:
                env.pop(key, None)
        env.update({"USE_PROXY": "true", "PROXY_URL": f"http://127.0.0.1:{server.server_port}",
                    "DIRECT_DOMAINS": "none", "ADVENT_LOCAL_BROWSER": "0",
                    "ADVENT_FETCH_LOG": "1", "ADVENT_FETCH_LOG_PATH": str(log),
                    "LOCALAPPDATA": str(root), "XDG_CACHE_HOME": str(root),
                    "TEMP": str(root), "TMP": str(root)})
        flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
        proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, env=env, text=True,
                                encoding="utf-8", creationflags=flags)
        timer = threading.Timer(150, proc.kill)
        timer.start()
        try:
            send(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "python-cache-regression", "version": "1"}}})
            receive(proc)
            send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
            send(proc, {"jsonrpc": "2.0", "id": 100, "method": "tools/list", "params": {}})
            schemas = receive(proc)["result"]["tools"]
            props = next(item for item in schemas if item["name"] == "get_page")["inputSchema"]["properties"]
            assert props["python"]["type"] == "string" and props["refresh"]["default"] is False, props
            url = "http://site.example.test/page"
            full = "version=1\n" + Handler.base

            first = tool(proc, 2, "get_page", {"url": url, "maxLength": 100})
            second = tool(proc, 3, "get_page", {"url": url, "startChar": 100, "maxLength": 100})
            assert first["content"][:100] == full[:100], first
            assert second["content"][:100] == full[100:200], second
            assert first["endChar"] == 100 and second["startChar"] == 100
            assert Handler.calls["/page"] == 1

            extracted = tool(proc, 4, "get_page", {"url": url,
                "python": "print(text[-20:]); print(len(text))", "maxLength": 200})
            assert extracted.get("pythonApplied"), extracted
            assert "end-of-full-document" in extracted["content"] and str(len(full)) in extracted["content"]
            assert Handler.calls["/page"] == 1

            limited = tool(proc, 5, "get_page", {"url": url, "python": "print('中' * 200)", "maxLength": 23})
            assert limited["content"][:23] == "中" * 23 and limited["truncated"]
            assert limited["totalLength"] == 201 and limited["endChar"] == 23, limited

            failed = tool(proc, 6, "get_page", {"url": url, "python": "raise ValueError(text[:25])"})
            assert "ValueError" in failed.get("error", ""), failed
            assert "version=1" not in log.read_text(encoding="utf-8"), "page contents leaked into fetch log"
            empty = tool(proc, 7, "get_page", {"url": url, "python": "pass"})
            assert empty["content"] == "" and "no output" in empty["hint"], empty
            retry = tool(proc, 8, "get_page", {"url": url, "python": "print('retry-ok')"})
            assert retry["content"].strip() == "retry-ok", retry
            assert Handler.calls["/page"] == 1

            search = tool(proc, 9, "get_page", {"url": url, "python": "print('before FIND-ME after')", "find": "FIND-ME"})
            assert search["totalMatches"] == 1 and search["pythonApplied"], search
            highlights = tool(proc, 38, "get_page", {"url": url, "highlights": "ABC"})
            assert highlights["totalSnippets"] > 0, highlights

            link_url = "http://site.example.test/links"
            no_links = tool(proc, 10, "get_page", {"url": link_url})
            with_links = tool(proc, 11, "get_page", {"url": link_url, "includeLinks": True,
                "python": "print('target.example' in text)"})
            assert "target.example" not in no_links["content"] and with_links["content"].strip() == "True"
            assert Handler.calls["/links"] == 1

            Handler.version = 2
            refreshed = tool(proc, 12, "get_page", {"url": url, "refresh": True, "maxLength": 20})
            assert refreshed["content"].startswith("version=2")
            assert Handler.calls["/page"] == 2
            still_fresh = tool(proc, 13, "get_page", {"url": url, "maxLength": 20})
            assert still_fresh["content"].startswith("version=2") and Handler.calls["/page"] == 2

            for ident, value, expected in [(14, "first", 3), (16, "other", 4)]:
                result = tool(proc, ident, "set_cookies", {"domain": "example.test", "cookies": f"fixture={value}"})
                assert result.get("status") == "ok", result
                result = tool(proc, ident + 1, "get_page", {"url": url, "maxLength": 20})
                assert Handler.calls["/page"] == expected, result

            missing_url = "http://site.example.test/missing"
            for ident in (18, 19):
                missing = tool(proc, ident, "get_page", {"url": missing_url})
                assert missing["statusCode"] == 404, missing
            assert Handler.calls["/missing"] == 2

            concurrent_url = "http://site.example.test/simultaneous"
            for ident in range(30, 36):
                send(proc, {"jsonrpc": "2.0", "id": ident, "method": "tools/call", "params": {
                    "name": "get_page", "arguments": {"url": concurrent_url, "maxLength": 50}}})
            replies = [json.loads(receive(proc)["result"]["content"][0]["text"]) for _ in range(6)]
            assert all("cached" not in reply for reply in replies), replies
            assert Handler.calls["/simultaneous"] == 1

            batch = tool(proc, 36, "get_page", {"urls": [url, concurrent_url],
                         "python": "print(text.splitlines()[0])"})
            assert batch["count"] == 2 and all(item["pythonApplied"]
                                                and item["content"].strip() == "version=2"
                                                for item in batch["results"]), batch
            assert Handler.calls["/page"] == 4 and Handler.calls["/simultaneous"] == 1
            invalid = tool(proc, 37, "get_page", {"url": url, "python": 123})
            assert "python must be a string" in invalid.get("error", ""), invalid
            assert Handler.calls["/page"] == 4

            overflow = tool(proc, 40, "get_page", {"url": url, "python": "print('x' * 5000000)"})
            assert "output exceeded" in overflow.get("error", ""), overflow
            child_file = root / "child.pid"
            spawn_child = ("import pathlib,subprocess,sys,time; "
                           "p=subprocess.Popen([sys.executable,'-c','import time; time.sleep(60)'],"
                           "stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL); "
                           f"pathlib.Path({str(child_file)!r}).write_text(str(p.pid)); time.sleep(25)")
            started = time.monotonic()
            timed_out = tool(proc, 41, "get_page", {"url": url, "python": spawn_child})
            assert "timed out" in timed_out.get("error", ""), timed_out
            assert time.monotonic() - started < 23
            assert child_file.exists(), "test child was not started"
            child_pid = int(child_file.read_text())
            deadline = time.monotonic() + 5
            while process_is_alive(child_pid) and time.monotonic() < deadline:
                time.sleep(0.1)
            assert not process_is_alive(child_pid), "timed-out Python left a child process running"
            after = tool(proc, 42, "get_page", {"url": url, "maxLength": 20})
            assert after["content"].startswith("version=2") and Handler.calls["/page"] == 4, after
            print("PASS: full-text Python, pagination/cache, retries, refresh, cookies, concurrency, limits")
        finally:
            timer.cancel()
            proc.kill()
            proc.wait()
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    main()
