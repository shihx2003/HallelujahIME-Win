//! Startup, memory, and query-latency readout against the real bundled assets.
//!
//! Run with:
//! `cargo run --release -p hallelujah-engine --example latency`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use hallelujah_engine::{Engine, EngineConfig, DEFAULT_PREFIX_LIMIT, SPELLING_SUGGESTION_LIMIT};

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
}

fn measure(label: &str, rounds: usize, queries: &[&str], mut f: impl FnMut(&str) -> usize) {
    for &query in queries {
        let _ = f(query);
    }
    let mut samples_us = Vec::with_capacity(rounds * queries.len());
    let mut checksum = 0usize;
    for _ in 0..rounds {
        for &query in queries {
            let start = Instant::now();
            checksum += f(query);
            samples_us.push(start.elapsed().as_secs_f64() * 1_000_000.0);
        }
    }
    samples_us.sort_by(|a, b| a.total_cmp(b));
    let avg = samples_us.iter().sum::<f64>() / samples_us.len() as f64;
    let p95 = samples_us[(samples_us.len() as f64 * 0.95) as usize];
    let max = *samples_us.last().unwrap_or(&0.0);
    println!(
        "  {label:<28} avg={avg:>7.2} us   p95={p95:>7.2} us   max={max:>8.2} us   (n={}, chk={checksum})",
        samples_us.len()
    );
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn main() {
    let config = EngineConfig::from_assets_dir(assets_dir());
    let t0 = Instant::now();
    let engine = Engine::open(&config).expect("open engine");
    let sync_wall = t0.elapsed();
    engine.wait_until_ready();
    let total_wall = t0.elapsed();

    let st = engine.startup_timings();
    println!("=== HallelujahIME-Win Engine Startup & Memory ===");
    println!("  words loaded        : {}", engine.prefix_index().len());
    println!(
        "  hot prefixes cached : {}",
        engine.prefix_index().hot_prefix_count()
    );
    println!("  sqlite open         : {:.2} ms", ms(st.sqlite_open));
    println!("  prefix index build  : {:.2} ms", ms(st.prefix_index));
    println!("  substitutions open  : {:.2} ms", ms(st.substitutions));
    println!("  sync total          : {:.2} ms", ms(sync_wall));
    if let Some(sc) = engine.spellcheck_state() {
        println!(
            "  phonex json load    : {:.2} ms (err={:?})",
            ms(sc.phonex_load),
            sc.phonex_error
        );
        println!(
            "  symspell build      : {:.2} ms (vocab={})",
            ms(sc.symspell_build),
            sc.checker.symspell().len()
        );
        println!(
            "  symspell deletes    : {}",
            sc.checker.symspell().delete_count()
        );
        println!(
            "  spellcheck memory   : {:.2} MB",
            sc.checker.memory_bytes() as f64 / (1024.0 * 1024.0)
        );
    }
    println!(
        "  prefix index memory : {:.2} MB",
        engine.prefix_index().memory_bytes() as f64 / (1024.0 * 1024.0)
    );
    println!("  wall until ready    : {:.2} ms", ms(total_wall));

    println!("\n=== Query Latency ===");
    let prefix_short = ["a", "s", "t", "co", "pr", "re", "in", "ex"];
    let prefix_mid = ["alg", "con", "def", "cour", "algo", "meth", "resu", "syst"];
    let prefix_long = [
        "algorit",
        "connect",
        "definit",
        "perform",
        "implement",
        "structure",
    ];
    let prefix_all = [
        "a", "s", "t", "co", "pr", "alg", "con", "def", "cour", "algo", "algor", "connect",
        "method", "result", "paper", "system", "model", "data", "net", "perf",
    ];
    let exact_words = [
        "the",
        "algorithm",
        "connectivity",
        "definitely",
        "courage",
        "zznope",
    ];
    let annotations = [
        "algorithm",
        "connectivity",
        "definitely",
        "courage",
        "the",
        "model",
    ];
    let pinyins = ["suanfa", "nihao", "zhongguo", "shuju", "moxing", "nopezz"];
    let typos = [
        "conectivity",
        "algoritm",
        "definately",
        "kerrage",
        "cerrage",
        "aosome",
    ];

    measure("prefix (1-2 chars)", 300, &prefix_short, |q| {
        engine
            .prefix_index()
            .top_k_indices(q, DEFAULT_PREFIX_LIMIT)
            .len()
    });
    measure("prefix (3-4 chars)", 300, &prefix_mid, |q| {
        engine
            .prefix_index()
            .top_k_indices(q, DEFAULT_PREFIX_LIMIT)
            .len()
    });
    measure("prefix (7-9 chars)", 300, &prefix_long, |q| {
        engine
            .prefix_index()
            .top_k_indices(q, DEFAULT_PREFIX_LIMIT)
            .len()
    });
    measure("prefix (mixed 20)", 300, &prefix_all, |q| {
        engine
            .prefix_index()
            .top_k_indices(q, DEFAULT_PREFIX_LIMIT)
            .len()
    });
    measure("contains_word", 500, &exact_words, |q| {
        usize::from(engine.contains_word(q))
    });
    measure("sqlite annotation", 200, &annotations, |q| {
        usize::from(engine.annotation(q).is_some())
    });
    measure("sqlite pinyin", 200, &pinyins, |q| {
        engine.pinyin_candidates(q).len()
    });
    measure("spellcheck (sym+phonex)", 50, &typos, |q| {
        engine
            .spelling_suggestions(q, SPELLING_SUGGESTION_LIMIT)
            .len()
    });
    measure("engine.candidates (mix)", 100, &prefix_mid, |q| {
        engine.candidates(q).len()
    });
    measure("engine.candidates (typo)", 50, &typos, |q| {
        engine.candidates(q).len()
    });
}
