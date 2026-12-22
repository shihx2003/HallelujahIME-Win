//! Offscreen Direct2D screenshot generator for Plan A Preferences visual verification.
//!
//! Run with:
//!   cargo run -p hallelujah-ui --example prefs_capture

use std::fs;
use std::path::{Path, PathBuf};

use hallelujah_protocol::SessionConfig;
use hallelujah_ui::prefs_model::{PrefsPage, PrefsState};
use hallelujah_ui::{capture_prefs_view_bgra, Preferences};

const CAPTURE_DPI: u32 = 144; // 150% DPI scaling check (1080x780 px)

fn default_out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("target")
        .join("prefs-preview")
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in bytes {
        s1 = (s1 + b as u32) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    (s2 << 16) | s1
}

fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_png_from_bgra(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter type: None
        let row = &bgra[y * row_bytes..(y + 1) * row_bytes];
        for px in row.as_chunks::<4>().0 {
            raw.push(px[2]); // R
            raw.push(px[1]); // G
            raw.push(px[0]); // B
            raw.push(0xFF); // Opaque A
        }
    }

    // Minimal valid zlib stream using uncompressed DEFLATE stored blocks.
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: no dict, fastest, check bits ok ((0x7801 % 31) == 0)
    let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let is_last = u8::from(i + 1 == chunks.len());
        zlib.push(is_last); // BFINAL | BTYPE=00 (stored)
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &zlib);
    write_chunk(&mut png, b"IEND", &[]);
    png
}

fn sample_prefs(vertical: bool) -> Preferences {
    Preferences {
        config: SessionConfig {
            vertical,
            highlight_completion: true,
            commit_word_with_space: true,
            show_annotation: true,
            pinyin: true,
            raw_position: 2,
            grid_columns: 7,
            switch_shortcut: hallelujah_protocol::SwitchShortcut::default_shift_caps(),
        },
        substitutions: vec![
            ("brb".into(), "be right back".into()),
            ("btw".into(), "by the way".into()),
            ("cf".into(), "confer / compare with".into()),
            ("eg".into(), "for example".into()),
            ("etal".into(), "et al.".into()),
            ("ie".into(), "that is".into()),
            ("imho".into(), "in my humble opinion".into()),
            ("intro".into(), "In this paper, we investigate".into()),
            ("nlp".into(), "natural language processing".into()),
            ("rmse".into(), "root mean square error".into()),
            ("sota".into(), "state of the art".into()),
            ("ty".into(), "thank you".into()),
        ],
    }
}

fn render_and_save(
    out_dir: &Path,
    name: &str,
    state: &mut PrefsState,
) -> Result<(), Box<dyn std::error::Error>> {
    let (w, h, bgra) = capture_prefs_view_bgra(state, CAPTURE_DPI)?;
    let png = encode_png_from_bgra(w, h, &bgra);
    let path = out_dir.join(name);
    fs::write(&path, png)?;
    println!("Saved {} ({}x{})", path.display(), w, h);
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(default_out_dir);
    fs::create_dir_all(&out_dir)?;

    // 1. Appearance - Vertical
    let mut v = PrefsState::from_preferences(sample_prefs(true));
    v.page = PrefsPage::Appearance;
    render_and_save(&out_dir, "appearance-vertical.png", &mut v)?;

    // 2. Appearance - Horizontal (7 columns)
    let mut h = PrefsState::from_preferences(sample_prefs(false));
    h.page = PrefsPage::Appearance;
    render_and_save(&out_dir, "appearance-horizontal.png", &mut h)?;

    // 3. Typing (with raw_position = 2 highlighted in live order chips)
    let mut t = PrefsState::from_preferences(sample_prefs(true));
    t.page = PrefsPage::Typing;
    render_and_save(&out_dir, "typing.png", &mut t)?;

    // 4. Substitutions (12 academic/everyday rules with scrollbar & selected row)
    let mut s = PrefsState::from_preferences(sample_prefs(true));
    s.page = PrefsPage::Substitutions;
    s.selected_key = Some("etal".into());
    render_and_save(&out_dir, "substitutions.png", &mut s)?;

    Ok(())
}
