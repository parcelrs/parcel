//! Optional colorful file icons: the MIT-licensed "Symbol Icons" theme (miguelsolorio/vscode-symbols),
//! bundled with the app (MIT, see assets/symbols/LICENSE).
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static ENABLED: AtomicBool = AtomicBool::new(false);
static THEME: OnceLock<Option<Theme>> = OnceLock::new();

pub struct Theme {
    pub source: String,
    base: PathBuf,
    file: Option<PathBuf>,
    folder: Option<PathBuf>,
    names: HashMap<String, PathBuf>,
    extensions: HashMap<String, PathBuf>,
    folders: HashMap<String, PathBuf>,
}

/// Extensions that the theme maps through VS Code language ids rather than by extension.
const LANGS: &[(&str, &str)] = &[
    ("js", "javascript"), ("mjs", "javascript"), ("cjs", "javascript"), ("jsx", "javascriptreact"), ("ts", "typescript"), ("mts", "typescript"), ("tsx", "typescriptreact"),
    ("json", "json"), ("jsonc", "jsonc"), ("md", "markdown"), ("html", "html"), ("htm", "html"), ("css", "css"), ("scss", "scss"), ("less", "less"),
    ("php", "php"), ("py", "python"), ("rs", "rust"), ("go", "go"), ("yml", "yaml"), ("yaml", "yaml"), ("sh", "shellscript"), ("bash", "shellscript"), ("zsh", "shellscript"),
    ("sql", "sql"), ("xml", "xml"), ("java", "java"), ("rb", "ruby"), ("c", "c"), ("h", "c"), ("cpp", "cpp"), ("cs", "csharp"), ("swift", "swift"), ("kt", "kotlin"),
    ("vue", "vue"), ("svelte", "svelte"), ("lua", "lua"), ("dart", "dart"), ("toml", "toml"), ("ini", "ini"), ("txt", "plaintext"), ("bat", "bat"), ("ps1", "powershell"), ("dockerfile", "dockerfile"),
];

/// The theme ships inside the app (MIT, see assets/symbols/LICENSE) and is unpacked once into the data folder.
#[derive(rust_embed::RustEmbed)]
#[folder = "assets/symbols"]
struct Bundled;

fn find() -> Option<(String, PathBuf)> {
    let files: Vec<_> = Bundled::iter().collect();
    let dir = crate::store::dir().join(format!("icon-themes/symbols-{}", files.len()));
    let json = dir.join("symbol-icon-theme.json");
    if !json.exists() {
        for name in &files {
            let target = dir.join(name.as_ref());
            if let Some(parent) = target.parent() { let _ = std::fs::create_dir_all(parent); }
            if let Some(f) = Bundled::get(name) { let _ = std::fs::write(&target, f.data); }
        }
    }
    json.exists().then(|| ("Symbol Icons by Miguel Solorio (MIT)".to_string(), json))
}

fn load() -> Option<Theme> {
    let (source, json) = find()?;
    let base = json.parent()?.to_path_buf();
    let v: Value = serde_json::from_str(&crate::config::strip_jsonc(&std::fs::read_to_string(&json).ok()?)).ok()?;
    let defs: HashMap<String, PathBuf> = v["iconDefinitions"].as_object()?.iter()
        .filter_map(|(k, d)| Some((k.clone(), base.join(d["iconPath"].as_str()?.trim_start_matches("./"))))).collect();
    let map = |key: &str| -> HashMap<String, PathBuf> {
        v[key].as_object().map(|m| m.iter().filter_map(|(k, id)| Some((k.to_lowercase(), defs.get(id.as_str()?)?.clone()))).collect()).unwrap_or_default()
    };
    let mut extensions = map("fileExtensions");
    let langs = map("languageIds");
    for (ext, lang) in LANGS { if !extensions.contains_key(*ext) { if let Some(p) = langs.get(*lang) { extensions.insert(ext.to_string(), p.clone()); } } }
    Some(Theme {
        source,
        base: base.clone(),
        file: v["file"].as_str().and_then(|id| defs.get(id)).cloned(),
        folder: v["folder"].as_str().and_then(|id| defs.get(id)).cloned(),
        names: map("fileNames"),
        extensions,
        folders: map("folderNames"),
    })
}

pub fn theme() -> Option<&'static Theme> { THEME.get_or_init(load).as_ref() }
pub fn available() -> Option<String> { theme().map(|t| t.source.clone()) }
pub fn set_enabled(on: bool) { ENABLED.store(on, Ordering::Relaxed); }

/// SVG for a file or folder name when the theme is enabled and installed.
pub fn icon_for(name: &str, is_dir: bool) -> Option<PathBuf> {
    if !ENABLED.load(Ordering::Relaxed) { return None; }
    let t = theme()?;
    let lower = name.to_lowercase();
    if is_dir { return t.folders.get(&lower).cloned().or_else(|| t.folder.clone()); }
    if let Some(p) = t.names.get(&lower) { return Some(p.clone()); }
    // Longest matching extension first: "d.ts", then "ts".
    let mut rest = lower.as_str();
    while let Some((_, ext)) = rest.split_once('.') {
        if let Some(p) = t.extensions.get(ext) { return Some(p.clone()); }
        rest = ext;
    }
    t.file.clone()
}

/// A named file icon from the bundled theme (`icons/files/<name>.svg`), whether or not the colorful
/// file icons are switched on — used for project and deploy-target logos.
pub fn symbol(name: &str) -> Option<PathBuf> {
    static CACHE: std::sync::Mutex<Option<HashMap<String, Option<PathBuf>>>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().ok()?;
    cache.get_or_insert_with(HashMap::new).entry(name.to_string()).or_insert_with(|| {
        let p = theme()?.base.join(format!("icons/files/{name}.svg"));
        p.exists().then_some(p)
    }).clone()
}

#[allow(dead_code)]
fn _p(_: &Path) {}
