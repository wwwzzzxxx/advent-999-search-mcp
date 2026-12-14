"""End-to-end regression for get_page against the real MCP binary.

The cases live in get_page_dataset.json: real pages whose behaviour must not
regress. Every URL and every "must" string there was verified when the set was
captured.

    python tests/manual/get_page_regression.py [path-to-binary]

Exit code 0 only when every case passes. Requests are strictly sequential and
round-robin across hosts (no concurrency, no same-host bursts) — this is a
reader, not a crawler. Keys come from the user's OpenCode config; nothing is
hardcoded.
"""

import json
import os
import pathlib
import re
import subprocess
import sys
import threading
import time
from collections import defaultdict

HERE = pathlib.Path(__file__).resolve().parent
DATASET = HERE / "get_page_dataset.json"
DEFAULT_BIN = r".\target\debug\advent-999-search-mcp.exe"


def load_env():
    config = pathlib.Path(os.environ.get("USERPROFILE", "")) / ".config" / "opencode" / "opencode.json"
    env = {}
    try:
        data = json.loads(config.read_text(encoding="utf-8"))
        servers = data.get("mcp", {}).get("servers", {})
        env.update({k: str(v) for k, v in (servers.get("advent", {}).get("environment") or {}).items()})
    except Exception as exc:  # noqa: BLE001
        print(f"(warn: could not read {config}: {exc})")
    return env


def call(binary, env, url):
    proc = subprocess.Popen(
        [binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        env=env, text=True, encoding="utf-8", errors="replace", bufsize=1,
    )
    timer = threading.Timer(120, proc.kill)
    timer.start()
    try:
        def send(obj):
            proc.stdin.write(json.dumps(obj) + "\n")
            proc.stdin.flush()

        send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "regression", "version": "0"}}})
        proc.stdout.readline()
        send({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "get_page", "arguments": {"url": url, "maxLength": 200000}}})
        line = proc.stdout.readline()
        if not line:
            return {"error": "timeout or no answer"}
        payload = json.loads(line)["result"]["content"][0]["text"]
        return json.loads(payload)
    except Exception as exc:  # noqa: BLE001
        return {"error": f"unparseable MCP answer: {exc}"}
    finally:
        timer.cancel()
        proc.kill()


def check_content(case, result):
    text = result.get("content") or ""
    if case.get("kind") == "error":
        return [] if result.get("error") else ["expected an error"]
    problems = []
    if result.get("error"):
        problems.append("error: " + result["error"][:120])
    if len(text) < case.get("minChars", 0):
        problems.append(f"{len(text)} chars, need {case['minChars']}")
    for field, terms in (("content", "must"), ("title", "titleMust")):
        missing = [s for s in case.get(terms, []) if s not in (result.get(field) or "")]
        if missing:
            problems.append(f"missing in {field}: {missing}")
    if case.get("versionParts"):
        parts = case["versionParts"]
        if not any(v.count('.') + 1 == parts for v in re.findall(r"(?<![\d.])\d+(?:\.\d+)+(?![\d.])", text)):
            problems.append(f"missing {parts}-part version")
    return problems


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 and not sys.argv[1].startswith("-") else DEFAULT_BIN
    env = os.environ.copy()
    env.update(load_env())

    dataset = json.loads(DATASET.read_text(encoding="utf-8"))
    cases = dataset["cases"]
    gap = float(dataset.get("polite", {}).get("minHostGapSeconds", 2.0))

    queues = defaultdict(list)
    for case in cases:
        queues[case["url"].split("/")[2]].append(case)
    print(f"{len(cases)} cases across {len(queues)} hosts, sequential, {gap:g}s per-host gap\n", flush=True)

    failures, last, done = [], {}, 0
    for _round in range(3):
        for host, items in queues.items():
            while items:
                wait = gap - (time.time() - last.get(host, 0))
                if wait > 0:
                    time.sleep(min(wait, gap))
                case = items.pop(0)
                last[host] = time.time()
                done += 1

                result = call(binary, env, case["url"])
                content = result.get("content") or ""
                chars = len(content)
                kind = case.get("kind", "content")

                problems = check_content(case, result)

                if problems:
                    failures.append(case["id"])
                    print(f"FAIL [{done}/{len(cases)}] {case['id']}: {'; '.join(problems)}"
                          f"\n     {case['url']}")
                else:
                    extra = " (archived)" if kind == "archived" else ("  (error as expected)" if kind == "error" else "")
                    print(f"ok   [{done}/{len(cases)}] {case['id']}: {chars} chars{extra}", flush=True)

    total = len(cases)
    print(f"\n{total - len(failures)}/{total} passed")
    if failures:
        print("failed: " + ", ".join(failures))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
