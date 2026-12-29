# Asking questions about a crawl: lxml, scraper and htmlarc

How long it takes to answer a CSS question about Common Crawl pages, starting from the
`.warc.gz` files (lxml, scraper) or from an archive built from them (htmlarc). Measured on
2026-12-28 and 29 on an Apple M4 Pro (14 cores, 48 GB, macOS 27.3) with the code of
[#143](https://github.com/akesson/htmlarc/pull/143), lxml 6.1.3, CPython 3.12 and scraper 0.29.
Every tool uses all cores. Raw timings are in [results.json](results.json).

## 20 questions, 24 files, 833,006 pages

| | lxml | htmlarc |
|---|---:|---:|
| Convert | none | 124 s |
| 20 questions | 1,522 s | 226 s |
| **Total** | **1,522 s** | **350 s** |

One run each. The 67 GB archive does not fit in memory. The 28 GB of crawl files do, so after
its first question lxml no longer waits for the disk.

## One question, 24 files, unread

| Question | lxml | scraper | htmlarc, Python | htmlarc, Rust |
|---|---:|---:|---:|---:|
| Links to PDFs | 87.5 s | 91.1 s | 10.9 s | 11.8 s |
| All links | 91.7 s | 90.4 s | 30.6 s | 12.6 s |
| Images without alt | 82.1 s | 85.7 s | 10.6 s | 10.9 s |

Mean of two runs. The Rust column was measured a day after the others. All links takes longer
from Python because 119 million of them become Python strings.

## One question, one file, 34,464 pages

| Question | File | lxml | scraper | htmlarc |
|---|---|---:|---:|---:|
| Links to PDFs | unread | 3.35 s | 3.36 s | 0.342 s |
| | cached | 2.98 s | 3.21 s | 0.046 s |
| All links | unread | 3.28 s | 3.34 s | 0.612 s |
| | cached | 2.95 s | 3.09 s | 0.338 s |
| Images without alt | unread | 3.15 s | 3.48 s | 0.339 s |
| | cached | 2.85 s | 3.15 s | 0.040 s |

Median of three runs, tools interleaved. Converting this file takes 4.5 s. lxml and scraper
were about 10% slower in a run the day before.

## How it is measured

- "Unread" files are evicted from the page cache first, and the eviction is checked. "Cached"
  files are read once in full.
- Each question runs in a new process. The time covers opening the files, matching and
  collecting the values, but not starting Python or importing modules.
- lxml and scraper get the position of every page from an index built beforehand
  (`index.py`), so finding the pages is not part of their time. This favours them.
- lxml runs in 14 processes on the raw page bytes. scraper runs on 14 threads with mimalloc
  and treats all pages as UTF-8.
- Match counts differ because the parsers repair broken HTML differently. On 24 files, link
  counts agree within 0.3%. For images without alt, lxml finds 1% fewer than htmlarc and
  scraper 5% fewer. lxml fails on 2,441 pages, and 10 do not fit htmlarc's per-document limits.

## Run it

```sh
mkdir -p data/warc                    # about 1.1 GB per file
head -1 files.txt | while read -r path; do
  curl -f -o "data/warc/$(basename "$path")" "https://data.commoncrawl.org/$path"
done
htmlarc-convert convert --format warc data/warc data/pages.htmlarc
pip install htmlarc lxml==6.1.3 cssselect
(cd scraper && cargo build --release --locked)
python index.py data
(cd htmlarc && cargo build --release --locked)
htmlarc/target/release/htmlarc-task 'attr|a[href]|href' data   # from Rust
python bench.py data 3                # add --session for the 20 questions
```

`files.txt` lists all 24 files. `bench.py` runs on macOS only.
