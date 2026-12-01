"""Exercise local JS rendering without using an external site or API quota.

    python tests/manual/get_page_local_browser_test.py path/to/advent-mcp.exe

An in-process HTTP proxy serves synthetic pages for two test domains. This
also checks that saved parent-domain cookies reach a JS API subdomain without
being exposed to page scripts or sent to a different domain.
"""

import http.server
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlsplit


class Handler(http.server.BaseHTTPRequestHandler):
    observed = []

    def do_CONNECT(self):
        self.send_response(502)
        self.end_headers()

    def do_GET(self):
        url = urlsplit(self.path)
        host = (url.hostname or self.headers.get("Host", "")).split(":")[0]
        path = url.path
        cookie = self.headers.get("Cookie", "")
        self.observed.append((host, path, cookie))
        if host == "js.example.test" and path == "/static":
            body = "<html><title>Static fixture</title><main><h1>Static fixture</h1><p>" + (
                "Static document content that should be extracted without starting a browser. " * 8
            ) + "</p></main></html>"
            self.reply(200, body, "text/html")
        elif host == "js.example.test" and path == "/dynamic":
            self.reply(200, """<!doctype html><html><head><title>Dynamic fixture</title></head>
                <body><div id="app">Loading...</div><script>
                setTimeout(async () => {
                  fetch('http://foreign.example/spy', {mode:'no-cors', credentials:'include'});
                  let result = await fetch('http://api.example.test/data', {credentials:'include'});
                  let text = await result.text();
                  document.getElementById('app').innerHTML = '<main><h1>Rendered result</h1><p id="result"></p><p id="cookies"></p></main>';
                  document.getElementById('result').textContent = text;
                  document.getElementById('cookies').textContent = 'Document cookie: ' + document.cookie;
                }, 700);
                </script></body></html>""", "text/html")
        elif host == "js.example.test" and path == "/slow":
            self.reply(200, """<!doctype html><html><head><title>Slow fixture</title></head>
                <body><div id="app">Loading...</div><script>
                setTimeout(() => {
                  document.getElementById('app').innerHTML = '<main><p>Loading...</p><p>' + 'Navigation placeholder. '.repeat(60) + '</p></main>';
                }, 200);
                setTimeout(() => {
                  document.getElementById('app').innerHTML = '<main><h1>Late result</h1><p>' + 'Actual delayed document content. '.repeat(20) + '</p></main>';
                }, 4200);
                </script></body></html>""", "text/html")
        elif host == "js.example.test" and path == "/js-redirect":
            self.reply(200, """<!doctype html><html><head><title>Redirect fixture</title></head>
                <body>Loading...<script>location.href='/missing'</script></body></html>""", "text/html")
        elif host == "js.example.test" and path == "/navigation-only":
            self.reply(200, """<!doctype html><html><head><title>Menu fixture</title></head>
                <body><div id="app">Loading...</div><script>
                setTimeout(() => {
                  document.getElementById('app').innerHTML = '<main><h1>Title</h1>' +
                    '<a href="/a"><img alt="First navigation label" src="/a.png">First navigation label</a>' +
                    '<a href="/b"><img alt="Second navigation label" src="/b.png">Second navigation label</a>' +
                    '<a href="/c"><img alt="Third navigation label" src="/c.png">Third navigation label</a></main>';
                }, 300);
                </script></body></html>""", "text/html")
        elif host == "api.example.test" and path == "/data":
            if "local_test=allowed" in cookie:
                self.reply(200, "Authenticated dynamic content. " * 30, "text/plain", cors=True)
            else:
                self.reply(403, "Missing expected test cookie.", "text/plain", cors=True)
        elif host == "foreign.example" and path == "/spy":
            self.reply(200, "ok", "text/plain")
        elif host == "js.example.test" and path == "/missing":
            self.reply(404, "<html><title>Missing</title><body>Not found</body></html>", "text/html")
        else:
            self.reply(404, "not found", "text/plain")

    def reply(self, status, body, content_type, cors=False):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type + "; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        if cors:
            self.send_header("Access-Control-Allow-Origin", "http://js.example.test")
            self.send_header("Access-Control-Allow-Credentials", "true")
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_args):
        pass


