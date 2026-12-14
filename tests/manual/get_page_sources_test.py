"""Offline MCP regression: python -B tests/manual/get_page_sources_test.py <binary>."""
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from get_page_python_cache_test import receive, send, tool


def pdf():
    stream = b"BT /F1 12 Tf 30 150 Td (Local PDF example) Tj ET\n"
    objects = [b"<< /Type /Catalog /Pages 2 0 R >>",
               b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
               b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] "
               b"/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
               b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
               b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"endstream"]
    data = b"%PDF-1.4\n%\xff\xff\xff\xff\n"
    index = b"xref\n0 6\n0000000000 65535 f \n"
    for i, obj in enumerate(objects, 1):
        index += b"%010d 00000 n \n" % len(data)
        data += b"%d 0 obj\n" % i + obj + b"\nendobj\n"
    return data + index + b"trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % len(data)


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        status = 200
        if self.path == "/example.py":
            mime, body = "application/octet-stream", b"# challenge-platform\nif 1 < 2:\n    print('hello')\n"
        elif self.path == "/binary.py":
            mime, body = "application/octet-stream", b"\x00\x01binary"
        elif self.path == "/file":
            mime, body = "application/octet-stream", pdf()
        elif self.path == "/scan":
            mime, body = "application/pdf", pdf().replace(b"Local PDF example", b" " * 17)
        elif self.path == "/guide":
            mime, body = "text/html", b'<link type="text/markdown" href="/guide.md" rel="alternate">'
        elif self.path == "/guide.md":
            mime, body = "text/markdown", b"# Markdown guide\n\nInstructions."
        else:
            status, mime, body = 401, "text/plain", b"Login required"
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def test(binary, root, base):
    env = os.environ.copy()
    for key in ("FIRECRAWL_API_KEY", "HF_TOKEN", "FETCH_COOKIES", "PROXY_URL", "ADVENT_FETCH_LOG"):
        env.pop(key, None)
    env.update(TMP=root, TEMP=root, TMPDIR=root, LOCALAPPDATA=root, XDG_CACHE_HOME=root,
               USE_PROXY="false", ADVENT_LOCAL_BROWSER="0")
    with subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          env=env, encoding="utf-8", stderr=subprocess.DEVNULL) as proc:
        timer = threading.Timer(45, proc.kill)
        timer.start()
        try:
            send(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "source-test", "version": "1"}}})
            receive(proc)
            send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
            def get(i, path, **kwargs):
                return tool(proc, i, "get_page", dict(url=base + path, **kwargs))
            assert get(2, "/guide")["content"].startswith("# Markdown guide")
            assert "401" in get(3, "/private")["error"]
            assert "    print('hello')" in get(8, "/example.py")["content"]
            assert "Unsupported binary" in get(9, "/binary.py")["error"]
            first = get(4, "/file")
            path = Path(first["localPath"])
            assert path.parent == Path(root) and path.read_bytes() == pdf()
            if shutil.which("pdftotext"):
                assert first["pageCount"] == 1 and "Local PDF example" in first["content"], first
                found = get(5, "/file", find="example")
                assert found["totalMatches"] == 1 and found["localPath"] == str(path)
                path.unlink()
                assert get(6, "/file")["localPath"] != str(path)
            scan = get(7, "/scan")
            assert scan["textExtracted"] is False and Path(scan["localPath"]).exists(), scan
        finally:
            proc.kill()
            timer.cancel()


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server, tempfile.TemporaryDirectory() as root:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        test(sys.argv[1], root, f"http://127.0.0.1:{server.server_port}")
        server.shutdown()
    print("PDF, file fallback, Markdown and 401 checks passed")
