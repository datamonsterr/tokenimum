#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

//! Regression for issue #51: concurrent first opens of a fresh database must
//! wait for each other instead of failing with "database is locked".

use std::sync::{Arc, Barrier};
use std::thread;

use tkm_store::Store;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("tkm-concurrent-open-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stress(round: usize, threads: usize) {
    let dir = TempDir::new(&format!("a{round}"));
    let path = dir.0.join("nested").join(format!("tkm-{round}.db"));
    let barrier = Arc::new(Barrier::new(threads));
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                Store::open(&path).map(|_| ()).map_err(|e| e.to_string())
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap().unwrap();
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn concurrent_opens_of_a_fresh_database_all_succeed() {
    for round in 0..40 {
        stress(round, 12);
    }
}

#[test]
fn reprice_style_writer_does_not_fail_while_others_open() {
    for round in 0..20 {
        let dir = TempDir::new(&format!("b{round}"));
        let path = dir.0.join(format!("tkm-{round}.db"));
        let barrier = Arc::new(Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    let store = Store::open(&path).map_err(|e| e.to_string())?;
                    drop(store);
                    let again = Store::open(&path).map_err(|e| e.to_string())?;
                    drop(again);
                    Ok::<(), String>(())
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
    }
}
