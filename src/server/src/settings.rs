use hallelujah_protocol::SessionConfig;
use std::{fs, io, path::Path};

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
        "[input]\nlayout={}\nannotations={}\nhighlight={}\nspace={}\n",
        if config.vertical { "list" } else { "grid" },
        config.show_annotation,
        config.highlight_completion,
        config.commit_word_with_space
    )
}

pub fn save(path: &Path, config: SessionConfig) -> io::Result<()> {
    let temp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    fs::write(&temp, encode(config))?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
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
}
