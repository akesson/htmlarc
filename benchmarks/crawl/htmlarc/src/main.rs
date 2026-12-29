// htmlarc over the archive, from Rust: htmlarc-task TASK DATA_DIR
use htmlarc_archive::MmapArchive;
use htmlarc_dom::{css::parse_css, prelude::*};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;
#[global_allocator]
static A: mimalloc::MiMalloc = mimalloc::MiMalloc;
const BATCH: usize = 64;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut q = a[1].split('|');
    let (mode, css, attr) = (q.next().unwrap(), q.next().unwrap(), q.next().unwrap_or(""));
    let threads = std::thread::available_parallelism().unwrap().get();
    let t = Instant::now();
    let archive = MmapArchive::open(format!("{}/pages.htmlarc", a[2])).unwrap();
    let next = AtomicUsize::new(0);
    // Every worker claims a batch of pages, asks the disk for it, then matches it.
    let work = || {
        let mut selector = parse_css(css).unwrap();
        let (mut matches, mut pages) = (0, 0);
        let mut found: Vec<(usize, Vec<String>)> = Vec::new();
        loop {
            let start = next.fetch_add(BATCH, Relaxed);
            if start >= archive.len() { return (matches, pages, found); }
            let batch = start..(start + BATCH).min(archive.len());
            archive.prefetch(batch.clone());
            for i in batch {
                let doc = archive.doc(i);
                let hits = doc.root().select(&mut selector);
                let n = if mode == "count" { hits.count() } else {
                    let values: Vec<String> = hits.filter_map(|e| e.get_attribute(attr)).collect();
                    let n = values.len();
                    if n > 0 { found.push((i, values)); }
                    n
                };
                matches += n;
                pages += (n > 0) as usize;
            }
        }
    };
    let r: Vec<_> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    println!("{{\"secs\":{},\"matches\":{},\"pages\":{},\"failed\":0}}", t.elapsed().as_secs_f64(),
        r.iter().map(|x| x.0).sum::<usize>(), r.iter().map(|x| x.1).sum::<usize>());
}
