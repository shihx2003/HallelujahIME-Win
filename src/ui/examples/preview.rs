//! Standalone visual preview of the Direct2D 1.1 / DirectWrite Verdant candidate popup.
//!
//! Run with:
//!   cargo run --release -p hallelujah-ui --example preview
//! Optional flags:
//!   --expanded          Preview the multi-row expanded candidate grid.
//!   --auto-close-ms N   Exit automatically after N milliseconds (useful for smoke tests).

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use hallelujah_protocol::{
    CandidateItem, CandidateSource, CaretRect, PanelSnapshot, WordAnnotation,
};
use hallelujah_ui::{start_ui_thread, Theme, UiConfig, UiEvent};

fn sample_entries() -> Vec<(&'static str, u64, &'static str, &'static [&'static str])> {
    vec![
        ("algorithm", 16_455_284, "ˈælgərɪðəm", &["n. 算法"]),
        (
            "algorithms",
            10_105_789,
            "ˈælgərɪðəmz",
            &["n. 算法（复数）"],
        ),
        ("algebra", 6_837_784, "ˈælʤəbrə", &["n. 代数学"]),
        (
            "algebraic",
            2_262_216,
            "ælʤəˈbreɪk",
            &["adj. 代数的；代数学的"],
        ),
        ("algeria", 6_407_167, "æˈlʤɪriə", &["n. 阿尔及利亚"]),
        ("algae", 2_068_644, "ˈælʤi", &["n. 水藻；海藻"]),
        ("algebras", 966_368, "ˈælʤəbrəz", &["n. 代数（复数）"]),
        ("algonquin", 786_386, "ælˈgɑŋkwɪn", &["n. 阿尔冈琴族"]),
        ("algorithmic", 612_400, "ˌælgəˈrɪðmɪk", &["adj. 算法的"]),
        ("algarve", 1_128_444, "ˈælgɑːrv", &["n. 阿尔加维（葡萄牙）"]),
        ("algiers", 530_120, "ælˈʤɪrz", &["n. 阿尔及尔"]),
        ("algebraically", 214_800, "ˌælʤəˈbreɪkli", &["adv. 代数地"]),
        ("algol", 180_500, "ˈælɡɒl", &["n. 大陵五；ALGOL语言"]),
        ("algerian", 412_300, "ælˈʤɪriən", &["adj. 阿尔及利亚的"]),
    ]
}

fn build_snapshot(
    entries: &[(&str, u64, &str, &[&str])],
    active_index: usize,
    expanded: bool,
) -> PanelSnapshot {
    let candidates = entries
        .iter()
        .map(|(word, freq, _, _)| CandidateItem::new(*word, CandidateSource::Prefix, *freq))
        .collect();
    let active_annotation = entries
        .get(active_index)
        .map(|(_, _, ipa, gloss)| WordAnnotation {
            ipa: (*ipa).to_string(),
            translations: gloss.iter().map(|s| (*s).to_string()).collect(),
        });
    PanelSnapshot {
        typed_prefix: "alg".into(),
        preedit: "alg".to_string(),
        candidates,
        active_index,
        grid_columns: 7,
        grid_expanded: expanded,
        visible_row_offset: 0,
        active_annotation,
        ..Default::default()
    }
}

fn parse_args() -> (bool, Option<u64>) {
    let mut expanded = false;
    let mut auto_close_ms = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--expanded" => expanded = true,
            "--auto-close-ms" => {
                if let Some(val) = args.next() {
                    auto_close_ms = val.parse::<u64>().ok();
                }
            }
            _ => {}
        }
    }
    (expanded, auto_close_ms)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (expanded, auto_close_ms) = parse_args();
    let entries = sample_entries();
    let mut active_index = 0usize;
    let mut show_annotations = true;

    let config = UiConfig {
        theme: Theme::verdant(),
        show_tray: true,
        initial_show_annotations: show_annotations,
        initial_switch_shortcut: hallelujah_protocol::SwitchShortcut::Disabled,
        tray_tooltip: "HallelujahIME-Win (Preview)".to_string(),
    };

    let (handle, rx, join) = start_ui_thread(config)?;
    let caret = CaretRect::new(420, 320, 422, 342, 96);
    handle.update_panel(
        build_snapshot(&entries, active_index, expanded),
        Some(caret),
    );

    println!("HallelujahIME-Win Verdant candidate popup preview is running.");
    println!("  Click any candidate to highlight it and update its [IPA] + gloss.");
    println!("  Right-click the green 'H' tray icon to toggle annotations or exit.");

    let deadline = auto_close_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
    loop {
        let timeout = match deadline {
            Some(end) => end.saturating_duration_since(Instant::now()),
            None => Duration::from_millis(250),
        };
        if deadline.is_some() && timeout.is_zero() {
            handle.quit();
            break;
        }

        match rx.recv_timeout(timeout) {
            Ok(UiEvent::CandidateClicked { index, .. }) => {
                if index < entries.len() {
                    active_index = index;
                    println!("Clicked candidate #{}: {}", index + 1, entries[index].0);
                    handle.update_panel(build_snapshot(&entries, active_index, expanded), None);
                }
            }
            Ok(UiEvent::CandidateHovered { index: None, .. }) => {}
            Ok(UiEvent::CandidateHovered {
                index: Some(index), ..
            }) => {
                if let Some((word, ..)) = entries.get(index) {
                    println!("Hovered candidate #{}: {}", index + 1, word);
                }
            }
            Ok(UiEvent::TraySettings | UiEvent::SaveSettings { .. }) => {}
            Ok(UiEvent::TrayToggleAnnotations) => {
                show_annotations = !show_annotations;
                handle.set_show_annotations_checked(show_annotations);
                println!("Show IPA & Translations: {show_annotations}");
            }
            Ok(UiEvent::TrayReloadSubstitutions) => {
                println!("Tray action: Reload Substitutions");
            }
            Ok(UiEvent::TrayOpenDataDir) => {
                println!("Tray action: Open Data Folder");
            }
            Ok(UiEvent::TrayExit) => {
                println!("Tray exit requested.");
                handle.quit();
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = join.join();
    Ok(())
}
