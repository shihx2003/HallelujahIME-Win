//! Integration tests against the bundled offline dictionary and Phonex assets.

use std::path::PathBuf;
use std::time::Instant;

use hallelujah_engine::{
    phonex, vk, Engine, EngineConfig, InputSession, KeyInput, PhonexIndex, DEFAULT_PREFIX_LIMIT,
};
use hallelujah_protocol::{CandidateSource, KeyAction};

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
}

fn open_real_engine() -> Engine {
    let config = EngineConfig::from_assets_dir(assets_dir());
    let engine = Engine::open_blocking(&config).unwrap_or_else(|err| panic!("open engine: {err}"));
    if let Some(state) = engine.spellcheck_state() {
        assert_eq!(state.phonex_error, None, "phonex failed to load");
    }
    engine
}

#[test]
fn real_dictionary_core_flows() {
    let engine = open_real_engine();
    assert!(
        engine.prefix_index().len() >= 140_000,
        "expected ~140k words, got {}",
        engine.prefix_index().len()
    );

    // 1. `alg` -> top prefix completions include `algorithm` + [IPA] & Chinese translation.
    let alg = engine.candidates("alg");
    assert_eq!(alg[0].word, "alg");
    assert_eq!(alg[0].source, CandidateSource::Exact);
    assert!(
        alg.iter()
            .take(5)
            .any(|item| item.word == "algorithm" && item.source == CandidateSource::Prefix),
        "alg top 5: {alg:?}"
    );
    let annotation = engine
        .annotation("algorithm")
        .expect("algorithm must have annotation");
    assert!(
        !annotation.ipa.is_empty(),
        "algorithm IPA must be non-empty"
    );
    assert!(
        annotation.translations.iter().any(|t| t.contains("算法")),
        "unexpected algorithm translations: {:?}",
        annotation.translations
    );

    // 2. `suanfa` -> includes `algorithm` (pinyin reverse-lookup).
    let suanfa = engine.candidates("suanfa");
    assert!(
        suanfa
            .iter()
            .any(|item| item.word == "algorithm" && item.source == CandidateSource::Pinyin),
        "suanfa candidates: {suanfa:?}"
    );

    for spelling in ["shuiwen", "shuiwenxue", "shuixue"] {
        let words = engine.candidates(spelling);
        assert_eq!(words[0].word, spelling);
        assert!(
            words
                .iter()
                .any(|item| item.word == "hydrology" && item.source == CandidateSource::Pinyin),
            "{spelling}: {words:?}"
        );
    }

    // 3. `kerrage` / `cerrage` -> includes `courage` (phonex fuzzy sound).
    for typo in ["kerrage", "cerrage"] {
        let suggestions = engine.candidates(typo);
        assert!(
            suggestions.iter().any(|item| item.word == "courage"),
            "{typo} candidates: {suggestions:?}"
        );
    }

    // 4. SymSpell typo correction.
    for (typo, expected) in [
        ("conectivity", "connectivity"),
        ("algoritm", "algorithm"),
        ("definately", "definitely"),
    ] {
        let suggestions = engine.candidates(typo);
        assert!(
            suggestions.iter().any(|item| item.word == expected),
            "{typo} candidates: {suggestions:?}"
        );
    }

    // 5. `Alg` -> preserves capitalization (`Algorithm`).
    let alg_cap = engine.candidates("Alg");
    assert_eq!(alg_cap[0].word, "Alg");
    assert!(
        alg_cap.iter().take(5).any(|item| item.word == "Algorithm"),
        "Alg candidates: {alg_cap:?}"
    );

    // 6. Text-Expander `yem` -> `you expand me`.
    engine
        .add_substitution("yem", "you expand me")
        .expect("add substitution");
    let yem = engine.candidates("yem");
    assert_eq!(yem[0].word, "you expand me");
    assert_eq!(yem[0].source, CandidateSource::TextExpander);

    // 7. End-to-end session flow with real engine.
    let mut session = InputSession::default();
    for ch in ['a', 'l', 'g'] {
        let out = session.handle_key(&engine, KeyInput::letter(ch));
        assert_eq!(out.action, KeyAction::UpdateComposition);
    }
    let out = session.handle_key(&engine, KeyInput::key_down(vk::RIGHT, None));
    assert_eq!(out.text, "algorithm");
    assert!(out.snapshot.active_annotation.is_some());
    let committed = session.handle_key(&engine, KeyInput::key_down(vk::SPACE, Some(' ')));
    assert_eq!(committed.action, KeyAction::Commit);
    assert_eq!(committed.text, "algorithm ");
}

#[test]
fn real_phonex_table_matches_native_encoder() {
    let phonex_path = assets_dir().join("phonex_encoded_words.json");
    let index = PhonexIndex::load(&phonex_path).expect("load phonex json");
    assert!(
        index.len() > 10_000,
        "unexpected bucket count: {}",
        index.len()
    );
    for word in [
        "courage",
        "awesome",
        "algorithm",
        "connectivity",
        "knight",
        "phone",
        "wright",
    ] {
        let code = phonex(word);
        assert!(
            index.bucket(&code).any(|candidate| candidate == word),
            "word '{word}' (code '{code}') missing from its own bucket"
        );
    }
}

#[test]
fn real_prefix_lookup_is_sub_50us_average() {
    let engine = open_real_engine();
    let index = engine.prefix_index();
    let queries = [
        "a", "s", "t", "co", "pr", "alg", "con", "def", "cour", "algo", "algor", "connect",
        "method", "result", "paper", "system", "model", "data", "net", "perf",
    ];
    // Warm up caches.
    for query in queries {
        let _ = index.top_k_indices(query, DEFAULT_PREFIX_LIMIT);
    }
    let rounds = 200usize;
    let started = Instant::now();
    let mut total_hits = 0usize;
    for _ in 0..rounds {
        for query in queries {
            total_hits += index.top_k_indices(query, DEFAULT_PREFIX_LIMIT).len();
        }
    }
    let avg_us = started.elapsed().as_secs_f64() * 1_000_000.0 / (rounds * queries.len()) as f64;
    assert!(total_hits > 0);
    println!(
        "prefix lookup avg over {} queries: {:.2} us",
        rounds * queries.len(),
        avg_us
    );
    // Keep assertion generous for debug builds while validating hot-path speed.
    let threshold_us = if cfg!(debug_assertions) { 500.0 } else { 50.0 };
    assert!(
        avg_us < threshold_us,
        "prefix lookup average {avg_us:.2} us exceeded threshold {threshold_us:.1} us"
    );
}
