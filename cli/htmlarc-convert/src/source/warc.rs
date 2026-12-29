//! WARC source: web crawl archives (e.g. Common Crawl).
//!
//! A minimal WARC/1.0 reader: it walks `response` records, extracts the `text/html` HTTP
//! bodies, and keys them by `WARC-Target-URI`. `.warc.gz` files (one gzip member per record,
//! the Common Crawl convention, but concatenated members and single-stream files are handled
//! transparently) are read through a single-member [`GzDecoder`]; plain `.warc` files are read
//! directly.
//!
//! **Lazy, bounded memory.** Pass 1 ([`WarcSource::open`]) scans every file once to count,
//! dedup, and collect a per-document *locator* — the file, the compressed offset of its gzip
//! member, and its ordinal within that member — but **discards the bodies**. The locators are
//! chunked into bundle-sized runs. Finding the next gzip member means inflating the current one,
//! so pass 1 costs as much CPU as reading the whole crawl; it therefore scans pieces of the files
//! in parallel (see [`Segment`]). [`drive_run`](WarcSource::drive_run) then re-reads only the
//! bodies of one run at a time by seeking to each member, so peak memory is bounded by a run,
//! not by the corpus. (This is the same lazy shape ZIM and directory sources already use.)

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use flate2::bufread::GzDecoder;
use htmlarc_archive::{BUNDLE_CAP, MetaSchema, MetaType, MetaValue};

use super::decode::{decode_html, find_ci, starts_with_ci};
use super::{DocSink, Source, SourceStats, drive_runs_parallel};

/// Reject a record claiming a wildly oversized body rather than trying to allocate it — a
/// corrupt length would otherwise abort the process.
const MAX_BLOCK: usize = 256 << 20;

/// Compressed bytes per pass-1 [`Segment`]. Small enough that `--limit` wastes little work and
/// one file spreads over every core, large enough that a segment holds hundreds of members.
const SEGMENT_BYTES: u64 = 8 << 20;

/// How to re-read one document's body in pass 2 without having kept it from pass 1.
///
/// `member_offset` is the byte offset at which to start reading in the (possibly compressed)
/// file; for `.gz` it is the start of the gzip member, for plain `.warc` the start of the
/// record. `in_member_ord` is the record's index within the stream decoded from that offset
/// (0 for the Common Crawl one-record-per-member layout and for plain `.warc`; non-zero only
/// when several records share one gzip member).
#[derive(Clone)]
struct Loc {
    file_idx: u32,
    member_offset: u64,
    in_member_ord: u32,
    key: String,
    /// `WARC-Date` and HTTP status, captured in pass 1 so pass 2 need not re-parse headers;
    /// they become the archive's metadata columns (ADR 0009).
    fetched: Option<String>,
    status: Option<i64>,
}

pub(crate) struct WarcSource {
    /// The WARC files, in sorted order; `Loc::file_idx` indexes this.
    files: Vec<PathBuf>,
    /// Bundle-sized runs of locators, in pass-1 order (so bundles are deterministic and
    /// identical to the eager reader's).
    runs: Vec<Vec<Loc>>,
    stats: SourceStats,
}

fn has_suffix(path: &Path, suffix: &str) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().ends_with(suffix))
        .unwrap_or(false)
}

pub(crate) fn gather_warc_files(input: &Path) -> Result<Vec<PathBuf>> {
    if input.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(input)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| has_suffix(p, ".warc") || has_suffix(p, ".warc.gz"))
            .collect();
        files.sort();
        if files.is_empty() {
            bail!("no .warc/.warc.gz files in {}", input.display());
        }
        Ok(files)
    } else {
        Ok(vec![input.to_path_buf()])
    }
}

/// One parsed WARC record (only the fields this reader needs).
struct Record {
    warc_type: String,
    target_uri: String,
    /// `WARC-Date` header verbatim (empty when absent).
    date: String,
    block: Vec<u8>,
}

