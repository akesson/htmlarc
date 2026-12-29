# scraper against htmlarc, in Rust

Three selectors (`a[href]`, `h1, h2, h3`, `table tr td:first-child`) over 5,000 Common Crawl
pages (417 MB of HTML) and 9,567 Wiktionary pages (52 MB). Measured on 2026-12-27 on an Apple
M4 Pro (14 cores, 48 GB) with htmlarc 0.2.1 from crates.io and scraper 0.29.

| Task | cc scraper | cc htmlarc | cc | wikt scraper | wikt htmlarc | wikt |
|---|---:|---:|---:|---:|---:|---:|
| Parse once and extract, 1 core | 2.87 s | 1.42 s | 2.0× | 537 ms | 301 ms | 1.8× |
| Extract again, 14 cores | 313 ms | 18.9 ms | 17× | 63.7 ms | 5.5 ms | 12× |
| Count again, 14 cores | 316 ms | 5.6 ms | 56× | 62.8 ms | 2.3 ms | 27× |
| Count again, 14 cores, mimalloc | 284 ms | 5.4 ms | 52× | 52.0 ms | 2.1 ms | 25× |
| Count, scraper's trees in memory, 14 cores | 19.8 ms | 5.6 ms | 3.5× | 4.7 ms | 2.3 ms | 2.0× |

Medians of 9 runs, or 3 for the one-core row, one process per run. Raw runs are in
[results.tsv](results.tsv), where `sys` is the system allocator and `mi` is mimalloc.

- scraper gets its HTML from RAM, and loading it is not timed. The archive is in the filesystem
  cache, and opening it is timed.
- Building the archive takes 1.97 s (cc) and 0.43 s (wikt) on one core.
- Match counts are equal on Wiktionary and differ by up to 0.5% on Common Crawl.

- Peak memory on Common Crawl: 3.2 GB with scraper's trees in memory, 1.0 GB when scraper parses
  for each question, 0.2 GB for htmlarc. The first two include 0.4 GB of HTML.

For archives that are not cached or do not fit in memory, see the
[crawl benchmark](../crawl/README.md).

## Run it

Get the pages with [`extract.py`](../python-compare/extract.py), then:

```sh
mkdir data
python pkl2bin.py ../python-compare/data/cc.pkl data/cc.bin
cargo build --release --locked         # --features mimalloc for the mimalloc rows
target/release/rustbench cc build 1
target/release/rustbench cc arc-count 14
target/release/rustbench cc scraper-count 14
```

The other modes are `arc-extract`, `scraper-extract`, `htmlarc-extract` (parses, no archive)
and `live-count` (scraper's trees in memory).
