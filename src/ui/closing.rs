use super::*;

impl Workspace {
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseIntent::Quit, window, cx);
    }

    /// A secondary window's close button: its tabs close (asking about unsaved ones), then the window goes.
    pub fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseIntent::Window, window, cx);
    }

    pub(super) fn request_close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseIntent::Tab(id), window, cx);
    }

    /// Closes several tabs one after another, each asking about unsaved changes as a single close does;
    /// cancelling one keeps it and the rest open.
    pub(super) fn request_close_tabs(&mut self, mut ids: Vec<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() { return; }
        ids.reverse();
        self.close_queue = ids;
        self.close_next_queued(window, cx);
    }

    fn close_next_queued(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A server tab takes its open files with it, so some queued tabs may already be gone.
        while let Some(id) = self.close_queue.pop() {
            if self.tabs.iter().any(|t| t.id == id) { self.request_close_tab(id, window, cx); return; }
        }
    }

    pub(super) fn request_close(&mut self, intent: CloseIntent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() { return; }
        self.pending_close = Some(intent);
        self.close_discarded.clear();
        self.continue_close(window, cx);
    }

    pub(super) fn cancel_close(&mut self) {
        self.pending_close = None;
        self.close_queue.clear();
        self.close_discarded.clear();
        self.close_prompt = false;
        self.close_cancelling = false;
    }

    fn close_affects(intent: CloseIntent, tab: &Tab) -> bool {
        match intent {
            CloseIntent::Tab(id) => tab.id == id || matches!(&tab.kind, TabKind::File(FileTab { origin: FileOrigin::Remote { tab, .. }, .. }) if *tab == id),
            _ => true,
        }
    }

    pub(super) fn continue_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(intent) = self.pending_close else { return; };
        if self.close_prompt { return; }
        // An in-flight write must finish before closing its editor or connection.
        if self.tabs.iter().any(|t| Self::close_affects(intent, t) && matches!(&t.kind, TabKind::File(f) if f.save.saving())) { return; }
        let dirty = self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::File(f) if Self::close_affects(intent, t) && f.save.dirty() && self.close_discarded.get(&t.id) != Some(&f.save.revision) => Some((t.id, f.title.clone(), f.save.revision)),
            _ => None,
        });
        if let Some((id, title, revision)) = dirty {
            self.active_tab = Some(id); self.reveal_tab.set(true); self.settings_page = None;
            self.close_prompt = true;
            let answer = window.prompt(PromptLevel::Warning, &format!("Save changes to {title}?"), Some("Your changes will be lost if you don't save them."), &["Save", "Don't Save", "Cancel"], cx);
            let handle = self.window;
            cx.spawn(async move |this, cx| {
                let answer = answer.await.ok();
                upd(&this, handle, cx, move |ws, window, cx| {
                    ws.close_prompt = false;
                    match answer {
                        Some(0) => ws.save_file(id, window, cx),
                        Some(1) => { ws.close_discarded.insert(id, revision); ws.continue_close(window, cx); }
                        _ => ws.cancel_close(),
                    }
                    cx.notify();
                });
            }).detach();
            cx.notify(); return;
        }
        let active: Vec<u64> = self.transfers.iter().filter(|t| t.running && match intent { CloseIntent::Tab(id) => t.tab == id, _ => true }).map(|t| t.id).collect();
        if !active.is_empty() {
            if self.close_cancelling { return; }
            self.close_prompt = true;
            let answer = window.prompt(PromptLevel::Warning, "Transfers are still running", Some("Closing will cancel these transfers. Completed files will be kept."), &["Cancel Transfers and Close", "Keep Open"], cx);
            let handle = self.window;
            cx.spawn(async move |this, cx| {
                let answer = answer.await.ok();
                upd(&this, handle, cx, move |ws, window, cx| {
                    ws.close_prompt = false;
                    if answer == Some(0) {
                        ws.close_cancelling = true;
                        for t in &ws.transfers { if active.contains(&t.id) { t.control.cancel(); } }
                        ws.continue_close(window, cx);
                    } else { ws.cancel_close(); }
                    cx.notify();
                });
            }).detach();
            return;
        }
        self.finish_close(intent, window, cx);
    }

    fn finish_close(&mut self, intent: CloseIntent, window: &mut Window, cx: &mut Context<Self>) {
        let queue = std::mem::take(&mut self.close_queue);
        self.cancel_close();
        match intent {
            CloseIntent::Tab(_) => {
                let ids: Vec<_> = self.tabs.iter().filter(|t| Self::close_affects(intent, t)).map(|t| t.id).collect();
                for id in ids.into_iter().rev() { self.close_tab(id, cx); }
                self.close_queue = queue;
                self.close_next_queued(window, cx);
            }
            CloseIntent::Quit => { self.settle_agent_sessions(cx); self.save_session(cx); self.save_state(); self.clear_recovery(); let me = cx.entity().entity_id(); self.preserve_other_windows(me, cx); quit_app(cx); }
            CloseIntent::Update => { self.settle_agent_sessions(cx); self.save_session(cx); self.save_state(); self.clear_recovery(); self.install_ready_update(window, cx); }
            CloseIntent::Window => {
                let ids: Vec<_> = self.tabs.iter().map(|t| t.id).collect();
                for id in ids.into_iter().rev() { self.close_tab(id, cx); }
                let me = cx.entity().downgrade();
                cx.default_global::<Windows>().0.retain(|w| w.entity_id() != me.entity_id());
                window.remove_window();
            }
        }
    }
}
