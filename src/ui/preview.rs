//! What a file looks like when it isn't opened in the editor: its picture, a Quick Look thumbnail (macOS), its first
//! lines of text, or a card saying what it is. Used by the preview tab and by the hover card in Files and Changes.
//!
//! Every file is put in one `Family` by its extension. The family decides whether the app draws it directly, asks
//! Quick Look for a thumbnail, reads its text, or shows only a card. An extension the app doesn't know is text, and
//! its first bytes decide: a NUL byte, or many control characters, makes it binary.
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};

/// Lines of text on the hover card, and in the preview tab (which also shows a longer excerpt).
pub const HOVER_LINES: usize = 12;
pub const TAB_LINES: usize = 400;
/// Quick Look thumbnail sizes: small for the hover card, large for the tab.
pub const HOVER_THUMB: u32 = 600;
pub const TAB_THUMB: u32 = 1200;
/// Bytes read from the start of a file for its text. Enough for a screen of code, cheap to read on every hover.
const HEAD_BYTES: usize = 64 * 1024;
/// Longest line shown; the rest is cut off with an ellipsis.
const LINE_CHARS: usize = 200;

/// What kind of file this is, from its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Decoded by the app itself (png, jpg, gif, webp, bmp). Shown as the file.
    Image,
    /// SVG: text on disk, drawn by the app as a picture.
    Vector,
    /// Camera, scan and icon formats (tif, heic, avif, ico, icns, raw…). Quick Look on macOS.
    Picture,
    /// Layered design files (psd, ai, sketch, fig, xd). Quick Look on macOS.
    Design,
    /// Documents, sheets, slides and books (pdf, Office, OpenDocument, iWork, epub). Quick Look on macOS.
    Page,
    /// Video (mp4, mov, mkv…). A frame from Quick Look on macOS.
    Video,
    /// Audio (mp3, wav, flac…). Only its kind and size: there is no picture of a sound.
    Audio,
    /// Fonts (ttf, otf, woff…). Quick Look on macOS draws a sample.
    Font,
    /// Archives and packages (zip, tar.gz, dmg, jar, apk…). Only its kind and size.
    Archive,
    /// Compiled code and libraries (exe, dll, so, dylib, class, wasm…). Only its kind and size.
    Program,
    /// Databases and raw data (db, sqlite, bin). Only its kind and size.
    Data,
    /// No known binary extension: text, unless the bytes say otherwise.
    Text,
}

impl Family {
    /// Opened as a picture by the app (no Quick Look).
    pub fn is_picture(self) -> bool { matches!(self, Family::Image | Family::Vector) }
    /// Drawn by Quick Look on macOS, when it can.
    pub fn quick_look(self) -> bool { matches!(self, Family::Picture | Family::Design | Family::Page | Family::Video | Family::Font) }
}

fn ext(path: &Path) -> String { path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }
fn name_of(path: &Path) -> String { path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }

fn family_of_ext(e: &str) -> Family {
    match e {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => Family::Image,
        "svg" => Family::Vector,
        "tif" | "tiff" | "heic" | "heif" | "avif" | "ico" | "icns" | "jfif" | "jpe" | "raw" | "cr2" | "nef" | "dng" | "arw" => Family::Picture,
        "psd" | "ai" | "sketch" | "fig" | "xd" => Family::Design,
        "pdf" | "doc" | "docx" | "odt" | "pages" | "xls" | "xlsx" | "xlsm" | "ods" | "numbers" | "ppt" | "pptx" | "odp" | "xps" | "epub" | "mobi" => Family::Page,
        "mp4" | "mov" | "avi" | "mkv" | "webm" | "m4v" | "wmv" | "flv" | "3gp" | "mpg" | "mpeg" => Family::Video,
        "mp3" | "wav" | "aac" | "flac" | "ogg" | "m4a" | "aiff" | "wma" | "opus" => Family::Audio,
        "ttf" | "otf" | "ttc" | "woff" | "woff2" | "eot" => Family::Font,
        "zip" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "tar" | "dmg" | "iso" | "pkg" | "jar" | "war" | "aar" | "apk" | "ipa" => Family::Archive,
        "exe" | "dll" | "so" | "dylib" | "o" | "a" | "lib" | "class" | "wasm" | "pyc" | "pyd" | "node" => Family::Program,
        "db" | "sqlite" | "sqlite3" | "bin" => Family::Data,
        _ => Family::Text,
    }
}

/// The family of a file name (`"report.PDF"` is a Page).
pub fn family_of_name(name: &str) -> Family { family_of_ext(&Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()) }
pub fn family(path: &Path) -> Family { family_of_ext(&ext(path)) }

