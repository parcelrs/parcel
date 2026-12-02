//! Preserve dirty editors when the OS quits without allowing a close prompt.
use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
struct Draft {
    path: Option<PathBuf>,
    title: String,
    text: String,
}

fn manifest() -> PathBuf { crate::store::dir().join("recovery/drafts.json") }

fn write_drafts(drafts: Vec<Draft>) -> anyhow::Result<()> {
    let path = manifest();
    if drafts.is_empty() { if path.exists() { std::fs::remove_file(path)?; } return Ok(()); }
    std::fs::create_dir_all(path.parent().unwrap())?;
    crate::local::write_atomic(&path, &serde_json::to_vec(&drafts)?)
}

impl Workspace {
    fn drafts(&self, cx: &App) -> Vec<Draft> {
        self.tabs.iter().filter_map(|t| match &t.kind {
            TabKind::File(f) if f.save.dirty() => Some(Draft {
                path: match &f.origin { FileOrigin::Local(p) => Some(p.clone()), _ => None },
                title: f.title.clone(), text: f.editor.read(cx).value().to_string(),
            }),
            _ => None,
        }).collect()
    }

    /// Dirty editors of every window, written as one manifest: the OS is quitting without a close prompt.
    pub fn preserve_all_unsaved(cx: &mut App) -> anyhow::Result<()> {
        let windows = cx.default_global::<Windows>().0.clone();
        let mut drafts = vec![];
        for ws in windows.iter().filter_map(|w| w.upgrade()) {
            let ws = ws.read(cx);
            ws.save_state();
            drafts.extend(ws.drafts(cx));
        }
        write_drafts(drafts)
    }

    /// Quitting from this window, whose unsaved files were already dealt with: the other windows' dirty
    /// editors are kept as drafts, since they get no prompt of their own.
    /// `me` is this workspace's entity: it is leased while this runs, so it must be skipped before any read.
    pub(super) fn preserve_other_windows(&self, me: EntityId, cx: &App) {
        let windows = cx.try_global::<Windows>().map(|w| w.0.clone()).unwrap_or_default();
        let drafts: Vec<Draft> = windows.iter().filter(|w| w.entity_id() != me).filter_map(|w| w.upgrade()).flat_map(|e| e.read(cx).drafts(cx)).collect();
        if let Err(e) = write_drafts(drafts) { eprintln!("Could not preserve unsaved drafts: {e:#}"); }
    }

    pub fn restore_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = manifest();
        let drafts = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<Draft>>(&bytes) {
                Ok(drafts) => drafts,
                Err(_) => { crate::ui::toast("Could not read the saved recovery drafts. They have been kept in the recovery folder.", cx); return; }
            },
            Err(_) => return,
        };
        for draft in drafts {
            let (target, title) = match draft.path {
                Some(p) => (p, draft.title),
                None => {
                    let ext = Path::new(&draft.title).extension().and_then(|s| s.to_str()).unwrap_or("txt");
                    let target = path.parent().unwrap().join(format!("recovered-{}.{}", uuid::Uuid::new_v4().simple(), ext));
                    if let Err(e) = crate::local::write_atomic(&target, draft.text.as_bytes()) { crate::ui::toast(format!("Could not recover a draft: {e:#}"), cx); return; }
                    (target, format!("Recovered · {}", draft.title))
                }
            };
            self.add_file_tab(FileOrigin::Local(target), title, draft.text, window, cx);
            if let Some(Tab { kind: TabKind::File(f), .. }) = self.tabs.last_mut() { f.save.edit(); }
        }
        crate::ui::toast("Unsaved changes recovered. Recovered remote files are saved locally for review.", cx);
    }

    pub(super) fn clear_recovery(&self) {
        let _ = std::fs::remove_file(manifest());
    }
}