/// Read one trimmed line (without the trailing CR/LF) into `buf`; `Ok(false)` at EOF.
fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> Result<bool> {
    buf.clear();
    if r.read_until(b'\n', buf)? == 0 {
        return Ok(false);
    }
    while matches!(buf.last(), Some(b'\r') | Some(b'\n')) {
        buf.pop();
    }
    Ok(true)
}

/// Read the next WARC record, or `None` at end of stream. The blank line(s) that separate
/// records are consumed by the version-line search at the top.
fn read_record<R: BufRead>(r: &mut R) -> Result<Option<Record>> {
    let mut line = Vec::new();
    loop {
        if !read_line(r, &mut line)? {
            return Ok(None);
        }
        if !line.is_empty() {
            break;
        }
    }
    if !line.starts_with(b"WARC/") {
        bail!(
            "expected a WARC record, found {:?}",
            String::from_utf8_lossy(&line)
        );
    }

    let mut content_length = 0usize;
    let mut warc_type = String::new();
    let mut target_uri = String::new();
    let mut date = String::new();
    loop {
        if !read_line(r, &mut line)? || line.is_empty() {
            break; // blank line ends the header block
        }
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        let name = String::from_utf8_lossy(&line[..colon])
            .trim()
            .to_ascii_lowercase();
        let value = String::from_utf8_lossy(&line[colon + 1..])
            .trim()
            .to_string();
        match name.as_str() {
            "content-length" => content_length = value.parse().unwrap_or(0),
            "warc-type" => warc_type = value.to_ascii_lowercase(),
            "warc-target-uri" => target_uri = value,
            "warc-date" => date = value,
            _ => {}
        }
    }

    if content_length > MAX_BLOCK {
        bail!("WARC record claims an implausible Content-Length of {content_length} bytes");
    }
    let mut block = vec![0u8; content_length];
    r.read_exact(&mut block)?;
    Ok(Some(Record {
        warc_type,
        target_uri,
        date,
        block,
    }))
}

/// The HTTP status code from a `response` record's status line (`HTTP/1.1 200 OK`), if parsable.
fn http_status(rec: &Record) -> Option<i64> {
    let line_end = find(&rec.block, b"\r\n")?;
    let line = std::str::from_utf8(&rec.block[..line_end]).ok()?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// An HTML `response` record's body, undecoded, and the `Content-Type` header naming its charset.
struct HtmlBody<'a> {
    content_type: &'a [u8],
    bytes: &'a [u8],
}

/// Extract the HTML body of a `response` record, or `None` if it is not an HTML response.
fn html_body(rec: &Record) -> Option<HtmlBody<'_>> {
    if rec.warc_type != "response" {
        return None;
    }
    let sep = find(&rec.block, b"\r\n\r\n")?;
    let content_type = rec.block[..sep].split(|&b| b == b'\n').find(|line| {
        starts_with_ci(line, b"content-type:") && find_ci(line, b"text/html").is_some()
    })?;
    Some(HtmlBody {
        content_type,
        bytes: &rec.block[sep + 4..],
    })
}

/// Walks a WARC file's records in order, tagging each with a re-read locator
/// (`member_offset`, `in_member_ord`). For `.gz` it iterates gzip members one at a time
/// (capturing each member's compressed offset via the exact-consumption guarantee that also
/// lets `MultiGzDecoder` chain members); for plain `.warc` it reads sequentially, tagging each
/// record with its byte offset.
struct RecordWalker {
    reader: BufReader<File>,
    gz: bool,
    /// The currently-decoded gzip member being drained (gz only).
    member: Option<MemberCursor>,
}

struct MemberCursor {
    offset: u64,
    cursor: Cursor<Vec<u8>>,
    next_ord: u32,
}

impl RecordWalker {
    /// Open `path` for walking from byte `start`, which must be 0 or the start of a member
    /// (`.gz`) or record (plain).
    fn open(path: &Path, gz: bool, start: u64) -> Result<Self> {
        let mut f =
            File::open(path).map_err(|e| anyhow!("could not open WARC {}: {e}", path.display()))?;
        f.seek(SeekFrom::Start(start))?;
        Ok(Self {
            reader: BufReader::new(f),
            gz,
            member: None,
        })
    }