/// Pictures the app draws itself. Used to decide whether a preview tab needs a thumbnail at all.
pub fn is_image(path: &Path) -> bool { family(path).is_picture() }
/// Files the editor doesn't open: anything whose family isn't text.
pub fn is_binary_name(path: &Path) -> bool { family(path) != Family::Text }

pub fn cache_dir() -> PathBuf { crate::store::dir().join("preview-cache") }

/// Kind shown under a preview ("PDF document", "ZIP archive", "MP4 video"…).
pub fn kind(path: &Path) -> String { kind_of_name(&name_of(path)) }

pub fn kind_of_name(name: &str) -> String {
    let e = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if e.is_empty() { return "File".into(); }
    let up = e.to_uppercase();
    match family_of_ext(&e) {
        Family::Image | Family::Picture => format!("{up} image"),
        Family::Vector => "SVG image".into(),
        Family::Design => format!("{up} design"),
        Family::Page => match e.as_str() {
            "pdf" => "PDF document".into(),
            "xls" | "xlsx" | "xlsm" | "ods" | "numbers" => format!("{up} spreadsheet"),
            "ppt" | "pptx" | "odp" => format!("{up} presentation"),
            "epub" | "mobi" => format!("{up} book"),
            _ => format!("{up} document"),
        },
        Family::Video => format!("{up} video"),
        Family::Audio => format!("{up} audio"),
        Family::Font => format!("{up} font"),
        Family::Archive => match e.as_str() {
            "dmg" | "iso" => format!("{up} disk image"),
            "pkg" | "jar" | "war" | "aar" | "apk" | "ipa" => format!("{up} package"),
            _ => format!("{up} archive"),
        },
        Family::Program => format!("{up} program"),
        Family::Data => format!("{up} database"),
        Family::Text => format!("{up} file"),
    }
}

/// What a preview is of: a file on disk, a file as a commit recorded it, or nothing (deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    /// `path` as commit `hash` of the repository at `root` has it.
    Blob { root: PathBuf, hash: String, path: String },
    /// A file that has no content to show. `note` says why.
    Gone { path: String, note: &'static str },
}

impl Target {
    /// The file's name, for the card's title and its kind.
    pub fn name(&self) -> String {
        match self {
            Target::File(p) => name_of(p),
            Target::Blob { path, .. } | Target::Gone { path, .. } => path.rsplit('/').next().unwrap_or(path).to_string(),
        }
    }
}

/// What a preview draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// The file itself, drawn by the app.
    Picture(PathBuf),
    /// A Quick Look thumbnail (macOS).
    Thumbnail(PathBuf),
    /// The first lines of a text file, tabs expanded and control characters removed.
    Text(Vec<String>),
    /// Nothing to draw. The note says what to do instead.
    Note(String),
    /// A text file with no bytes.
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub content: Content,
    /// The file's size in bytes, when it is known.
    pub size: Option<u64>,
}

const NO_PREVIEW: &str = "No preview for this file type";
const NO_QUICK_LOOK: &str = "No preview on this system (Quick Look is macOS only)";
const BINARY: &str = "Binary file · no text preview";

/// Works out what a target shows. It runs off the UI thread: it reads at most `HEAD_BYTES` of text, and Quick Look
/// thumbnails are cached, so hovering the same file again is instant.
pub fn load(target: &Target, lines: usize, thumb: u32) -> Loaded {
    match target {
        Target::Gone { note, .. } => Loaded { content: Content::Note((*note).into()), size: None },
        Target::File(path) => match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => Loaded { content: Content::Note("A folder".into()), size: None },
            Ok(meta) => Loaded { content: content_of_file(path, family(path), lines, thumb), size: Some(meta.len()) },
            Err(_) => Loaded { content: Content::Note("This file is no longer on disk".into()), size: None },
        },
        Target::Blob { hash, path, root } => match crate::git::blob_at(root, hash, path) {
            Ok(bytes) => {
                let name = target.name();
                let family = family_of_name(&name);
                let content = if family.is_picture() || family.quick_look() {
                    // Pictures and Quick Look read a file, so the committed bytes go to the cache first.
                    match cache_blob(hash, path, &bytes) {
                        Some(file) => content_of_file(&file, family, lines, thumb),
                        None => Content::Note("Could not prepare this file for preview".into()),
                    }
                } else {
                    content_of_bytes(family, &bytes, lines)
                };
                Loaded { content, size: Some(bytes.len() as u64) }
            }
            Err(_) => Loaded { content: Content::Note("Could not read this file from the commit".into()), size: None },
        },
    }
}

