"""htmlarc over the archive: htmlarc_task.py TASK DATA_DIR."""
import json, sys, time, htmlarc
mode, css, attr = (sys.argv[1].split("|") + [""])[:3]
t = time.perf_counter()
a = htmlarc.open(sys.argv[2] + "/pages.htmlarc")
r = a.scan_count(css) if mode == "count" else [(k, v) for k, v in a.scan_attr(css, attr) if v]
s = time.perf_counter() - t
print(json.dumps(dict(secs=s, matches=r if mode == "count" else sum(len(v) for _, v in r), pages=None if mode == "count" else len(r), failed=0)))
