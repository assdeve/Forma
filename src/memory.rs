//! Run in isolation with --test-threads=1; this counter covers Rust allocations only.
use crate::engine::*;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    fs,
    path::Path,
    sync::{
        atomic::{AtomicIsize, Ordering::SeqCst},
        Arc,
    },
};
struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
#[global_allocator]
static ALLOC: Counting = Counting;
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            LIVE.fetch_add(l.size() as isize, SeqCst);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, SeqCst);
        System.dealloc(p, l)
    }
}
fn cycle(root: &Path) {
    let dir = root.join("round");
    fs::create_dir(&dir).unwrap();
    let src = dir.join("files.7z");
    let files = [root.join("данные.txt")];
    let op = |m| run(m, &src, &dir, &files, Arc::default());
    op(Mode::Pack).unwrap();
    assert_eq!(op(Mode::List).unwrap().len(), 1);
    op(Mode::Test).unwrap();
    op(Mode::Extract).unwrap();
    let output = dir.join("данные.txt");
    assert_eq!(fs::read(&output).unwrap(), b"test");
    assert!(run(Mode::Test, &output, &dir, &[], Arc::default()).is_err());
    let p = Arc::new(Progress::default());
    p.cancel.store(true, SeqCst);
    assert!(run(Mode::Test, &src, &dir, &[], p).is_err());
    fs::remove_file(output).unwrap();
    fs::remove_file(src).unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
#[ignore = "run separately without parallel tests"]
fn retained_bytes() {
    let root = std::env::temp_dir().join(format!(
        "Forma-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("данные.txt"), b"test").unwrap();
    for _ in 0..3 {
        cycle(&root)
    }
    let start = LIVE.load(SeqCst);
    let mut samples = [0isize; 30];
    for x in &mut samples {
        cycle(&root);
        *x = LIVE.load(SeqCst) - start;
    }
    fs::remove_file(root.join("данные.txt")).unwrap();
    fs::remove_dir(root).unwrap();
    println!("Live Rust bytes relative to warm-up: {samples:?}");
    assert_eq!(samples[29], 0);
}