fn content_of_file(path: &Path, family: Family, lines: usize, thumb: u32) -> Content {
    if family.is_picture() { return Content::Picture(path.to_path_buf()); }
    if family.quick_look() {
        return match quick_look(path, thumb) {
            Some(png) => Content::Thumbnail(png),
            None if cfg!(target_os = "macos") => Content::Note(format!("{NO_PREVIEW} · open it in the default app")),
            None => Content::Note(format!("{NO_QUICK_LOOK} · open it in the default app")),
        };
    }
    if family != Family::Text { return Content::Note(format!("{NO_PREVIEW} · open it in the default app")); }
    let mut head = Vec::with_capacity(HEAD_BYTES);
    let read = std::fs::File::open(path).and_then(|f| f.take(HEAD_BYTES as u64 + 1).read_to_end(&mut head));
    match read {
        Ok(_) => {
            // One byte past the limit was read only to learn that the file goes on.
            let truncated = head.len() > HEAD_BYTES;
            head.truncate(HEAD_BYTES);
            text_content(&head, truncated, lines)
        }
        Err(_) => Content::Note("Could not read this file".into()),
    }
}

fn content_of_bytes(family: Family, bytes: &[u8], lines: usize) -> Content {
    if family != Family::Text { return Content::Note(format!("{NO_PREVIEW} · open it in the default app")); }
    let head = &bytes[..bytes.len().min(HEAD_BYTES)];
    text_content(head, bytes.len() > HEAD_BYTES, lines)
}

/// Text from the first bytes of a file. `truncated`: the file continues past these bytes.
fn text_content(head: &[u8], truncated: bool, lines: usize) -> Content {
    if head.is_empty() { return Content::Empty; }
    if looks_binary(head) { return Content::Note(format!("{BINARY} · open it in the default app")); }
    let text = String::from_utf8_lossy(head);
    let mut out: Vec<String> = text.lines().map(clean_line).collect();
    // The last line of a cut-off read may be half a line; it's left out unless it's the only one.
    if truncated && !head.ends_with(b"\n") && out.len() > 1 { out.pop(); }
    out.truncate(lines);
    Content::Text(out)
}

/// Binary when there's a NUL byte, many control characters, or many bytes that aren't valid UTF-8.
pub fn looks_binary(head: &[u8]) -> bool {
    if head.contains(&0) { return true; }
    let controls = head.iter().filter(|b| b.is_ascii_control() && !matches!(**b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b)).count();
    if controls * 20 > head.len() { return true; }
    let text = String::from_utf8_lossy(head);
    let bad = text.chars().filter(|c| *c == '\u{FFFD}').count();
    bad * 20 > text.chars().count()
}

/// One line for display: tabs become four spaces, invisible and bidi-control characters go (the hidden-character
/// check in Changes flags the same ones), and the line is cut at `LINE_CHARS`.
pub fn clean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len().min(LINE_CHARS * 2));
    let mut n = 0;
    for c in line.chars() {
        if n >= LINE_CHARS { out.push('…'); break; }
        match c {
            '\t' => { out.push_str("    "); n += 4; }
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => {}
            c if c.is_control() => {}
            c => { out.push(c); n += 1; }
        }
    }
    out
}

fn digest(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A committed file's bytes written under the cache, so a picture or Quick Look can read them as a file.
fn cache_blob(hash: &str, path: &str, bytes: &[u8]) -> Option<PathBuf> {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let dir = cache_dir().join("blobs");
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join(if ext.is_empty() { digest(&format!("{hash}:{path}")) } else { format!("{}.{ext}", digest(&format!("{hash}:{path}"))) });
    if !file.exists() { std::fs::write(&file, bytes).ok()?; }
    Some(file)
}

/// A Quick Look thumbnail of `path` as PNG (macOS). Cached by path, modification time, size and width, so each
/// file is drawn once; a file Quick Look can't draw is remembered too, so it isn't retried on every hover.
pub fn quick_look(path: &Path, px: u32) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") { return None; }
    let meta = std::fs::metadata(path).ok()?;
    let stamp = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let dir = cache_dir().join("thumbs").join(digest(&format!("{}|{stamp}|{}|{px}", path.display(), meta.len())));
    if let Some(png) = png_in(&dir) { return Some(png); }
    if dir.join("failed").exists() { return None; }
    std::fs::create_dir_all(&dir).ok()?;
    // One qlmanage per file at a time (a hover and a tab can ask together), and never for long: Quick Look's
    // plugins can hang on a file, and a hung helper per hover once piled up by the dozen.
    if !IN_FLIGHT.lock().ok()?.insert(dir.clone()) { return None; }
    let size = px.to_string();
    let ok = Command::new("qlmanage").args(["-t", "-s", size.as_str(), "-o"]).arg(&dir).arg(path)
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok().and_then(|mut child| {
            let started = std::time::Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return Some(status.success()),
                    Ok(None) if started.elapsed() < QUICK_LOOK_TIMEOUT => std::thread::sleep(std::time::Duration::from_millis(25)),
                    _ => { let _ = child.kill(); let _ = child.wait(); return None; }
                }
            }
        }).unwrap_or(false);
    if let Ok(mut set) = IN_FLIGHT.lock() { set.remove(&dir); }
    let thumb = if ok { png_in(&dir) } else { None };
    if thumb.is_none() { let _ = std::fs::write(dir.join("failed"), b""); }
    thumb
}

