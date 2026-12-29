"""index.py DATA_DIR: write DATA_DIR/pages.idx, the offsets of the HTML responses the converter keeps
(same filter, same order, same de-duplication), so lxml and scraper can read pages in parallel."""
import glob, mmap, multiprocessing as mp, struct, sys, zlib
files = sorted(glob.glob(sys.argv[1] + "/warc/*.warc.gz"))
def scan(fi):
    out = []
    with open(files[fi], "rb") as f:
        m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
        pos, n = 0, len(m)
        while pos < n:
            d, parts, p = zlib.decompressobj(31), [], pos
            while not d.eof and p < n:
                c = m[p:p + 32768]; parts.append(d.decompress(c)); p += len(c)
            end = p - len(d.unused_data)
            rec = b"".join(parts)
            h, _, block = rec.partition(b"\r\n\r\n")
            hl = h.split(b"\r\n")
            get = lambda k: next((l.split(b":", 1)[1].strip() for l in hl if l.lower().startswith(k)), b"")
            if get(b"warc-type:").lower() == b"response":
                http, sep, _ = block.partition(b"\r\n\r\n")
                uri = get(b"warc-target-uri:")
                if sep and uri and any(l.lower().startswith(b"content-type:") and b"text/html" in l.lower() for l in http.split(b"\n")):
                    out.append((uri, fi, pos, end - pos))
            pos = end
    return out
if __name__ == "__main__":
    with mp.get_context("fork").Pool(12) as p: r = p.map(scan, range(len(files)), chunksize=1)
    seen, n = set(), 0
    with open(sys.argv[1] + "/pages.idx", "wb") as o:
        for part in r:
            for uri, fi, off, ln in part:
                if uri in seen: continue
                seen.add(uri); n += 1; o.write(struct.pack("<QQQ", fi, off, ln))
    print("indexed", n, "pages; duplicates", sum(map(len, r)) - n)
