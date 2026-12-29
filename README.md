# htmlarc

htmlarc packs a corpus of HTML into one file of pre-parsed DOMs. You parse once, when you
build the archive. Every CSS query after that runs on the stored DOMs, without parsing the
HTML again. It is a Rust library with Python bindings and a command-line tool.

## Why use it

Use htmlarc when you ask the same HTML more than one question: exploring a crawl, re-running
an extraction as your rules change, or auditing a site after you've saved it.

Asking 20 different CSS questions about 833,000 Common Crawl pages, htmlarc 0.2.2 against
lxml 6.1.3, both on all 14 cores of an Apple M4 Pro:

| | lxml | htmlarc |
|---|---:|---:|
| Build the archive | none | 2 min 4 s |
| Ask 20 questions | 25 min 22 s | 3 min 46 s |
| **Total** | **25 min 22 s** | **5 min 50 s** |

lxml has to parse the pages again for each question. htmlarc is ahead from the second one. If
you have a single question, lxml is faster.

With the archive built, one question about 34,000 pages is 5 to 10 times faster than lxml when
the files have to come from disk, and 9 to 71 times faster when they are cached. The
[full results](benchmarks/crawl/README.md) include the Rust library scraper, the method and the
scripts.

One archive also replaces hundreds of thousands of small files, which are slow to traverse.

## Install

```sh
pip install htmlarc              # CPython 3.10+; Linux, macOS and Windows wheels
cargo install htmlarc --locked   # command line; Rust 1.96+ and a C compiler
```

[GitHub releases](https://github.com/akesson/htmlarc/releases) have prebuilt `htmlarc` and
`htmlarc-convert` binaries for Linux and macOS.

## Quick start

```python
import htmlarc

pages = [("page-1", "<h1>Hi</h1><a href='/next'>next</a>")]  # any (key, html) pairs

with htmlarc.ArchiveBuilder("pages.htmlarc") as builder:
    for key, html in pages:
        builder.add(key, html)

archive = htmlarc.open("pages.htmlarc")
archive["page-1"].select_first("h1").text              # one document
archive.scan_count("a[href]")                          # every document, all cores
archive.scan_table("a[href]", text=True, attrs=["href"])  # Arrow: polars, pyarrow, DuckDB
```

The [Python guide](crates/htmlarc-py/README.md) covers the full API, and the
[recipes](examples/python/README.md) use real Common Crawl and Wiktionary data.

From the shell, a source is an archive, an `.html` file or a directory of them:

```sh
htmlarc pack ./pages -o pages.htmlarc
htmlarc list pages.htmlarc -i 'css: section > h1'   # documents that match
htmlarc diff old.htmlarc new.htmlarc                # documents that changed
```

`htmlarc probe` shows how a corpus is structured. You pick elements with CSS selectors. It
skips the levels you didn't pick and merges the matching structure of all documents into one
tree with counts. Over 9,570 Wiktionary pages, that is a 28-line tree in 0.17 s. It starts:

```console
$ htmlarc probe wiktionary.htmlarc -p 'section, h1, h2, h3, h4, ol, ul, table, dl => CssTerse'
ᵃh1⁹⁵⁷⁰
ᵃsection¹¹⁰⁰⁷
  ᵇh2¹⁰⁹³⁷
  ᵇsection²²⁷⁸⁶
    ᶜh3²²⁷⁸⁶
    ᶜol⁹³⁴⁷
```

The letter is the depth and the number is the count. Add `@words` after the format
(`CssTerse@words`) to list the documents behind each line.

`htmlarc-convert` builds archives from Kiwix ZIM files, WARC crawls and directories, and
decodes legacy charsets on the way in:

```sh
htmlarc-convert convert crawl.warc.gz crawl.htmlarc
```

## How it works

- **Flat DOM.** Each document is an array of fixed-size node records that link to each other
  by index. Tag, class and attribute names are stored once in side tables.
- **Memory-mapped.** Opening an archive maps the file. Queries read the records in place
  through [rkyv], with no per-node deserialization.
- **Lazy text.** Text is zstd-compressed in blocks of about 16 KiB, decompressed when a query
  reads it. A query that only matches or counts elements decompresses none.
- **CSS3 selectors.** The engine supports combinators, `:has()`, `:not()`, `nth-*` and the
  attribute operators.

The [design decisions](docs/decisions) explain the format in detail.

## Limitations

- **Not the original bytes.** `to_html()` rebuilds HTML from the DOM. Keep your source files
  if you need exact copies.
- **Not a browser's parser.** Tokenization follows the WHATWG spec ([html5gum]), but tree
  building recovers from broken markup with its own rules, without the adoption-agency or
  foster-parenting steps. On messy pages, match counts can differ from other parsers, by 1–2%
  against lxml on Common Crawl.
- **Per-document limits.** Documents beyond about 16.7M nodes, 8,192 levels of nesting or the
  side-table limits are rejected. That was 11 of 2,036,318 Common Crawl pages.
- **Python is read-only and takes `str`.** You decode bytes yourself, and there is no DOM
  editing or XPath. Editing works from Rust.
- **One machine.** There is no distributed mode and no full-text search.
- **Takes disk space.** Those 833,000 pages are 28 GB as `.warc.gz` and 67 GB as an archive.
  Archives of many small pages can be larger than their plain HTML.

## Compatibility and archive safety

Versions 0.1.x and 0.2.x read and write **format v12**, on 64-bit little-endian platforms.
Minor releases before 1.0 may change the format or the API, and there is no migration tool,
so keep your source HTML.

Treat archives as trusted local data: validation is not a sandbox for hostile files. Use one
writer per archive, and don't truncate or replace a file while readers have it mapped. An
interrupted append is recovered, but that doesn't cover storage corruption or power loss.

## Development

[docs/development.md](docs/development.md) covers the workspace layout, tests, git hooks and
the measurement corpus.

## License and support

htmlarc is dual-licensed: [AGPL-3.0](LICENSE), or a [commercial license](COMMERCIAL.md) for
closed-source and SaaS use without the AGPL's obligations. Test fixtures are Wiktionary pages
under CC BY-SA (see [NOTICE](NOTICE)).

There is no free support or roadmap. I'm available for paid contract work to extend,
integrate or maintain it: [@akesson](https://github.com/akesson).

[rkyv]: https://rkyv.org
[html5gum]: https://github.com/untitaker/html5gum