    /// The next record with its locator coordinates, or `None` once the walk reaches a member
    /// (`.gz`) or record (plain) starting at or after `end`, or the end of the file. An error
    /// means the rest of the file is unreadable.
    fn next_record(&mut self, end: u64) -> Result<Option<(u64, u32, Record)>> {
        if self.gz {
            self.next_gz(end)
        } else {
            self.next_plain(end)
        }
    }

    fn next_plain(&mut self, end: u64) -> Result<Option<(u64, u32, Record)>> {
        let offset = self.reader.stream_position()?;
        if offset >= end {
            return Ok(None);
        }
        let rec = read_record(&mut self.reader).context("unreadable record")?;
        Ok(rec.map(|rec| (offset, 0, rec)))
    }

    fn next_gz(&mut self, end: u64) -> Result<Option<(u64, u32, Record)>> {
        loop {
            if self.member.is_none() {
                let offset = self.reader.stream_position()?;
                if offset >= end || self.reader.fill_buf()?.is_empty() {
                    return Ok(None);
                }
                let mut buf = Vec::new();
                // A single-member decoder consumes exactly this member's bytes, leaving
                // `reader` positioned at the next member's start.
                GzDecoder::new(&mut self.reader)
                    .read_to_end(&mut buf)
                    .context("unreadable gzip member")?;
                self.member = Some(MemberCursor {
                    offset,
                    cursor: Cursor::new(buf),
                    next_ord: 0,
                });
            }

            let m = self.member.as_mut().unwrap();
            if let Some(rec) = read_record(&mut m.cursor).context("unreadable record")? {
                let ord = m.next_ord;
                m.next_ord += 1;
                return Ok(Some((m.offset, ord, rec)));
            }
            // This member is drained — advance to the next one.
            self.member = None;
        }
    }
}

/// A piece of one WARC file, scanned on its own in pass 1.
///
/// Gzip members carry no length, so where a piece's first member starts can only be guessed by
/// looking for one ([`find_member`]). The guess is checked, not trusted: the scan of the piece
/// before it ends at the exact offset of the next member, and unless the two agree the piece is
/// scanned again from there. The outcome is thus always that of one front-to-back scan.
struct Segment {
    file_idx: u32,
    /// Byte range; the segment owns the members (or records) that start in it.
    start: u64,
    end: u64,
}

/// What scanning a [`Segment`] found.
struct SegmentScan {
    /// The HTML documents in file order, before key filtering and dedup.
    found: Vec<Loc>,
    /// Where the walk ended: the start of the first member past the segment, or end of file.
    next: u64,
    /// Why the walk had to stop early, if it did.
    stopped: Option<anyhow::Error>,
}

/// Cut the files into segments. Only `.gz` files are split: a plain WARC takes no inflating.
fn plan_segments(files: &[PathBuf], segment_bytes: u64) -> Vec<Segment> {
    let mut segments = Vec::new();
    for (idx, path) in files.iter().enumerate() {
        let file_idx = idx as u32;
        // A file that cannot be inspected becomes one segment, whose scan reports the error.
        let len = std::fs::metadata(path).map_or(0, |m| m.len());
        let mut start = 0;
        if has_suffix(path, ".gz") {
            while len - start > segment_bytes {
                let end = start + segment_bytes;
                segments.push(Segment {
                    file_idx,
                    start,
                    end,
                });
                start = end;
            }
        }
        segments.push(Segment {
            file_idx,
            start,
            end: u64::MAX,
        });
    }
    segments
}

