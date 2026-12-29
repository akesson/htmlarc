//! rustbench <corpus> <mode> <threads>: one measurement per process, one TSV line out.
//! Loading the pages into RAM is never timed. Opening the htmlarc archive is.
use htmlarc_archive::{ArchiveWriter, MmapArchive};
use htmlarc_dom::{css::parse_css, prelude::*};
use scraper::{Html, Selector};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const Q: [&str; 3] = ["a[href]", "h1, h2, h3", "table tr td:first-child"];

/// Matches per selector, plus extracted strings (kept, so the work cannot be skipped).
#[derive(Default)]
struct Out { n: [usize; 3], s: Vec<String>, failed: usize }

fn load(p: &str) -> Vec<(String, String)> {
    let b = std::fs::read(p).unwrap();
    let (mut i, mut v) = (0, vec![]);
    let mut next = || { let n = u64::from_le_bytes(b[i..i + 8].try_into().unwrap()) as usize; i += 8 + n;
        (String::from_utf8(b[i - n..i].to_vec()).unwrap(), i == b.len()) };
    loop { let k = next().0; let (h, end) = next(); v.push((k, h)); if end { return v } }
}

fn sc_query(d: &Html, sel: &[Selector], extract: bool, o: &mut Out) {
    for (q, s) in sel.iter().enumerate() {
        if !extract { o.n[q] += d.select(s).count(); continue }
        for e in d.select(s) {
            o.n[q] += 1;
            o.s.push(if q == 0 { e.attr("href").unwrap().to_string() } else { e.text().collect() });
        }
    }
}

macro_rules! ha_query { ($root:expr, $sel:expr, $extract:expr, $o:expr) => {
    for (q, s) in $sel.iter_mut().enumerate() {
        if !$extract { $o.n[q] += $root.select(&mut *s).count(); continue }
        for e in $root.select(&mut *s) {
            $o.n[q] += 1;
            $o.s.push(if q == 0 { e.get_attribute("href").unwrap() } else { e.text_content() });
        }
    }
} }

/// Run `f(item, state, out)` for 0..n on `t` threads that claim items from a shared counter.
fn par<S>(n: usize, t: usize, init: impl Fn() -> S + Sync, f: impl Fn(usize, &mut S, &mut Out) + Sync) -> Vec<Out> {
    let (next, chunk) = (AtomicUsize::new(0), (n / (t * 32)).clamp(1, 64));
    let job = || { let (mut s, mut o) = (init(), Out::default());
        loop { let a = next.fetch_add(chunk, Relaxed); if a >= n { return o }
            for i in a..(a + chunk).min(n) { f(i, &mut s, &mut o) } } };
    std::thread::scope(|sc| { let h: Vec<_> = (0..t).map(|_| sc.spawn(job)).collect();
        h.into_iter().map(|h| h.join().unwrap()).collect() })
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (corpus, mode, t) = (&a[1], a[2].as_str(), a[3].parse::<usize>().unwrap());
    let arc = format!("data/{corpus}.htmlarc");
    let extract = mode.ends_with("extract");
    let sels = || Q.map(|q| Selector::parse(q).unwrap()).to_vec();
    let docs = if mode.starts_with("arc") { vec![] } else { load(&format!("data/{corpus}.bin")) };
    let start = Instant::now();
    let mut secs = None;
    let outs = match mode {
        // scraper has no archive, so every new question parses again
        "scraper-count" | "scraper-extract" => par(docs.len(), t, sels, |i, s, o| sc_query(&Html::parse_document(&docs[i].1), s, extract, o)),
        "htmlarc-count" | "htmlarc-extract" => par(docs.len(), t, || Q.map(|q| parse_css(q).unwrap()), |i, s, o| match HtmlDoc::parse(&docs[i].1) {
            Ok(d) => { let d = d.dom(); ha_query!(d.root(), s, extract, o) } Err(_) => o.failed += 1 }),
        // all scraper trees already parsed and held in RAM; only the queries are timed
        "live-count" | "live-extract" => {
            let (next, bar, sel) = (AtomicUsize::new(0), Barrier::new(t), sels());
            let r: Vec<(f64, Out)> = std::thread::scope(|sc| { let h: Vec<_> = (0..t).map(|_| sc.spawn(|| {
                let mut trees = vec![];
                loop { let i = next.fetch_add(1, Relaxed); if i >= docs.len() { break } trees.push(Html::parse_document(&docs[i].1)) }
                bar.wait(); let s = Instant::now(); let mut o = Out::default();
                for d in &trees { sc_query(d, &sel, extract, &mut o) }
                bar.wait(); let e = s.elapsed().as_secs_f64(); std::mem::forget(trees); (e, o) })).collect();
                h.into_iter().map(|h| h.join().unwrap()).collect() });
            secs = r.iter().map(|x| x.0).reduce(f64::max);
            r.into_iter().map(|x| x.1).collect()
        }
        "build" => { let mut w = ArchiveWriter::create(&arc).unwrap();
            let mut o = Out::default();
            for (k, h) in &docs { match HtmlDoc::parse(h) { Ok(d) => { w.push(k.clone(), d).unwrap(); } Err(_) => o.failed += 1 } }
            w.finish().unwrap(); vec![o] }
        "arc-count" | "arc-extract" => { let m = MmapArchive::open(&arc).unwrap();
            let r = par(m.len(), t, || Q.map(|q| parse_css(q).unwrap()), |i, s, o| { let d = m.doc(i); ha_query!(d.root(), s, extract, o) });
            secs = Some(start.elapsed().as_secs_f64()); r }
        _ => panic!("mode"),
    };
    let secs = secs.unwrap_or(start.elapsed().as_secs_f64());
    let n = outs.iter().fold([0; 3], |x, o| [x[0] + o.n[0], x[1] + o.n[1], x[2] + o.n[2]]);
    let bytes: usize = outs.iter().flat_map(|o| &o.s).map(|s| s.len()).sum();
    println!("{corpus}\t{mode}\t{t}\t{secs:.5}\t{n:?}\t{bytes}\t{}", outs.iter().map(|o| o.failed).sum::<usize>());
}