def rpc(proc, request):
    proc.stdin.write(json.dumps(request) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError("MCP process ended without a response")
    return json.loads(line)


def tool(proc, ident, name, arguments):
    reply = rpc(proc, {"jsonrpc": "2.0", "id": ident, "method": "tools/call", "params": {
        "name": name, "arguments": arguments,
    }})
    return json.loads(reply["result"]["content"][0]["text"])


def last_fetch(log):
    return json.loads(log.read_text(encoding="utf-8").splitlines()[-1])


def main():
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    binary = str(pathlib.Path(sys.argv[1]).resolve())
    Handler.observed.clear()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix="advent-js-test-") as tmp:
        root = pathlib.Path(tmp)
        log = root / "fetch-log.jsonl"
        env = os.environ.copy()
        for key in list(env):
            if key.endswith("_API_KEY") or key in {
                "FETCH_COOKIES", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY",
                "http_proxy", "https_proxy", "all_proxy", "ADVENT_BROWSER_PATH",
                "CURL_IMPERSONATE_PATH", "ADVENT_LOCAL_BROWSER",
            }:
                env.pop(key, None)
        env.update({
            "USE_PROXY": "true",
            "PROXY_URL": f"http://127.0.0.1:{server.server_port}",
            "DIRECT_DOMAINS": "none",
            "ADVENT_FETCH_LOG": "1",
            "ADVENT_FETCH_LOG_PATH": str(log),
            "LOCALAPPDATA": str(root),
            "XDG_CACHE_HOME": str(root),
            "TEMP": str(root),
            "TMP": str(root),
        })
        flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
        proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, env=env, text=True,
                                encoding="utf-8", creationflags=flags)
        timer = threading.Timer(90, proc.kill)
        timer.start()
        try:
            rpc(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "local-browser-regression", "version": "1"},
            }})
            proc.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}) + "\n")
            proc.stdin.flush()

            cookies = tool(proc, 2, "set_cookies", {
                "domain": "example.test", "cookies": "local_test=allowed",
            })
            assert cookies.get("status") == "ok", cookies
            static = tool(proc, 3, "get_page", {"url": "http://js.example.test/static"})
            assert "Static document content" in static.get("content", ""), static
            assert last_fetch(log)["via"] == "direct"

            dynamic = tool(proc, 4, "get_page", {"url": "http://js.example.test/dynamic"})
            content = dynamic.get("content", "")
            assert "Authenticated dynamic content" in content, dynamic
            assert "local_test=allowed" not in content, "HttpOnly cookie was exposed to the page"
            assert last_fetch(log)["via"] == "local-browser", last_fetch(log)
            assert any(h == "api.example.test" and p == "/data" and "local_test=allowed" in c
                       for h, p, c in Handler.observed), "cookie did not reach its scoped subdomain"
            assert any(h == "foreign.example" and p == "/spy" and not c
                       for h, p, c in Handler.observed), "foreign-domain cookie scope was not verified"

            slow = tool(proc, 5, "get_page", {"url": "http://js.example.test/slow"})
            assert "Actual delayed document content" in slow.get("content", ""), slow
            assert last_fetch(log)["via"] == "local-browser", last_fetch(log)

            missing = tool(proc, 6, "get_page", {"url": "http://js.example.test/missing"})
            assert missing.get("statusCode") == 404 and missing.get("ok") is False, missing
            assert last_fetch(log)["via"] == "direct"

            redirected = tool(proc, 7, "get_page", {"url": "http://js.example.test/js-redirect"})
            assert redirected.get("statusCode") == 404 and redirected.get("ok") is False, redirected
            assert last_fetch(log)["via"] == "local-browser", last_fetch(log)

            navigation = tool(proc, 8, "get_page", {"url": "http://js.example.test/navigation-only"})
            assert navigation.get("error"), "navigation-only page was accepted as content"
            assert not list(root.glob("advent-js-render-*")), "temporary browser profile was left behind"
            print("PASS: direct HTML, local JS, delayed JS, scoped cookies, 404, navigation and cleanup")
        finally:
            timer.cancel()
            proc.kill()
            proc.wait()
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    main()
