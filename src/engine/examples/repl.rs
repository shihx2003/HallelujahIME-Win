//! Interactive CLI trial tool for the HallelujahIME-Win offline engine.
//!
//! Run with:
//! `cargo run --release -p hallelujah-engine --example repl --offline`

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hallelujah_engine::{Engine, EngineConfig};
use hallelujah_protocol::CandidateSource;

const DEFAULT_TOP_LIMIT: usize = 10;
const MIN_TOP_LIMIT: usize = 1;
const MAX_TOP_LIMIT: usize = 50;
const MAX_GLOSSES: usize = 3;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn us(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000_000.0
}

fn source_tag(source: CandidateSource) -> &'static str {
    match source {
        CandidateSource::Exact => "[Exact]",
        CandidateSource::Prefix => "[Prefix]",
        CandidateSource::SpellCheck => "[SpellCheck]",
        CandidateSource::Phonex => "[Phonex]",
        CandidateSource::Pinyin => "[Pinyin]",
        CandidateSource::TextExpander => "[TextExpander]",
        CandidateSource::UserHistory => "[UserHistory]",
        CandidateSource::Academic => "[Academic]",
    }
}

fn format_ipa(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        trimmed.to_owned()
    } else {
        format!("[{trimmed}]")
    }
}

fn print_help() {
    println!("Commands / 内置命令:");
    println!("  <text>              Query prefix / typo / pinyin / expansion (输入前缀/拼写错误/拼音/缩写)");
    println!("  :add <key> <value>  Add an in-memory Text-Expander rule (添加临时缩写规则)");
    println!("  :del <key>          Remove a Text-Expander rule (删除缩写规则)");
    println!("  :list               List current Text-Expander rules (查看当前缩写规则)");
    println!("  :top <N>            Set max candidates to show, {MIN_TOP_LIMIT}..={MAX_TOP_LIMIT} (设置显示数量)");
    println!("  :help               Show this help message (显示帮助)");
    println!("  :q / :quit / exit   Exit cleanly (退出)");
}

fn handle_command(engine: &Engine, line: &str, top_limit: &mut usize) -> bool {
    if matches!(line, ":q" | ":quit" | "exit") {
        return true;
    }

    if line == ":help" {
        print_help();
        return false;
    }

    if line == ":list" {
        let rules = engine.substitutions();
        if rules.is_empty() {
            println!("(no Text-Expander rules configured)");
        } else {
            println!("Text-Expander rules ({}):", rules.len());
            for (key, value) in rules {
                println!("  {key} -> {value}");
            }
        }
        return false;
    }

    if let Some(rest) = line.strip_prefix(":add") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let trimmed = rest.trim();
            if let Some((key, value)) = trimmed.split_once(char::is_whitespace) {
                let value = value.trim();
                if !key.is_empty() && !value.is_empty() {
                    match engine.add_substitution(key, value) {
                        Ok(()) => println!("Added rule: {} -> {}", key.to_lowercase(), value),
                        Err(err) => println!("Error adding rule: {err}"),
                    }
                    return false;
                }
            }
            println!("Usage: :add <key> <value>");
            return false;
        }
    }

    if let Some(rest) = line.strip_prefix(":del") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let key = rest.trim();
            if key.is_empty() {
                println!("Usage: :del <key>");
                return false;
            }
            match engine.remove_substitution(key) {
                Ok(true) => println!("Removed rule: {}", key.to_lowercase()),
                Ok(false) => println!("Rule not found: {}", key.to_lowercase()),
                Err(err) => println!("Error removing rule: {err}"),
            }
            return false;
        }
    }

    if let Some(rest) = line.strip_prefix(":top") {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let value = rest.trim();
            match value.parse::<usize>() {
                Ok(n) if (MIN_TOP_LIMIT..=MAX_TOP_LIMIT).contains(&n) => {
                    *top_limit = n;
                    println!("Display limit set to {n}");
                }
                _ => println!("Usage: :top <{MIN_TOP_LIMIT}..={MAX_TOP_LIMIT}>"),
            }
            return false;
        }
    }

    println!("Unknown command: {line} (type :help for usage)");
    false
}

