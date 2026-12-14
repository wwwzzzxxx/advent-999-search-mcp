"""Expand a local get_page replay manifest or exercise an MCP binary anonymously.

python -B tests/manual/get_page_benchmark.py expand seed.json fetch-log.jsonl expanded.json --since 2026-11-30
python -B tests/manual/get_page_benchmark.py run expanded.json path/to/binary metrics.jsonl [--jobs 4]
python -B tests/manual/get_page_benchmark.py compare expanded.json before.jsonl after.jsonl comparison.jsonl
Keep private manifests and metrics out of Git. Only use reviewed public seeds.
A text outcome means get_page returned a body. It does not guarantee relevance.
In particular, archives are counted separately. No Firecrawl credentials are loaded.
"""
import argparse
import collections
import concurrent.futures
import datetime
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import tempfile
import threading
import time
from urllib.parse import urlsplit, parse_qsl
from get_page_regression import call, check_content

BLOCK = {'weixin.sogou.com', 'localhost', 't.co', 'hugingface.co'}
SENSITIVE = re.compile(r'(?i)(^|/)(auth|sessions?|login|signin|logout|signout|admin|reset-password|settings|invite|oauth|account|checkout|unsubscribe|callback|password|delete|token)(/|$)')
BINARY = re.compile(r'(?i)\.(exe|msi|dmg|deb|bin|safetensors|mp[34]|rar|zip|tgz|7z|gz|iso|apk|tar|whl|dll)$')


def public(url):
    if not isinstance(url, str) or any(ch.isspace() for ch in url):
        return False
    try:
        u = urlsplit(url)
        port = u.port
    except ValueError:
        return False
    h = (u.hostname or '').rstrip('.')
    if (u.scheme not in ('http', 'https') or u.username is not None or u.password is not None
            or port is not None or h in BLOCK or '.' not in h or h.endswith(('.local', '.internal', '.localhost'))
            or '\\' in url or SENSITIVE.search(u.path) or BINARY.search(u.path)):
        return False
    try:
        ipaddress.ip_address(h)
        return False
    except ValueError:
        pass
    return not any(re.search('(?i)signature|token|secret|password|^sig$|^key$|api.?key|auth|session', k)
                   for k, _ in parse_qsl(u.query, keep_blank_values=True))


def key(url):
    u = urlsplit(url)
    return u._replace(netloc=u.netloc.lower(), path=u.path or '/', fragment='').geturl()


