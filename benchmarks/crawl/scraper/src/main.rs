// scraper over the crawl files: scraper-task TASK DATA_DIR
use rayon::prelude::*;
use scraper::{Html, Selector};
use std::{fs::File, io::Read, os::unix::fs::FileExt, time::Instant};
#[global_allocator]
static A: mimalloc::MiMalloc = mimalloc::MiMalloc;
fn after(b: &[u8]) -> &[u8] { b.windows(4).position(|w| w == b"\r\n\r\n").map_or(&[], |p| &b[p + 4..]) }
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (task, base) = (a[1].as_str(), &a[2]);
    let idx: Vec<[u64; 3]> = std::fs::read(format!("{base}/pages.idx")).unwrap().chunks(24)
        .map(|c| std::array::from_fn(|i| u64::from_le_bytes(c[i * 8..i * 8 + 8].try_into().unwrap()))).collect();
    let mut names: Vec<_> = std::fs::read_dir(format!("{base}/warc")).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".warc.gz")).collect();
    names.sort();
    let mut q = task.split('|'); let (mode, sel, attr) = (q.next().unwrap(), q.next().unwrap(), q.next().unwrap_or(""));
    let t = Instant::now();
    rayon::ThreadPoolBuilder::new().stack_size(64 << 20).build_global().unwrap();
    let files: Vec<File> = names.iter().map(|p| File::open(p).unwrap()).collect();
    let r: Vec<(usize, usize, Vec<String>)> = idx.par_iter().enumerate().with_max_len(64).filter_map(|(i, &[f, off, len])| {
        let mut z = vec![0; len as usize];
        files[f as usize].read_exact_at(&mut z, off).unwrap();
        let mut rec = Vec::new();
        flate2::read::GzDecoder::new(&z[..]).read_to_end(&mut rec).unwrap();
        let html = String::from_utf8_lossy(after(after(&rec)));
        let s = Selector::parse(sel).unwrap();
        let doc = Html::parse_document(&html);
        if mode == "count" { let n = doc.select(&s).count(); return (n > 0).then_some((i, n, vec![])); }
        let v: Vec<String> = doc.select(&s).filter_map(|e| e.value().attr(attr).map(str::to_owned)).collect();
        (!v.is_empty()).then(|| (i, v.len(), v))
    }).collect();
    println!("{{\"secs\":{},\"matches\":{},\"pages\":{},\"failed\":0}}", t.elapsed().as_secs_f64(), r.iter().map(|x| x.1).sum::<usize>(), r.len());
}