/// The first offset in `from..end` that looks like the start of a gzip member holding a WARC
/// record.
fn find_member(path: &Path, from: u64, end: u64) -> Result<Option<u64>> {
    const MAGIC: [u8; 3] = [0x1f, 0x8b, 0x08]; // gzip, deflate
    let mut file = File::open(path)?;
    let mut buf = Vec::new();
    let mut pos = from;
    while pos < end {
        buf.clear();
        file.seek(SeekFrom::Start(pos))?;
        (&mut file).take(64 << 10).read_to_end(&mut buf)?;
        if buf.len() < MAGIC.len() {
            break;
        }
        for (i, window) in buf.windows(MAGIC.len()).enumerate() {
            let offset = pos + i as u64;
            if offset >= end {
                break;
            }
            if window == MAGIC {
                file.seek(SeekFrom::Start(offset))?;
                let mut head = [0u8; 5];
                let read = GzDecoder::new(BufReader::new(&mut file)).read_exact(&mut head);
                if read.is_ok() && &head == b"WARC/" {
                    return Ok(Some(offset));
                }
            }
        }
        // Overlap, so a magic number across the boundary is not missed.
        pos += (buf.len() - (MAGIC.len() - 1)) as u64;
    }
    Ok(None)
}

/// Collect the HTML documents whose member (or record) starts in `start..end`, discarding the
/// bodies. Gives up early, with a result nobody reads, once `cancel` is set.
fn scan(
    path: &Path,
    file_idx: u32,
    start: u64,
    end: u64,
    cancel: &AtomicBool,
) -> Result<SegmentScan> {
    let mut walker = RecordWalker::open(path, has_suffix(path, ".gz"), start)?;
    let mut found = Vec::new();
    let mut stopped = None;
    while !cancel.load(Ordering::Relaxed) {
        let (member_offset, in_member_ord, rec) = match walker.next_record(end) {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(e) => {
                stopped = Some(e);
                break;
            }
        };
        if html_body(&rec).is_none() || rec.target_uri.is_empty() {
            continue;
        }
        let status = http_status(&rec);
        found.push(Loc {
            file_idx,
            member_offset,
            in_member_ord,
            key: rec.target_uri,
            fetched: (!rec.date.is_empty()).then_some(rec.date),
            status,
        });
    }
    Ok(SegmentScan {
        found,
        next: walker.reader.stream_position()?,
        stopped,
    })
}

impl WarcSource {
    pub(crate) fn open(
        input: &Path,
        wordlist: Option<&HashSet<String>>,
        limit: Option<usize>,
    ) -> Result<Self> {
        Self::open_segmented(input, wordlist, limit, SEGMENT_BYTES)
    }

    fn open_segmented(
        input: &Path,
        wordlist: Option<&HashSet<String>>,
        limit: Option<usize>,
        segment_bytes: u64,
    ) -> Result<Self> {
        let files = gather_warc_files(input)?;
        let mut stats = SourceStats::default();
        let mut seen: HashSet<String> = HashSet::new();
        let mut locs: Vec<Loc> = Vec::new();
        let limit = limit.unwrap_or(usize::MAX);

        // Pass 1: scan the files once, recording a locator per selected document. Segments are
        // scanned in parallel but taken in here in file order, so which documents are selected,
        // and the bundles they land in, do not depend on the thread count or segment size.
        let segments = plan_segments(&files, segment_bytes);
        let cancel = AtomicBool::new(false);
        let mut failed = None;
        // Where the front-to-back scan of the current file stands; `None` if the rest of the
        // file is unreadable.
        let mut at = Some(0);
        let mut taken = 0;
        drive_runs_parallel(
            0..segments.len(),
            |i| -> Result<Option<(u64, SegmentScan)>> {
                let seg = &segments[i];
                let path = &files[seg.file_idx as usize];
                let start = match seg.start {
                    0 => Some(0),
                    from if cancel.load(Ordering::Relaxed) => Some(from),
                    from => find_member(path, from, seg.end)?,
                };
                start
                    .map(|start| Ok((start, scan(path, seg.file_idx, start, seg.end, &cancel)?)))
                    .transpose()
            },
            |guess| {
                let seg = &segments[taken];
                taken += 1;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if seg.start == 0 {
                    at = Some(0);
                }
                // Nothing to take from an unreadable rest, or a segment inside one long member.
                let Some(from) = at.filter(|&at| at < seg.end) else {
                    return;
                };
                let scanned = match guess {
                    Ok(Some((start, scanned))) if start == from => Ok(scanned),
                    Err(e) if seg.start == 0 => Err(e),
                    _ => scan(
                        &files[seg.file_idx as usize],
                        seg.file_idx,
                        from,
                        seg.end,
                        &cancel,
                    ),
                };
                let scanned = match scanned {
                    Ok(scanned) => scanned,
                    Err(e) => {
                        failed = Some(e);
                        cancel.store(true, Ordering::Relaxed);
                        return;
                    }
                };
                at = Some(scanned.next);
                for loc in scanned.found {
                    if locs.len() >= limit {
                        break;
                    }
                    if let Some(set) = wordlist
                        && !set.contains(&loc.key)
                    {
                        stats.ignored += 1;
                    } else if !seen.insert(loc.key.clone()) {
                        stats.collapsed += 1;
                    } else {
                        locs.push(loc);
                    }
                }
                if locs.len() >= limit {
                    cancel.store(true, Ordering::Relaxed);
                } else if let Some(e) = scanned.stopped {
                    // A truncated or corrupt tail ends the file, not the conversion.
                    eprintln!("warc: stopping at an {e:#}");
                    at = None;
                }
            },
        );
        if let Some(e) = failed {
            return Err(e);
        }

        stats.prepared = locs.len();
        let runs = locs
            .chunks(BUNDLE_CAP)
            .map(|c| c.to_vec())
            .collect::<Vec<_>>();
        Ok(Self { files, runs, stats })
    }
}