def expand(args):
    data = json.loads(args.seed.read_text(encoding='utf8'))
    cases = data['cases']
    if args.until < args.since or args.per_host < 1:
        raise ValueError('A valid time range and a positive per-host cap are required')
    # Original IDs join historical runs. Removing a case must not shift or reuse IDs.
    ids = [c['index'] for c in cases]
    if any(type(i) is not int or i < 1 for i in ids) or len(set(ids)) != len(ids):
        raise ValueError('Seed indices must be unique positive integers')
    last_id = max(max(ids, default=0), data.get('lastAssignedIndex', 0))
    held_out = set(data.get('excludedUrlSha256', []))
    seen = {key(c['url']) for c in cases if c.get('url')}
    by = collections.defaultdict(dict)
    tz = datetime.timezone(datetime.timedelta(hours=8))
    for line in args.log.read_text(encoding='utf8').splitlines():
        if not line.strip():
            continue
        r = json.loads(line)
        day = datetime.datetime.fromisoformat(r['ts'].replace('Z','+00:00')).astimezone(tz).date()
        if day < args.since or day > args.until or r.get('cookieNames') or r.get('cookies'):
            continue
        url = r.get('url')
        if not public(url):
            continue
        u = urlsplit(url)
        if (u.scheme != 'https' or u.query or u.fragment or key(url) in seen
                or re.search(r'[a-fA-F0-9]{40,}', u.path)):
            continue
        # Do not silently re-add rejected or quarantined URLs from the same logs.
        if held_out and any(hashlib.sha256(v.encode()).hexdigest() in held_out for v in (url, key(url))):
            continue
        by[u.hostname][key(url)] = r
    fixtures = json.loads(Path(__file__).with_name('get_page_dataset.json').read_text(encoding='utf8'))
    fixed = {key(c['url']) for c in fixtures['cases']}
    def order(r):
        return (key(r['url']) not in fixed, not r['ok'], r['via'] != 'firecrawl',
                r['via'] == 'memory-cache', r['ts'])
    queues = {h: sorted(by[h].values(), key=order)[:args.per_host] for h in sorted(by)}
    original = len(cases)
    for i in range(args.per_host):
        for host, q in queues.items():
            if len(q) <= i:
                continue
            r = q[i]
            url = r['url']
            last_id += 1
            cases.append(dict(index=last_id, round=i+1, host=host, url=url,
                              urlSha256=hashlib.sha256(url.encode()).hexdigest(), sourceTimestamp=r['ts'],
                              historicalStatus=r.get('status'), historicalOk=r['ok'],
                              historicalChars=r['totalChars'], historicalVia=r['via'], skipReason=None))
    for c in cases:
        if c.get('url') and not public(c['url']):
            c.update(url=None, skipReason='excluded by public URL filter')
    data.setdefault('originDate', data.get('date'))
    data['date'] = str(args.until)
    data.update(about='Local replay inventory. Historical metrics are observations, not expected results. '
                      'Review URLs before use. Rounds restart for the expansion.',
                hosts=len({c['host'] for c in cases}), seedCount=original, lastAssignedIndex=last_id,
                expansion=dict(since=str(args.since), until=str(args.until), maxAdditionalPerHost=args.per_host))
    # Only attach expectations to exact fixture URLs. Do not infer correct
    # content from a historical success flag or character count.
    exact = {c['url']: c for c in fixtures['cases']}
    for item in cases:
        case = exact.get(item.get('url'))
        if case and 'check' not in item:
            item['check'] = {k: case[k] for k in ('id','kind','must','minChars','titleMust','versionParts','status','mustNot','once','pages') if k in case}
    urls = collections.defaultdict(list)
    for item in cases:
        if item.get('url'):
            urls[key(item['url'])].append(item['index'])
    checks = [item for item in cases if item.get('url') and item.get('check')]
    overlap = sum(item['url'] in exact for item in checks)
    data['coverage'] = dict(runnable=sum(map(len, urls.values())), checks=len(checks),
                            fixedSuiteOverlap=overlap, additionalChecks=len(checks)-overlap,
                            canonicalUrls=len(urls), legacyAliases=[v for v in urls.values() if len(v)>1])
    if args.output.resolve() in (args.seed.resolve(),args.log.resolve()):
        raise ValueError('Use a separate output file')
    with args.output.open('x', encoding='utf8') as dest:
        dest.write(json.dumps(data, ensure_ascii=False, indent=2)+'\n')
    print('seed', original, 'added', len(cases)-original, 'hosts', data['hosts'],
          'runnable', sum(bool(c.get('url')) for c in cases))


def measure(r):
    text = r.get('content') or ''
    status = r.get('statusCode')
    error = r.get('error') or ''
    kind = ('http' if status and status >= 400 else 'timeout' if re.search('time[d ]?out|timed out',error,re.I)
            else 'blocked' if 'Blocked:' in error else 'quality' if 'quality' in error.lower()
            else 'error' if error else 'file' if not text and r.get('localPath')
            else 'empty' if not text else 'archive' if r.get('via')=='wayback' else 'text')
    return dict(kind=kind, status=status, via=r.get('via'), chars=r.get('totalLength',len(text)),
                digest=hashlib.sha256(text.encode()).hexdigest() if text else None)


def verify(check, result):
    if not check:
        return None
    # A timeout or an authentication failure must not pass a missing-page test.
    if "status" in check and result.get("statusCode") != check["status"]:
        return False
    if check_content(check, result):
        return False
    text = result.get("content") or ""
    return (not any(s in text for s in check.get("mustNot", []))
            and all(text.count(s) == 1 for s in check.get("once", []))
            and ("pages" not in check or result.get("pageCount") == check["pages"]))


