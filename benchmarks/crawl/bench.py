"""bench.py DATA_DIR ROUNDS: time lxml, scraper and htmlarc on the files in DATA_DIR. See README.md.

    bench.py one 3                one question at a time, unread and cached
    bench.py all 1 --session      20 questions in a row, lxml and htmlarc

Every measurement is a fresh process. macOS only: other systems evict files differently.
"""
import ctypes, glob, json, mmap, os, statistics, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
TASKS = {
    "links to PDFs": 'attr|a[href$=".pdf"]|href',
    "all links": "attr|a[href]|href",
    "images without alt": "count|img:not([alt])",
}
SESSION = [
    "count|img:not([alt])", 'attr|a[href$=".pdf"]|href', "count|img", 'count|script[type="application/ld+json"]',
    "count|iframe", "count|h1", "count|h1, h2, h3", 'attr|link[rel="canonical"]|href',
    'attr|meta[name="description"]|content', 'attr|meta[property="og:title"]|content', "count|form",
    'count|input[type="password"]', "attr|html[lang]|lang", "count|table", "count|table table",
    'count|a[target="_blank"]', "count|video", 'attr|meta[name="generator"]|content', "count|a[href] > img",
    "attr|script[src]|src",
]
COMMANDS = {
    "lxml": [sys.executable, HERE + "/lxml_task.py"],
    "scraper": [HERE + "/scraper/target/release/scraper-task"],
    "htmlarc": [sys.executable, HERE + "/htmlarc_task.py"],
}

libc = ctypes.CDLL(None, use_errno=True)
libc.mmap.restype = ctypes.c_void_p
libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
libc.msync.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int]
libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p]
libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]


def evict(path):
    """Drop a file from the page cache with msync(MS_INVALIDATE), and check that it is gone."""
    size = os.path.getsize(path)
    fd = os.open(path, os.O_RDONLY)
    addr = libc.mmap(None, size, mmap.PROT_READ, mmap.MAP_SHARED, fd, 0)
    libc.msync(addr, size, 0x0002)
    resident = (ctypes.c_ubyte * ((size + mmap.PAGESIZE - 1) // mmap.PAGESIZE))()
    assert libc.mincore(addr, size, resident) == 0
    libc.munmap(addr, size)
    os.close(fd)
    share = sum(b & 1 for b in resident) / len(resident)
    assert share < 0.01, f"{path} is still {share:.0%} cached"


def cache(path):
    with open(path, "rb", buffering=0) as f:
        while f.read(8 << 20):
            pass


def run(tool, task, data, prepare=None):
    inputs = [data + "/pages.htmlarc"] if tool == "htmlarc" else glob.glob(data + "/warc/*.warc.gz")
    for path in inputs if prepare else []:
        prepare(path)
    result = json.loads(subprocess.check_output([*COMMANDS[tool], task, data]))
    print(f"{tool:8} {result['secs']:8.3f} s  {result['matches']:>11,} matches  {task}", flush=True)
    return result["secs"]


if __name__ == "__main__":
    data, rounds = sys.argv[1], int(sys.argv[2])
    if "--session" in sys.argv:
        for _ in range(rounds):
            for tool in ("htmlarc", "lxml"):
                total = sum(run(tool, task, data, evict if i == 0 else None) for i, task in enumerate(SESSION))
                print(f"== {tool}: {total:.1f} s for {len(SESSION)} questions")
    else:
        for name, task in TASKS.items():
            for state, prepare in (("unread", evict), ("cached", cache)):
                secs = {tool: [] for tool in COMMANDS}
                for _ in range(rounds):
                    for tool in COMMANDS:
                        secs[tool].append(run(tool, task, data, prepare))
                print(f"== {name}, {state}:", {t: round(statistics.median(s), 3) for t, s in secs.items()})