/// Thumbnails being made right now, by cache folder.
static IN_FLIGHT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> = std::sync::LazyLock::new(Default::default);
/// Longer than any thumbnail should take; a plugin that hasn't answered by then is stuck.
const QUICK_LOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

fn png_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_extension_has_one_family() {
        let cases = [
            ("a.png", Family::Image), ("a.JPG", Family::Image), ("a.webp", Family::Image), ("a.svg", Family::Vector),
            ("a.tiff", Family::Picture), ("a.heic", Family::Picture), ("a.ico", Family::Picture), ("a.cr2", Family::Picture),
            ("a.psd", Family::Design), ("a.ai", Family::Design), ("a.fig", Family::Design),
            ("a.pdf", Family::Page), ("a.docx", Family::Page), ("a.xlsx", Family::Page), ("a.pptx", Family::Page), ("a.epub", Family::Page),
            ("a.mp4", Family::Video), ("a.mov", Family::Video), ("a.mp3", Family::Audio), ("a.flac", Family::Audio),
            ("a.woff2", Family::Font), ("a.zip", Family::Archive), ("a.tar.gz", Family::Archive), ("a.dmg", Family::Archive),
            ("a.dll", Family::Program), ("a.class", Family::Program), ("a.sqlite", Family::Data), ("a.bin", Family::Data),
            // Text that shares an extension with binary formats stays text, decided by its bytes.
            ("id.key", Family::Text), ("model.obj", Family::Text), ("notes.rtf", Family::Text), ("data.csv", Family::Text),
            ("Makefile", Family::Text), (".env", Family::Text), ("main.rs", Family::Text),
        ];
        for (name, want) in cases {
            assert_eq!(family_of_name(name), want, "{name}");
        }
    }

    #[test]
    fn kinds_read_naturally() {
        assert_eq!(kind_of_name("report.pdf"), "PDF document");
        assert_eq!(kind_of_name("sheet.XLSX"), "XLSX spreadsheet");
        assert_eq!(kind_of_name("clip.mp4"), "MP4 video");
        assert_eq!(kind_of_name("pack.tar.gz"), "GZ archive");
        assert_eq!(kind_of_name("image.dmg"), "DMG disk image");
        assert_eq!(kind_of_name("LICENSE"), "File");
        assert_eq!(kind_of_name("server.log"), "LOG file");
    }

    #[test]
    fn binary_detection_uses_the_bytes() {
        assert!(looks_binary(b"\x7fELF\x02\x01\x01\x00"));
        assert!(looks_binary(&[b'a', 0x01, 0x02, 0x03, 0x04, 0x05, b'b', b'c', b'd', b'e', b'f', b'g', b'h', b'i', b'j', b'k', b'l', b'm', b'n', b'o', b'p']));
        assert!(!looks_binary("fn main() {\n\treturn;\n}\n".as_bytes()));
        assert!(!looks_binary("héllo wörld\r\n".as_bytes()));
        assert!(!looks_binary(b"\x1b[31mcolored\x1b[0m\n"));
    }

    #[test]
    fn lines_are_cleaned_and_cut() {
        assert_eq!(clean_line("a\tb"), "a    b");
        assert_eq!(clean_line("x\u{202E}y\u{200B}z"), "xyz");
        let long = "x".repeat(LINE_CHARS + 50);
        let cut = clean_line(&long);
        assert_eq!(cut.chars().count(), LINE_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn text_drops_a_partial_last_line_only_when_cut_off() {
        assert_eq!(text_content(b"one\ntwo\nthr", true, 10), Content::Text(vec!["one".into(), "two".into()]));
        assert_eq!(text_content(b"one\ntwo\n", false, 10), Content::Text(vec!["one".into(), "two".into()]));
        assert_eq!(text_content(b"one\ntwo\nthree", false, 2), Content::Text(vec!["one".into(), "two".into()]));
        assert_eq!(text_content(b"", false, 2), Content::Empty);
    }

    #[test]
    fn targets_name_themselves() {
        assert_eq!(Target::File(PathBuf::from("/p/src/main.rs")).name(), "main.rs");
        assert_eq!(Target::Blob { root: PathBuf::from("/p"), hash: "abc123".into(), path: "docs/a.pdf".into() }.name(), "a.pdf");
        assert_eq!(Target::Gone { path: "old/b.txt".into(), note: "Deleted" }.name(), "b.txt");
    }
}