def run(args):
    data = json.loads(args.manifest.read_text(encoding='utf8'))
    pending = collections.defaultdict(list)
    for c in data['cases']:
        if c.get('url') and public(c['url']):
            pending[urlsplit(c['url']).hostname].append(c)
    gap = max(3, data.get('minHostGapSeconds', 3))
    with tempfile.TemporaryDirectory(prefix='advent-replay-',ignore_cleanup_errors=True) as root:
        env = {k:v for k,v in os.environ.items() if k.upper() in {
            'PATH','SYSTEMROOT','WINDIR','USERPROFILE','PROGRAMFILES','PROGRAMFILES(X86)',
            'PROXY_URL','ADVENT_BROWSER_PATH','ADVENT_LOCAL_BROWSER','DIRECT_DOMAINS','USE_PROXY',
            'SYSTEMDRIVE','COMSPEC','LANG','LC_ALL','CURL_IMPERSONATE_PATH'}}
        env.update(TMP=root,TEMP=root,TMPDIR=root,XDG_CACHE_HOME=root,LOCALAPPDATA=root)
        lock = threading.Lock()
        last = {}
        count = 0
        def one(c):
            nonlocal count
            host = urlsplit(c['url']).hostname
            time.sleep(max(0, gap - (time.monotonic()-last.get(host,-gap))))
            start = last[host] = time.monotonic()
            result = call(str(args.binary.resolve()),env,c['url'])
            row = dict(index=c['index'], elapsedMs=round(1000*(time.monotonic()-start)),
                       checkPassed=verify(c.get('check'),result), **measure(result))
            with lock:
                f.write(json.dumps(row)+'\n')
                f.flush()
                count += 1
                if count % 50 == 0:
                    print(count, 'complete', flush=True)
        with args.output.open('x',encoding='utf8') as f, concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            # Every round has at most one URL per host, including across worker threads.
            while pending:
                batch = [q.pop(0) for q in pending.values()]
                list(pool.map(one,batch))
                pending = {h:q for h,q in pending.items() if q}
        print(count,'total')


def compare(args):
    """Paired outcomes only; preserve first-pass failures even if retries succeed."""
    manifest = json.loads(args.manifest.read_text(encoding="utf8"))
    indices = {c['index'] for c in manifest['cases'] if c.get('url') and public(c['url'])}

    def read_metrics(path):
        rows = {}
        for line in path.read_text(encoding="utf8").splitlines():
            row = json.loads(line)
            idx = row["index"]
            if idx in rows or idx not in indices:
                raise ValueError(f"unexpected or duplicate index {idx}")
            rows[idx] = row
        if rows.keys() != indices:
            raise ValueError(f"{path.name}: {len(indices - rows.keys())} results missing")
        return rows

    before, after = read_metrics(args.before), read_metrics(args.after)
    counts = collections.Counter()
    with args.output.open("x", encoding="utf8") as dest:
        for c in manifest["cases"]:
            i = c['index']
            if i not in indices:
                state = 'excluded'
            else:
                a, b = before[i], after[i]
                if a["kind"] == "text" and b["kind"] == "text":
                    state = 'same' if a["digest"] == b["digest"] else 'changed'
                elif b["kind"] == "text":
                    state = 'gained'
                elif a["kind"] == "text":
                    state = 'lost'
                else:
                    state = 'neither'
            counts[state] += 1
            record = dict(index=i, host=c["host"], state=state, before=before.get(i), after=after.get(i))
            dest.write(json.dumps(record, ensure_ascii=False) + "\n")
    print(json.dumps(dict(counts), sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='cmd', required=True)
    add = commands.add_parser('expand')
    for name in ('seed','log','output'):
        add.add_argument(name,type=Path)
    add.add_argument('--since',type=datetime.date.fromisoformat,required=True)
    add.add_argument('--until',type=datetime.date.fromisoformat,default=datetime.date.today())
    add.add_argument('--per-host',type=int,default=6)
    test = commands.add_parser('run')
    for name in ('manifest','binary','output'):
        test.add_argument(name,type=Path)
    test.add_argument('--jobs',type=int,choices=range(1,9),default=1)
    diff = commands.add_parser('compare')
    for name in ('manifest','before','after','output'):
        diff.add_argument(name,type=Path)
    args = parser.parse_args()
    {'expand':expand, 'run':run, 'compare':compare}[args.cmd](args)