/// Read the body for one locator: seek to its member, decode just that member (for `.gz`),
/// skip to the recorded ordinal, and return the HTML body. `Ok(None)` if the record can no
/// longer be read as HTML at the recorded position.
fn read_body(file: &mut File, gz: bool, loc: &Loc) -> Result<Option<String>> {
    file.seek(SeekFrom::Start(loc.member_offset))?;
    if gz {
        let mut buf = Vec::new();
        {
            let mut dec = GzDecoder::new(BufReader::new(&mut *file));
            dec.read_to_end(&mut buf)?;
        }
        read_nth_body(&mut Cursor::new(buf), loc.in_member_ord)
    } else {
        read_nth_body(&mut BufReader::new(&mut *file), loc.in_member_ord)
    }
}

/// Skip `ord` records, then return the next record's HTML body (or `None` if it ran out or the
/// record is not an HTML response).
fn read_nth_body<R: BufRead>(r: &mut R, ord: u32) -> Result<Option<String>> {
    for _ in 0..ord {
        if read_record(r)?.is_none() {
            return Ok(None);
        }
    }
    Ok(match read_record(r)? {
        Some(rec) => html_body(&rec).map(|body| {
            decode_html(body.bytes, Some(body.content_type), Some(&rec.target_uri)).into_owned()
        }),
        None => None,
    })
}

impl Source for WarcSource {
    fn run_count(&self) -> usize {
        self.runs.len()
    }

    fn drive_run(&self, rank: usize, sink: &mut dyn DocSink) -> u32 {
        let mut read_failed = 0u32;
        let run = &self.runs[rank];
        let mut i = 0;
        // Locators within a run are in pass-1 order, so consecutive ones share a file: open
        // each file once and re-read its members in turn.
        while i < run.len() {
            let file_idx = run[i].file_idx;
            let path = &self.files[file_idx as usize];
            let gz = has_suffix(path, ".gz");
            match File::open(path) {
                Ok(mut file) => {
                    while i < run.len() && run[i].file_idx == file_idx {
                        let loc = &run[i];
                        match read_body(&mut file, gz, loc) {
                            Ok(Some(body)) => sink.accept(
                                &loc.key,
                                &body,
                                Some(vec![
                                    loc.fetched.clone().map(MetaValue::Str),
                                    loc.status.map(MetaValue::Int),
                                ]),
                            ),
                            Ok(None) => {
                                eprintln!(
                                    "warc: '{}' no longer readable at its recorded offset",
                                    loc.key
                                );
                                read_failed += 1;
                            }
                            Err(e) => {
                                eprintln!("warc: re-read failed for '{}': {e}", loc.key);
                                read_failed += 1;
                            }
                        }
                        i += 1;
                    }
                }
                Err(e) => {
                    eprintln!("could not reopen WARC {}: {e}", path.display());
                    while i < run.len() && run[i].file_idx == file_idx {
                        read_failed += 1;
                        i += 1;
                    }
                }
            }
        }
        read_failed
    }

