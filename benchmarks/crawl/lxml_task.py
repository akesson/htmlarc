"""lxml over the crawl files: lxml_task.py TASK DATA_DIR. Raw page bytes, so lxml applies its own charset handling."""
import glob, json, multiprocessing as mp, os, struct, sys, time, zlib
import lxml.html
from lxml import etree
from lxml.cssselect import CSSSelector
task, base = sys.argv[1:3]
mode, css, attr = (task.split("|") + [""])[:3]  # "count|CSS" or "attr|CSS|name"
files = sorted(glob.glob(base + "/warc/*.warc.gz"))
idx = list(struct.iter_unpack("<QQQ", open(base + "/pages.idx", "rb").read()))
def chunk(r):
    fds, sel = {}, CSSSelector(css)
    cnt = etree.XPath(f"count({sel.path})")
    out, n, pages, fail = [], 0, 0, 0
    for i in range(*r):
        f, off, ln = idx[i]
        if f not in fds: fds[f] = os.open(files[f], os.O_RDONLY)
        rec = zlib.decompress(os.pread(fds[f], ln, off), 31)
        html = rec.split(b"\r\n\r\n", 2)[2]
        try:
            tree = lxml.html.fromstring(html)
        except Exception:
            fail += 1
            continue
        if mode == "count": c = int(cnt(tree))
        else:
            hits = [e.get(attr) for e in sel(tree)]
            c = len(hits)
            if c: out.append((i, hits))
        n += c; pages += c > 0
    for fd in fds.values(): os.close(fd)
    return out, n, pages, fail
if __name__ == "__main__":
    w = os.cpu_count(); step = 200
    jobs = [(i, min(i + step, len(idx))) for i in range(0, len(idx), step)]
    t = time.perf_counter()
    with mp.get_context("fork").Pool(w) as p: r = p.map(chunk, jobs, chunksize=1)
    s = time.perf_counter() - t
    print(json.dumps(dict(secs=s, matches=sum(x[1] for x in r), pages=sum(x[2] for x in r), failed=sum(x[3] for x in r))))
