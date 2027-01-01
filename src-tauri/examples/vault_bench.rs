//! Times the index, rename and search paths on a generated vault.
//!
//! ```text
//! cargo run --release -p jasper --example vault_bench -- [notes] [runs]
//! ```
//!
//! The vault is built from a fixed seed, so two builds measure the same files.
//! Each line of output is one JSON record: `{"op","notes","runs","median_ms",
//! "worst_ms","result"}`. `result` is what the operation found, so a change that
//! makes a run faster by finding less shows up. Numbers are recorded in
//! `docs/BENCHMARKS.md`; compare only runs made on the same machine.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use jasper_lib::metadata::{rewrite_links, MetadataCache};
use jasper_lib::search::{parse_query, search_vault};

const WORDS: &[&str] = &[
    "ability", "basalt", "canvas", "delta", "editor", "folder", "garden", "harbor", "index",
    "journal", "kernel", "ladder", "margin", "needle", "orbit", "packet", "quartz", "river",
    "signal", "timber", "update", "valley", "window", "yellow", "zephyr", "über", "café", "naïve",
];
/// Names outside ASCII, so folding and Unicode normalization are measured too.
const NAMES: &[&str] = &["Note", "Étude", "회의록", "ガイド", "Йога", "Plan"];
const HUB: &str = "Folder 0/Hub.md";

/// SplitMix64: enough to spread links and words, and the same on every machine.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

fn note_path(i: usize) -> String {
    format!("Folder {}/{} {i}.md", i % 50, NAMES[i % NAMES.len()])
}

fn note_text(i: usize, notes: usize, rng: &mut Rng) -> String {
    let mut t = format!(
        "---\ntags: [topic{}]\nstatus: open\n---\n# Note {i}\n\n",
        i % 20
    );
    for para in 0..8 {
        for _ in 0..30 {
            t.push_str(WORDS[rng.below(WORDS.len())]);
            t.push(' ');
        }
        let to = note_path(rng.below(notes));
        let stem = to.rsplit('/').next().unwrap_or(&to).trim_end_matches(".md");
        match para % 4 {
            0 => _ = writeln!(t, "[[{stem}]] #tag{}", rng.below(40)),
            1 => _ = writeln!(t, "[see]({})", format!("../{to}").replace(' ', "%20")),
            2 => _ = writeln!(t, "\n```rust\nlet x = \"[[not a link]]\";\n```"),
            _ => _ = writeln!(t, "\n## Part {para}\n"),
        }
    }
    if i.is_multiple_of(10) {
        t.push_str("[[Hub]]\n");
    }
    if i.is_multiple_of(997) {
        t.push_str("the rareword sits here\n");
    }
    t
}

fn build_vault(root: &Path, notes: usize) {
    let mut rng = Rng(42);
    for d in 0..50 {
        std::fs::create_dir_all(root.join(format!("Folder {d}"))).expect("create folder");
    }
    std::fs::write(root.join(HUB), "# Hub\n").expect("write hub");
    for i in 0..notes {
        std::fs::write(root.join(note_path(i)), note_text(i, notes, &mut rng)).expect("write");
    }
}

fn measure(op: &str, notes: usize, runs: usize, mut f: impl FnMut(usize) -> usize) {
    let mut result = 0;
    let mut ms: Vec<f64> = (0..runs)
        .map(|run| {
            let start = Instant::now();
            result = f(run);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!(
        "{{\"op\":\"{op}\",\"notes\":{notes},\"runs\":{runs},\"median_ms\":{:.2},\"worst_ms\":{:.2},\"result\":{result}}}",
        ms[runs / 2],
        ms[runs - 1],
    );
}

fn main() {
    let mut args = std::env::args().skip(1).filter_map(|a| a.parse().ok());
    let notes: usize = args.next().unwrap_or(4_000);
    let runs: usize = args.next().unwrap_or(7).max(1);

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonicalize");
    build_vault(&root, notes);

    // One unmeasured pass, so the first run does not pay for a cold disk cache.
    let mut cache = MetadataCache::build(&root).expect("build");

    measure("index_build", notes, runs, |_| {
        let c = MetadataCache::build(&root).expect("build");
        c.resolved.values().map(|t| t.values().sum::<usize>()).sum()
    });
    measure("reindex_one", notes, runs, |run| {
        let rel = note_path(1);
        std::fs::write(root.join(&rel), format!("[[Hub]] edit {run}")).expect("edit");
        cache.index_path(&root, &rel).expect("index");
        cache.files.len()
    });
    for (op, query) in [
        ("search_common", "garden"),
        ("search_rare", "rareword"),
        ("search_two_words", "garden harbor"),
        ("search_none", "nosuchword"),
    ] {
        let parsed = parse_query(query);
        measure(op, notes, runs, |_| {
            search_vault(&root, &parsed, &[], &|| false).total
        });
    }
    // Renames there and back, so every run rewrites the same notes.
    let other = "Folder 0/Hub renamed.md";
    measure("rename_hub", notes, runs, |run| {
        let (from, to) = if run % 2 == 0 {
            (HUB, other)
        } else {
            (other, HUB)
        };
        std::fs::rename(root.join(from), root.join(to)).expect("rename");
        rewrite_links(&root, from, to)
            .expect("rewrite")
            .links_touched
    });
}