fn run_query(engine: &Engine, query: &str, top_limit: usize) {
    let cand_start = Instant::now();
    let candidates = engine.candidates(query);
    let cand_elapsed = cand_start.elapsed();

    let total_found = candidates.len();
    let shown = &candidates[..total_found.min(top_limit)];

    let ann_start = Instant::now();
    let annotations: Vec<_> = shown
        .iter()
        .map(|item| {
            let key = item.word.to_lowercase();
            engine.annotation(&key)
        })
        .collect();
    let ann_elapsed = ann_start.elapsed();

    if shown.is_empty() {
        println!("(no candidates)");
    } else {
        let word_width = shown
            .iter()
            .map(|c| c.word.len())
            .max()
            .unwrap_or(8)
            .clamp(8, 24);
        for (idx, (item, ann)) in shown.iter().zip(annotations.iter()).enumerate() {
            let tag = source_tag(item.source);
            let mut details = String::new();
            if let Some(a) = ann {
                let ipa = format_ipa(&a.ipa);
                if !ipa.is_empty() {
                    details.push_str(&ipa);
                }
                let gloss: String = a
                    .translations
                    .iter()
                    .take(MAX_GLOSSES)
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("; ");
                if !gloss.is_empty() {
                    if !details.is_empty() {
                        details.push(' ');
                    }
                    details.push_str(&gloss);
                }
            }
            if details.is_empty() {
                println!(
                    "  {:>2}. {:<word_width$}  {:<14}  freq={:>10}",
                    idx + 1,
                    item.word,
                    tag,
                    item.frequency
                );
            } else {
                println!(
                    "  {:>2}. {:<word_width$}  {:<14}  freq={:>10}  {}",
                    idx + 1,
                    item.word,
                    tag,
                    item.frequency,
                    details
                );
            }
        }
    }

    let total_elapsed = cand_elapsed + ann_elapsed;
    println!(
        "  [{}/{} shown | candidates={:.1} us | annotations={:.1} us | total={:.1} us]",
        shown.len(),
        total_found,
        us(cand_elapsed),
        us(ann_elapsed),
        us(total_elapsed)
    );
}

fn main() {
    let config = EngineConfig::from_assets_dir(assets_dir());
    let t0 = Instant::now();
    let engine = Engine::open(&config).expect("failed to open HallelujahIME engine");
    let sync_elapsed = t0.elapsed();
    engine.wait_until_ready();
    let ready_elapsed = t0.elapsed();

    println!("=== HallelujahIME-Win Interactive Engine REPL ===");
    println!(
        "  Words: {} | Hot prefixes: {} | Sync load: {:.2} ms | Ready: {:.2} ms",
        engine.prefix_index().len(),
        engine.prefix_index().hot_prefix_count(),
        ms(sync_elapsed),
        ms(ready_elapsed)
    );
    if let Some(sc) = engine.spellcheck_state() {
        let phonex_status = match &sc.phonex_error {
            None => "ok",
            Some(_) => "disabled",
        };
        println!(
            "  Spellcheck: SymSpell vocab={} | Phonex={} | Substitutions: in-memory (no repo files modified)",
            sc.checker.symspell().len(),
            phonex_status
        );
    }
    println!("  Type English prefix, typo, pinyin, or :help for commands (:q to quit).\n");

    let mut top_limit = DEFAULT_TOP_LIMIT;
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut line = String::new();

    loop {
        print!("> ");
        if stdout.flush().is_err() {
            break;
        }
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => {
                println!();
                break;
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("Input error: {err}");
                break;
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with(':') || trimmed == "exit" {
            if handle_command(&engine, trimmed, &mut top_limit) {
                break;
            }
        } else {
            run_query(&engine, trimmed, top_limit);
        }
    }
}
