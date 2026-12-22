use hallelujah_protocol::{SessionConfig, SwitchShortcut};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

fn parse(contents: &str) -> SessionConfig {
    let mut config = SessionConfig {
        vertical: true,
        ..Default::default()
    };
    for line in contents.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "skin" if matches!(value, "green-vertical" | "green-horizontal") => {
                config.vertical = value == "green-vertical"
            }
            "grid_columns" => config.grid_columns = value.parse::<usize>().unwrap_or(7).clamp(5, 9),
            "pinyin" => config.pinyin = value.parse().unwrap_or(config.pinyin),
            "raw_position" => config.raw_position = value.parse::<usize>().unwrap_or(1).clamp(1, 9),
            "layout" if matches!(value, "list" | "grid") => config.vertical = value == "list",
            "annotations" => {
                config.show_annotation = value.parse().unwrap_or(config.show_annotation)
            }
            "highlight" => {
                config.highlight_completion = value.parse().unwrap_or(config.highlight_completion)
            }
            "space" => {
                config.commit_word_with_space =
                    value.parse().unwrap_or(config.commit_word_with_space)
            }
            "switch_shortcut" => {
                if let Some(parsed) = SwitchShortcut::parse_ini(value) {
                    config.switch_shortcut = parsed;
                }
            }
            _ => {}
        }
    }
    config
}

pub fn load(path: &Path) -> SessionConfig {
    parse(&fs::read_to_string(path).unwrap_or_default())
}

fn encode(config: SessionConfig) -> String {
    format!(
        "[input]\nskin={}\ngrid_columns={}\npinyin={}\nraw_position={}\nannotations={}\nhighlight={}\nspace={}\nswitch_shortcut={}\n",
        if config.vertical { "green-vertical" } else { "green-horizontal" },
        config.grid_columns,
        config.pinyin,
        config.raw_position,
        config.show_annotation,
        config.highlight_completion,
        config.commit_word_with_space,
        config.switch_shortcut.to_ini_value(),
    )
}

pub fn save(path: &Path, config: SessionConfig) -> io::Result<()> {
    let temp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(encode(config).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[test]
fn preferences_round_trip() {
    assert!(parse("layout=unknown").vertical);
    let grid = parse("layout=grid\nannotations=false\nhighlight=false\nspace=false");
    assert!(
        !grid.vertical
            && !grid.show_annotation
            && !grid.highlight_completion
            && !grid.commit_word_with_space
    );
    assert_eq!(parse(&encode(grid)), grid);
    let list = parse("layout=list\ngrid_columns=2\nraw_position=99\npinyin=invalid");
    assert!(list.vertical && list.pinyin);
    assert_eq!((list.grid_columns, list.raw_position), (5, 9));
    let custom = parse(
        "skin=green-horizontal\ngrid_columns=9\npinyin=false\nraw_position=3\nswitch_shortcut=both_shifts",
    );
    assert!(!custom.vertical && !custom.pinyin);
    assert_eq!((custom.grid_columns, custom.raw_position), (9, 3));
    assert_eq!(custom.switch_shortcut, SwitchShortcut::BothShifts);
    assert_eq!(parse(&encode(custom)), custom);

    let off = parse("switch_shortcut=off");
    assert_eq!(off.switch_shortcut, SwitchShortcut::Disabled);
    assert_eq!(parse(&encode(off)), off);

    let fallback = parse("switch_shortcut=invalid+garbage");
    assert_eq!(
        fallback.switch_shortcut,
        SwitchShortcut::default_shift_caps()
    );
}

#[test]
fn save_replaces_existing_file_atomically_and_cleans_temp() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("server-test-tmp")
        .join(format!("settings-save-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.ini");

    let first = SessionConfig {
        vertical: true,
        grid_columns: 7,
        pinyin: true,
        raw_position: 1,
        show_annotation: true,
        highlight_completion: true,
        commit_word_with_space: true,
        switch_shortcut: SwitchShortcut::default_shift_caps(),
    };
    save(&path, first).unwrap();
    assert_eq!(load(&path), first);

    let second = SessionConfig {
        vertical: false,
        grid_columns: 8,
        pinyin: false,
        raw_position: 4,
        show_annotation: false,
        highlight_completion: false,
        commit_word_with_space: false,
        switch_shortcut: SwitchShortcut::BothShifts,
    };
    save(&path, second).unwrap();
    assert_eq!(load(&path), second);

    let temp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    assert!(!temp.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_returns_error_when_target_is_a_directory() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("server-test-tmp")
        .join(format!("settings-dir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    assert!(save(&dir, SessionConfig::default()).is_err());
    let _ = fs::remove_dir_all(&dir);
}
