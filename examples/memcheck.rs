//! Read a plans file and report peak memory (used for footprint checks).
use pam::read::{ReadMatsimOptions, read_matsim};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        COUNT.fetch_add(1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        COUNT.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Counting = Counting;
fn rss() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    (get("VmRSS:") / 1024, get("VmHWM:") / 1024)
}
fn main() -> pam::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut opts = ReadMatsimOptions::default().household_key("hid").weight(1);
    opts.keep_non_selected = args.get(2).map(|s| s == "all").unwrap_or(true);
    let pop = read_matsim(&args[1], &opts)?;
    let (now, peak) = rss();
    println!(
        "{} | held {now} MB, peak {peak} MB | live heap {} MB in {} allocations",
        pop.stats(),
        LIVE.load(Relaxed) / 1048576,
        COUNT.load(Relaxed)
    );
    // optional third argument: save to this path, load it back and compare
    if let Some(path) = args.get(3) {
        let t = std::time::Instant::now();
        pop.save(path)?;
        let saved = t.elapsed();
        let t = std::time::Instant::now();
        let again = pam::Population::load(path)?;
        println!(
            "saved in {:.1}s ({} MB on disk), loaded in {:.1}s, identical: {} | peak {} MB",
            saved.as_secs_f64(),
            std::fs::metadata(path)?.len() / 1048576,
            t.elapsed().as_secs_f64(),
            again == pop,
            rss().1
        );
    }
    Ok(())
}
