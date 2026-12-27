# Development

## Workspace layout

```
crates/
  htmlarc-dom/      flat, rkyv-archivable HTML DOM + parser + CSS3 selector engine
  htmlarc-archive/  the single-file .htmlarc archive (build / open / query / diff)
cli/
  htmlarc/          the `htmlarc` binary (pack / list / probe / diff)
  htmlarc-convert/  converts ZIM / WARC / a directory of HTML into a .htmlarc archive
benchmarks/
  python-compare/   BeautifulSoup vs lxml vs htmlarc-py benchmark + writeup
corpus/             local-only measurement corpus, gitignored (see below)
```

## Building & testing

Maintainers: see [the release guide](releasing.md) for package builds,
platform coverage, publishing setup, and release rehearsals.

```sh
cargo build --workspace
cargo nextest run            # tests use cargo-nextest (process-per-test)
```

Tests are run with [cargo-nextest]. Some snapshot tests use insta's `glob!` over the same
fixtures and rely on nextest's process-per-test isolation; running them with the default
`cargo test` (in-process threads) can produce spurious failures.

### Git hooks (one-time setup)

This repo ships git hooks in `.githooks/` that mirror the CI checks: `pre-commit` runs
`cargo fmt --check` + clippy, and `pre-push` additionally runs the test suite (nextest).
Git does **not** pick them up automatically — activate them once per clone with:

```sh
make setup
```

The other `make` targets mirror the CI jobs so you can reproduce a failure locally:
`make fmt`, `make lint`, `make test`, `make bench`, or `make ci` for all of them. Run
`make` to list them.

## Measurement corpus

The size and throughput numbers in [`docs/decisions/`](decisions) are measured against a
local-only corpus, by convention at `corpus/` in the workspace root (gitignored, ~70 GB):

```
corpus/
  cc_000.warc.gz … cc_059.warc.gz   Common Crawl segments — general web HTML
  wiktionary_co.zim                 small wiki corpus (~9.5 k docs), fast iteration
  wiktionary_en_all_nopic_*.zim     large wiki corpus (~8.9 M docs, 8.5 GB)
```

None of it is committed or redistributable, and nothing in the code hardcodes these paths —
every tool takes the source as an argument, so the corpus can live anywhere:

```sh
# Paths are relative to where you invoke cargo:
cargo run -p htmlarc-convert -- stats corpus/cc_000.warc.gz

# nextest runs tests with the crate dir as cwd, so SPIKE_INPUT must be absolute:
SPIKE_INPUT="$PWD/corpus/cc_000.warc.gz" SPIKE_LIMIT=200 \
  cargo nextest run -p htmlarc-convert --run-ignored all -E 'test(framing_spike)'
```

This is **not** test data: the test suite and benches never touch it. Unit and snapshot tests
use the committed fixtures under `crates/htmlarc-dom/src/**` and `cli/htmlarc/src/testdata/`,
and the one ignored e2e test in `htmlarc-convert` uses a ~41 KB ZIM fetched on demand by
[`cli/htmlarc-convert/fetch-testdata.sh`](../cli/htmlarc-convert/fetch-testdata.sh).

## Library example

A runnable, end-to-end example of using htmlarc as a library — the same **step-wise reduction**
that powers a Wiktionary pipeline (raw MediaWiki page → cleaned `<head>` → article content only),
with a `.htmlarc` archive as the checkpoint between each pass:

```sh
cargo run -p htmlarc-archive --example wiktionary
```

It parses real Swedish Wiktionary pages, mutates each DOM (strip chrome, lift the article body),
re-packs each stage into its own archive, then reopens the result zero-copy and CSS-queries the
definitions out — printing the size shrink at every step. See
[`crates/htmlarc-archive/examples/wiktionary.rs`](../crates/htmlarc-archive/examples/wiktionary.rs).

[cargo-nextest]: https://nexte.st