    /// The key already is the `WARC-Target-URI`, so the columns carry what the key can't:
    /// when the page was fetched and with what HTTP status.
    fn meta_schema(&self) -> Option<MetaSchema> {
        Some(MetaSchema {
            fields: vec![
                ("fetched".to_string(), MetaType::Str),
                ("status".to_string(), MetaType::Int),
            ],
        })
    }

    fn stats(&self) -> &SourceStats {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    struct Collect(Vec<(String, String)>);
    impl DocSink for Collect {
        fn accept(&mut self, key: &str, html: &str, _meta: Option<super::super::MetaRow>) {
            self.0.push((key.to_string(), html.to_string()));
        }
    }

    /// Captures the metadata rows alongside the keys.
    struct CollectMeta(Vec<(String, Option<super::super::MetaRow>)>);
    impl DocSink for CollectMeta {
        fn accept(&mut self, key: &str, _html: &str, meta: Option<super::super::MetaRow>) {
            self.0.push((key.to_string(), meta));
        }
    }

    const DATE: &str = "2026-06-05T21:48:11Z";

    /// A minimal WARC `response` record (HTTP headers + body), trailing CRLFs as separators.
    fn record(uri: &str, body: &str) -> Vec<u8> {
        let http = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n{body}");
        format!(
            "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: {uri}\r\nWARC-Date: {DATE}\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
            http.len()
        )
        .into_bytes()
    }

    /// Like [`record`] but without `WARC-Date` and with an unparsable status line — both
    /// metadata fields must come back null, never fail the read.
    fn record_bare(uri: &str, body: &str) -> Vec<u8> {
        let http = format!("ICY 999x OK\r\nContent-Type: text/html\r\n\r\n{body}");
        format!(
            "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: {uri}\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
            http.len()
        )
        .into_bytes()
    }

    fn gz_member(data: &[u8]) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn write_tmp(name: &str, bytes: &[u8]) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("htmlarc-warc-test-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn roundtrip(path: &Path) -> Vec<(String, String)> {
        let src = WarcSource::open(path, None, None).unwrap();
        let mut got = Vec::new();
        for rank in 0..src.run_count() {
            let mut c = Collect(Vec::new());
            src.drive_run(rank, &mut c);
            got.extend(c.0);
        }
        got
    }

    fn want(docs: &[(&str, &str)]) -> Vec<(String, String)> {
        docs.iter()
            .map(|(u, b)| (u.to_string(), b.to_string()))
            .collect()
    }

    /// Common Crawl layout: every record is its own concatenated gzip member. This is the
    /// case the lazy reader's per-member offset capture must get exactly right.
    #[test]
    fn gz_one_member_per_record_roundtrips() {
        let docs = [
            ("http://a/", "<html><body>A</body></html>"),
            ("http://b/", "<html><body>BB</body></html>"),
            ("http://c/", "<html><body>CCC</body></html>"),
        ];
        let mut file = Vec::new();
        for (uri, body) in &docs {
            file.extend_from_slice(&gz_member(&record(uri, body)));
        }
        let path = write_tmp("members.warc.gz", &file);
        let got = roundtrip(&path);
        std::fs::remove_file(&path).ok();
        assert_eq!(got, want(&docs));
    }

    /// Non-CC layout: all records in a single gzip member. Exercises `in_member_ord` skipping.
    #[test]
    fn gz_single_stream_many_records_roundtrips() {
        let docs = [
            ("http://x/", "<html>1</html>"),
            ("http://y/", "<html>22</html>"),
            ("http://z/", "<html>333</html>"),
        ];
        let mut all = Vec::new();
        for (uri, body) in &docs {
            all.extend_from_slice(&record(uri, body));
        }
        let path = write_tmp("single.warc.gz", &gz_member(&all));
        let got = roundtrip(&path);
        std::fs::remove_file(&path).ok();
        assert_eq!(got, want(&docs));
    }

    /// Plain (uncompressed) `.warc`: locator is a byte offset.
    #[test]
    fn plain_warc_roundtrips() {
        let docs = [
            ("http://p/", "<html>p</html>"),
            ("http://q/", "<html>qq</html>"),
        ];
        let mut all = Vec::new();
        for (uri, body) in &docs {
            all.extend_from_slice(&record(uri, body));
        }
        let path = write_tmp("plain.warc", &all);
        let got = roundtrip(&path);
        std::fs::remove_file(&path).ok();
        assert_eq!(got, want(&docs));
    }

    /// A legacy page is decoded by the charset in its HTTP header, not as lossy UTF-8.
    #[test]
    fn legacy_charset_body_is_decoded() {
        let http =
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=windows-1252\r\n\r\ncaf\xe9";
        let mut record = format!(
            "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: http://fr/\r\nContent-Length: {}\r\n\r\n",
            http.len()
        )
        .into_bytes();
        record.extend_from_slice(http);
        record.extend_from_slice(b"\r\n\r\n");
        let path = write_tmp("legacy.warc.gz", &gz_member(&record));
        let got = roundtrip(&path);
        std::fs::remove_file(&path).ok();
        assert_eq!(got, want(&[("http://fr/", "caf\u{e9}")]));
    }

    /// Non-html responses and a duplicate key are filtered in pass 1, exactly as before.
    #[test]
    fn skips_non_html_and_dedups() {
        let html = record("http://dup/", "<html>first</html>");
        let dup = record("http://dup/", "<html>second</html>");
        let css = {
            let http = "HTTP/1.1 200 OK\r\nContent-Type: text/css\r\n\r\nbody{}";
            format!(
                "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: http://css/\r\nContent-Length: {}\r\n\r\n{http}\r\n\r\n",
                http.len()
            )
            .into_bytes()
        };
        let mut file = Vec::new();
        for rec in [&html, &css, &dup] {
            file.extend_from_slice(&gz_member(rec));
        }
        let path = write_tmp("filtered.warc.gz", &file);
        let src = WarcSource::open(&path, None, None).unwrap();
        let got = roundtrip(&path);
        std::fs::remove_file(&path).ok();
        // Only the first http://dup/ survives; the css is not counted, the dup is collapsed.
        assert_eq!(got, want(&[("http://dup/", "<html>first</html>")]));
        assert_eq!(src.stats().prepared, 1);
        assert_eq!(src.stats().collapsed, 1);
    }

    /// `WARC-Date` and HTTP status captured in pass 1 flow through `drive_run` as a metadata
    /// row per document; a record missing both yields nulls, not a failure.
    #[test]
    fn meta_rows_flow_through() {
        let mut file = Vec::new();
        file.extend_from_slice(&gz_member(&record("http://dated/", "<html>a</html>")));
        file.extend_from_slice(&gz_member(&record_bare("http://bare/", "<html>b</html>")));
        let path = write_tmp("meta.warc.gz", &file);
        let src = WarcSource::open(&path, None, None).unwrap();

        let schema = src.meta_schema().expect("warc declares a meta schema");
        assert_eq!(
            schema.fields,
            vec![
                ("fetched".to_string(), MetaType::Str),
                ("status".to_string(), MetaType::Int),
            ]
        );

        let mut c = CollectMeta(Vec::new());
        for rank in 0..src.run_count() {
            src.drive_run(rank, &mut c);
        }
        std::fs::remove_file(&path).ok();

        assert_eq!(
            c.0,
            vec![
                (
                    "http://dated/".to_string(),
                    Some(vec![
                        Some(MetaValue::Str(DATE.to_string())),
                        Some(MetaValue::Int(200)),
                    ]),
                ),
                ("http://bare/".to_string(), Some(vec![None, None])),
            ]
        );
    }

    /// A gzip member that stores its content uncompressed, so bytes inside it are visible to a
    /// search of the raw file.
    fn stored_member(data: &[u8]) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::none());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    /// Everything pass 1 decides: each selected document's locator, and the tallies.
    type Selection = (Vec<(u32, u64, u32, String)>, u32, u32);

