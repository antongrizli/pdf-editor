mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{fixture, worker};
use pdf_core::DocWorker;
use serde_json::json;

const PAGE_COUNT: usize = 512;

fn large_fixture(worker: &DocWorker, dir: &std::path::Path) -> PathBuf {
    let mut source = fixture("text_blocks.pdf");
    let mut doc = worker.open(source.clone(), None).unwrap();
    while doc.pages.len() < PAGE_COUNT {
        // Double the number of fixture pages on each import. Building this PDF is untimed.
        let at = doc.pages.len();
        doc = worker
            .insert_pages_from_file(doc.id, at as u32, source, None)
            .unwrap();
        assert_eq!(doc.pages.len(), 2 * at);
        source = dir.join(format!("text-blocks-{}.pdf", doc.pages.len()));
        worker.save_as(doc.id, source.clone()).unwrap();
    }
    assert_eq!(doc.pages.len(), PAGE_COUNT);
    worker.close(doc.id).unwrap();
    source
}

#[test]
#[ignore = "run in release mode on an Apple Silicon Mac"]
fn perf_budget_512_pages() {
    let worker = worker();
    let directory = tempfile::tempdir().unwrap();
    let path = large_fixture(&worker, directory.path());
    let doc = worker.open(path.clone(), None).unwrap();

    let start = Instant::now();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    let cold_blocks = start.elapsed();
    let block = blocks.iter().find(|block| block.editable).unwrap();

    let start = Instant::now();
    let cached = worker.text_blocks(doc.id, 0).unwrap();
    let warm_blocks = start.elapsed();
    assert_eq!(cached, blocks);

    let content = json!({"type": "doc", "content": [{
        "type": "paragraph", "content": [{"type": "text", "text": "Quarterly Results"}]
    }]});
    let start = Instant::now();
    let preview = worker
        .preview_text_layout(doc.id, 0, block.id, doc.revision, content.clone())
        .unwrap();
    let warm_preview = start.elapsed();
    assert!(!preview.exceeds_page);
    worker.close(doc.id).unwrap();

    // Reopening gives the commit a cold source cache, so its timing includes the snapshot.
    let doc = worker.open(path, None).unwrap();
    let start = Instant::now();
    let outcome = worker
        .edit_text_block(doc.id, 0, block.id, doc.revision, content)
        .unwrap();
    let cold_commit = start.elapsed();
    assert_eq!(outcome.info.revision, doc.revision + 1);
    worker.close(doc.id).unwrap();

    let measurements = [
        ("cold text_blocks", cold_blocks, 600),
        ("warm text_blocks", warm_blocks, 50),
        ("warm preview_text_layout", warm_preview, 30),
        ("cold edit_text_block", cold_commit, 1500),
    ];
    let mut misses = Vec::new();
    for (name, elapsed, budget_ms) in measurements {
        println!(
            "{name:<26} {:>8.2} ms (budget < {budget_ms} ms)",
            elapsed.as_secs_f64() * 1000.0
        );
        if elapsed >= Duration::from_millis(budget_ms) {
            misses.push(name);
        }
    }
    assert!(misses.is_empty(), "missed budgets: {}", misses.join(", "));
}
