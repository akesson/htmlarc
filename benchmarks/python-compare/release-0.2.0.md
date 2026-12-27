# htmlarc 0.2.0 measurements (format v12)

Measured 2026-12-27 with the htmlarc **0.2.0 wheel from PyPI**, lxml 6.1.3, cssselect 1.5.0,
BeautifulSoup 4.15.0, pyarrow 25.0.1 and CPython 3.12.13 on an Apple M4 Pro (14 logical CPUs,
48 GB, macOS 27.3.1, mains power). Each cell is the median of three separate processes, in
seconds. Raw runs, hashes and counts are in [release-0.2.0.json](release-0.2.0.json).

The inputs hash-match the [`17dafb2` run](main-17dafb2.md), and the archives are byte-identical
to that run's. That report explains each workflow; this one replaces its numbers.

| Corpus | Documents | HTML (UTF-8) | Archive | Build, 1 core |
|---|---:|---:|---:|---:|
| Common Crawl (`cc_000`, first 5,000 HTML 200s) | 5,000 | 417.4 MB | 277.4 MB | 1.94 |
| Corsican Wiktionary | 9,567 | 52.3 MB | 68.5 MB | 0.422 |

## htmlarc against lxml, same core count, warm cache

Three selectors: `a[href]`, `h1, h2, h3` and `table tr td:first-child`. lxml parses the HTML
from RAM every time. On 14 cores it uses 14 forked processes, and htmlarc uses 14 threads.
htmlarc times include opening the archive.

| Task | Cores | cc lxml | cc htmlarc | cc | wikt lxml | wikt htmlarc | wikt |
|---|---:|---:|---:|---:|---:|---:|---:|
| Parse once and extract | 1 | 2.90 | 1.46 | 2.0× | 0.610 | 0.325 | 1.9× |
| Extract again, Python loop | 1 | 2.90 | 0.199 | 15× | 0.610 | 0.059 | 10× |
| Extract again, `scan_*` | 14 | 0.417 | 0.071 | 5.9× | 0.114 | 0.021 | 5.3× |
| Extract again, `scan_table` to pyarrow | 14 | 0.417 | 0.032 | 13× | 0.114 | 0.0118 | 9.7× |
| Count again, `select_count` loop | 1 | 2.65 | 0.048 | 55× | 0.532 | 0.020 | 27× |
| Count again, `scan_count` | 14 | 0.391 | 0.0079 | 50× | 0.116 | 0.0032 | 36× |

A new question (pages with JSON-LD, plus `http://` links) on cc, 14 cores: lxml
0.372, htmlarc 0.0065, 57×.

BeautifulSoup, parse once and extract, 1 core: 28.65 (cc), 7.08 (wikt).
Querying lxml trees already held in RAM, 1 core: 0.925 (cc), 0.171 (wikt).

## Cold cache and the compressed source

| 14 cores, archive evicted from the page cache | cc | wikt |
|---|---:|---:|
| `scan_*` extract | 0.158 | 0.047 |
| `scan_table` | 0.119 | 0.036 |
| `scan_count` | 0.076 | 0.024 |

lxml on 14 cores reading `cc.warc.gz`: 0.877 warm, 0.879 cold. Reading and
decoding that file without parsing: 0.678.

## Caveats

- **Counts differ on cc.** Links / headings / cells: htmlarc 629,227 / 35,318 / 37,481; lxml
  614,346 / 34,707 / 34,092 with 4 failed documents. Most of the gap is charset handling: the
  harness gives lxml pages re-encoded as UTF-8, which can contradict their declared charset.
  From the raw bytes lxml finds 623,428 / 35,040 / 36,726. On wikt all counts match exactly.
- **Millisecond results are noisy.** The wikt `scan_count` runs spread 28% around a
  0.0032 s median, so its ratio is approximate. Compare the `17dafb2` run's 44×.
- **Load gating.** Each phase waited for two consecutive 2-second samples with at most 18% of
  total CPU in use. Earlier runs waited for a 1-minute load average below 3. The committed
  `run_suite.py` has no gate, so quiet the machine first.

## Reproduce

Follow [README.md](README.md#reproduce), but install `htmlarc==0.2.0` from PyPI. The cc input
needs only the first 110,000,000 bytes of the first WARC file listed for CC-MAIN-2024-10, saved
as `corpus/cc_000.warc.gz`.