    fn select(input: &Path, limit: Option<usize>, segment_bytes: u64) -> Selection {
        let src = WarcSource::open_segmented(input, None, limit, segment_bytes).unwrap();
        let locs = src.runs.concat().into_iter();
        (
            locs.map(|l| (l.file_idx, l.member_offset, l.in_member_ord, l.key))
                .collect(),
            src.stats.ignored,
            src.stats.collapsed,
        )
    }

    /// Splitting the files must not change what is selected, wherever the cuts fall: inside a
    /// member, on a false member start, in a member shared by several records, or past a
    /// corrupt spot that ends its file. `u64::MAX` is the unsplit, front-to-back scan.
    #[test]
    fn segment_size_does_not_change_the_selection() {
        let page = |uri: &str| record(uri, &format!("<html>{}</html>", uri.repeat(9)));
        let dir = std::env::temp_dir().join(format!("htmlarc-warc-seg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // A page whose body is itself a .warc.gz, stored raw: its inner members look real.
        let inner = [
            gz_member(&page("http://no/")),
            gz_member(&page("http://n/")),
        ]
        .concat();
        let http = [
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n".as_slice(),
            &inner,
        ]
        .concat();
        let mut decoy =
            format!(
                "WARC/1.0\r\nWARC-Type: response\r\nWARC-Target-URI: http://decoy/\r\nContent-Length: {}\r\n\r\n",
                http.len()
            )
            .into_bytes();
        decoy.extend_from_slice(&http);
        decoy.extend_from_slice(b"\r\n\r\n");

        let a = [
            gz_member(&page("http://1/")),
            stored_member(&decoy),
            gz_member(&[page("http://2/"), page("http://1/"), page("http://3/")].concat()),
            gz_member(&page("http://4/")),
        ]
        .concat();
        // Unreadable halfway: the good member after the damage must stay out.
        let b = [
            gz_member(&page("http://5/")),
            b"not a gzip member".to_vec(),
            gz_member(&page("http://lost/")),
        ]
        .concat();
        // The next file is unaffected, and repeats a key from the first.
        let c = [gz_member(&page("http://4/")), gz_member(&page("http://6/"))].concat();
        for (name, bytes) in [("a", &a), ("b", &b), ("c", &c)] {
            std::fs::write(dir.join(format!("{name}.warc.gz")), bytes).unwrap();
        }
        std::fs::write(dir.join("d.warc"), page("http://7/")).unwrap();
        std::fs::write(dir.join("e.warc.gz"), b"").unwrap();

        // The decoy is a real trap: a search from inside its member lands on an inner one.
        let decoy_start = gz_member(&page("http://1/")).len() as u64;
        let first = dir.join("a.warc.gz");
        let trap = find_member(&first, decoy_start + 1, a.len() as u64).unwrap();
        let decoy_end = decoy_start + stored_member(&decoy).len() as u64;
        assert!(trap.is_some_and(|at| at < decoy_end));

        let whole = select(&dir, None, u64::MAX);
        let keys: Vec<_> = whole.0.iter().map(|l| l.3.as_str()).collect();
        assert_eq!(
            keys,
            ["1", "decoy", "2", "3", "4", "5", "6", "7"].map(|k| format!("http://{k}/"))
        );
        assert_eq!(whole.2, 2); // http://1/ and http://4/ again
        for segment_bytes in (1..80).chain([100, 150, 200, 300, 500, 1000]) {
            assert_eq!(
                select(&dir, None, segment_bytes),
                whole,
                "{segment_bytes}-byte segments"
            );
        }
        for limit in 0..=whole.0.len() {
            let unsplit = select(&dir, Some(limit), u64::MAX);
            assert_eq!(unsplit.0, whole.0[..limit]);
            assert_eq!(select(&dir, Some(limit), 40), unsplit, "limit {limit}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_is_an_error() {
        let missing = std::env::temp_dir().join("htmlarc-no-such-file.warc.gz");
        let err = WarcSource::open(&missing, None, None).err().unwrap();
        assert!(err.to_string().contains("could not open WARC"), "{err}");
    }
}
