//! A project's to-dos and notes (`.parcel/notes.md`) on its page: a quick-entry box that never leaves
//! the page, the open to-dos with Pull in (into the goal's steps) and Ask (start an agent with the item as
//! its prompt), the done ones below, and dated notes. Agents working in the repo read the same file.
use super::*;
use super::theme::Palette;
use super::view::{Tipped as _, ghost_button, small_button};
use crate::goal::Section;
use crate::notes;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex, input::{Input, InputEvent, InputState}, menu::{ContextMenuExt as _, PopupMenuItem}};
use gpui_kit_assets::IconName;

/// The page key of Notes in the project page's picker (Run 0 · Deploy 1 · Servers 2).
pub(crate) const NOTES_PAGE: usize = 3;

impl Workspace {
    /// Reads every project's notes file in the background.
    pub(crate) fn load_notes(&mut self, cx: &mut Context<Self>) {
        self.notes_generation += 1;
        let generation = self.notes_generation;
        let roots: Vec<(String, PathBuf)> = self.projects.iter().map(|p| (p.key.clone(), p.root.clone())).collect();
        cx.spawn(async move |this, cx| {
            let found: HashMap<String, notes::Notes> = cx.background_spawn(async move {
                roots.into_iter().filter_map(|(key, root)| notes::load(&root).map(|n| (key, n))).collect()
            }).await;
            let _ = this.update(cx, |ws, cx| if ws.notes_generation == generation { ws.project_notes = found; cx.notify(); });
        }).detach();
    }

    /// The one entry box, made once with the window: Enter adds the line to the project shown.
    pub(super) fn make_note_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Add a to-do…"));
        cx.subscribe_in(&input, window, move |ws, input, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let text = input.read(cx).value().trim().to_string();
                if text.is_empty() { return; }
                let Some(root) = ws.notes_root() else { return };
                if ws.add_note_entry(&root, &text, window, cx) { input.update(cx, |s, cx| s.set_value("", window, cx)); }
            }
        }).detach();
        input
    }

    /// The project the entry box writes to: the project page shown, else the selected project.
    fn notes_root(&self) -> Option<PathBuf> {
        match self.active() {
            Some(Tab { kind: TabKind::Home { root, .. }, .. }) => Some(root.clone()),
            _ => self.current().map(|p| p.root.clone()),
        }
    }

    /// Switches the entry box between to-dos and notes.
    fn set_note_mode(&mut self, as_note: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.note_mode_note = as_note;
        self.note_input.update(cx, |s, cx| {
            s.set_placeholder(if as_note { "Write a note…" } else { "Add a to-do…" }, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    /// Opens the project's page on Notes with the entry box focused (⇧⌘N, or Add a note in the project menu).
    pub(crate) fn open_notes(&mut self, root: PathBuf, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_home(root, name, cx);
        self.home_page = NOTES_PAGE;
        self.note_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// ⇧⌘N: the notes of the project shown, else of the selected project.
    pub(crate) fn quick_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.notes_root() else { crate::ui::toast("Open a project first.", cx); return };
        let Some(name) = self.projects.iter().find(|p| p.root == root).map(|p| p.name.clone()) else { return };
        self.open_notes(root, name, window, cx);
    }

    /// Rewrites a project's notes file with `edit` (from the template when it doesn't exist yet), leaving the
    /// rest as it was. An open tab of the file follows; one with unsaved edits goes first.
    fn edit_notes(&mut self, root: &Path, edit: impl FnOnce(&str) -> Option<String>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let path = notes::path(root);
        let open = self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::File(f) if matches!(&f.origin, FileOrigin::Local(o) if o == &path) => Some((f.editor.clone(), f.save.dirty())),
            _ => None,
        });
        if open.as_ref().is_some_and(|(_, dirty)| *dirty) { crate::ui::toast("notes.md has unsaved edits in its tab. Save it first.", cx); return false; }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => notes::template(),
            Err(e) => { crate::ui::toast(format!("Couldn't read the notes: {e}"), cx); return false; }
        };
        let Some(new) = edit(&text) else { return false };
        let written = std::fs::create_dir_all(path.parent().unwrap_or(root)).map_err(anyhow::Error::from).and_then(|_| crate::local::write_atomic(&path, new.as_bytes()));
        if let Err(e) = written { crate::ui::toast(format!("Couldn't save the notes: {e:#}"), cx); return false; }
        if let Some(key) = self.projects.iter().find(|p| p.root == root).map(|p| p.key.clone()) { self.project_notes.insert(key, notes::parse(&new)); }
        if let Some((editor, _)) = open { editor.update(cx, |e, cx| e.set_value(new, window, cx)); }
        cx.notify();
        true
    }

    /// Adds `text` as a to-do or, in note mode, as today's note.
    fn add_note_entry(&mut self, root: &Path, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let as_note = self.note_mode_note;
        let today = crate::usage::today();
        self.edit_notes(root, |t| Some(if as_note { notes::add_note(t, text, &today) } else { notes::add_todo(t, text) }), window, cx)
    }

    /// Moves a to-do into the project's goal steps (the goal must be open).
    fn pull_todo_into_goal(&mut self, root: PathBuf, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.projects.iter().find(|p| p.root == root).map(|p| p.key.clone()) else { return };
        let Some(text) = self.project_notes.get(&key).and_then(|n| n.todos.get(index)).map(|t| t.text.clone()) else { return };
        if !self.goals.get(&key).is_some_and(|g| g.goal.is_open()) { crate::ui::toast("No open goal in this project. Set one on the Goals page first.", cx); return; }
        self.edit_goal(&key, |t| Some(crate::goal::add_item(t, Section::Steps, &text)), window, cx);
        if self.goals.get(&key).is_some_and(|g| g.goal.steps.iter().any(|s| s.text == text)) {
            self.edit_notes(&root, |t| notes::remove_todo(t, index), window, cx);
        }
    }

    /// Starts `tool` in a terminal in the project with the to-do as its prompt; the to-do stays until it is ticked.
    pub(super) fn ask_agent(&mut self, root: PathBuf, text: String, tool: crate::agents::CliTool, window: &mut Window, cx: &mut Context<Self>) {
        let (tool, env) = tool.with_bypass(self.state.settings.bypass_permissions);
        let tool = super::goals::with_prompt(tool, &text);
        let line = tool.line_for_shell(&self.state.settings.shell);
        let title: String = text.chars().take(40).collect::<String>().trim_end().to_string() + if text.chars().count() > 40 { "…" } else { "" };
        self.launch_terminal(root, title, Some(tool.command.clone()), Some(line), env, window, cx);
    }

    /// The Notes page of a project: the entry box, the to-dos and the notes.
    pub(super) fn render_notes(&self, root: &Path, project: &Project, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.).max(10.);
        let n = self.project_notes.get(&project.key).cloned().unwrap_or_default();
        let as_note = self.note_mode_note;
        let goal_open = self.goals.get(&project.key).is_some_and(|g| g.goal.is_open());
        let tools: Vec<crate::agents::CliTool> = self.cli_tools.iter().filter(|t| t.key != "ssh").cloned().collect();
        let (open_count, done_count) = (n.open_todos(), n.todos.len() - n.open_todos());

        // Hover-only actions sit over the end of a row, fading into the page.
        let ground = p.card;
        let hover_actions = |group: &'static str, buttons: Vec<AnyElement>| {
            h_flex().absolute().top_0().bottom_0().right_0().pl(px(28.)).gap_0p5().items_center()
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.3)))
                .opacity(0.).group_hover(group, |s| s.opacity(1.))
                .children(buttons)
        };
        let text_action = |id: String, text: &str, tip: String, on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>| {
            div().id(SharedString::from(id)).h(px(20.)).px_1p5().flex().items_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .text_size(px(metrics::small())).text_color(p.muted).child(text.to_string()).tip(tip)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |e, w, cx| on_click(e, w, cx)).into_any_element()
        };
        let icon_action = |id: String, icon: IconName, tip: &'static str, on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>| {
            div().id(SharedString::from(id)).tip(tip).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                .child(Icon::new(icon).size(px(12.)).text_color(p.icon))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |e, w, cx| on_click(e, w, cx)).into_any_element()
        };
        let label = |t: String| div().text_size(px(small)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child(t);

        // The entry box: what it adds is switched with the icon in front of it.
        let entry = h_flex().h(px(36.)).pl_1p5().pr_2().gap_1p5().rounded(px(9.)).border_1().border_color(p.border).bg(p.card)
            .child(div().id("note-mode").tip(if as_note { "Adding a note. Click to add a to-do" } else { "Adding a to-do. Click to write a note" })
                .size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                .child(Icon::new(if as_note { IconName::NotebookPen } else { IconName::SquareCheck }).size(px(14.)).text_color(p.icon))
                .on_click(cx.listener(move |ws, _, w, cx| ws.set_note_mode(!as_note, w, cx))))
            .child(div().flex_1().min_w_0().child(Input::new(&self.note_input).appearance(false)))
            .child(div().flex_shrink_0().text_size(px(small - 1.)).text_color(p.faint).child(if as_note { "⏎ saves the note" } else { "⏎ adds it" }));

        let r_edit = root.to_path_buf();
        let head = h_flex().gap_2().items_baseline()
            .child(div().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Notes"))
            .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 2.)).text_color(p.faint).child(match (open_count, n.notes.len()) {
                (0, 0) => ".parcel/notes.md".to_string(),
                (t, m) => format!("{} · {} · .parcel/notes.md", plural(t, "open to-do", "open to-dos"), plural(m, "note", "notes")),
            }))
            .when(done_count > 0, |d| {
                let r = root.to_path_buf();
                d.child(ghost_button("notes-clear-done", "Clear done", p).tip(format!("Remove the {} from the file", plural(done_count, "done to-do", "done to-dos")))
                    .on_click(cx.listener(move |ws, _, w, cx| { ws.edit_notes(&r, |t| Some(notes::clear_done(t)), w, cx); })))
            })
            .child(small_button("notes-edit", "Edit file", p).tip("Open .parcel/notes.md in the editor")
                .on_click(cx.listener(move |ws, _, w, cx| {
                    if !notes::path(&r_edit).is_file() && !ws.edit_notes(&r_edit, |t| Some(t.to_string()), w, cx) { return; }
                    ws.open_local_file(notes::path(&r_edit), w, cx);
                    ws.set_rich_view(false, cx);
                })));

        let issues = self.render_issues(root, &project.key, p, cx);
        let mut col = v_flex().gap_5().child(v_flex().gap_3().child(head).child(entry));
        if n.is_empty() {
            return col.child(div().py_6().text_center().text_size(px(small)).line_height(px(small + 6.)).text_color(p.faint)
                .child("Nothing here yet. To-dos and notes go in .parcel/notes.md, where agents working in this project read them too. Press ⇧⌘N from anywhere to add one."))
                .children(issues).into_any_element();
        }

        if !n.todos.is_empty() {
            let mut list = v_flex().gap_0p5().child(label("To do".into()));
            // Open ones first, done ones faint below them.
            let order: Vec<usize> = (0..n.todos.len()).filter(|i| !n.todos[*i].done).chain((0..n.todos.len()).filter(|i| n.todos[*i].done)).collect();
            for i in order {
                let t = &n.todos[i];
                let (r1, r2, r3, r4) = (root.to_path_buf(), root.to_path_buf(), root.to_path_buf(), root.to_path_buf());
                let mut buttons: Vec<AnyElement> = vec![];
                if !t.done {
                    if goal_open {
                        buttons.push(text_action(format!("note-pull-{i}"), "Pull in", "Move it to the goal's steps".into(), Box::new(cx.listener(move |ws, _, w, cx| ws.pull_todo_into_goal(r2.clone(), i, w, cx)))));
                    }
                    if let Some(first) = tools.first().cloned() {
                        let (text, others) = (t.text.clone(), tools[1..].to_vec());
                        let button = text_action(format!("note-ask-{i}"), "Ask", if others.is_empty() { format!("Start {} with this as the prompt", first.name) } else { format!("Start {} with this as the prompt. Right-click for another agent", first.name) },
                            Box::new(cx.listener({ let (text, r3) = (text.clone(), r3.clone()); move |ws, _, w, cx| ws.ask_agent(r3.clone(), text.clone(), first.clone(), w, cx) })));
                        if others.is_empty() { buttons.push(button); } else {
                            let this = cx.entity().downgrade();
                            buttons.push(div().child(button).context_menu(move |menu, _, _| others.iter().fold(menu, |menu, tool| {
                                let (this, text, root, tool) = (this.clone(), text.clone(), r3.clone(), tool.clone());
                                menu.item(PopupMenuItem::new(format!("Ask {}", tool.name)).on_click(move |_, w, cx| { let _ = this.update(cx, |ws, cx| ws.ask_agent(root.clone(), text.clone(), tool.clone(), w, cx)); }))
                            })).into_any_element());
                        }
                    }
                }
                buttons.push(icon_action(format!("note-rm-{i}"), IconName::X, "Remove", Box::new(cx.listener(move |ws, _, w, cx| { ws.edit_notes(&r4, |t| notes::remove_todo(t, i), w, cx); }))));
                let done = t.done;
                list = list.child(h_flex().group("note-todo").relative().min_h(px(30.)).gap_2p5()
                    .child(div().id(SharedString::from(format!("note-tick-{i}"))).size(px(14.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(4.)).border_1().cursor_pointer()
                        .when(done, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(10.)).text_color(gpui::white())))
                        .when(!done, |d| { let strong = p.text; d.border_color(p.border_strong).hover(move |d| d.border_color(strong)) })
                        .on_click(cx.listener(move |ws, _, w, cx| { ws.edit_notes(&r1, |t| notes::toggle_todo(t, i), w, cx); })))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(if done { p.faint } else { p.text }).when(done, |d| d.line_through()).child(t.text.clone()))
                    .child(hover_actions("note-todo", buttons)));
            }
            col = col.child(list);
        }

        if !n.notes.is_empty() {
            let mut list = v_flex().gap_1().child(label("Notes".into()));
            for (i, note) in n.notes.iter().enumerate() {
                let r = root.to_path_buf();
                list = list.child(h_flex().group("note-note").relative().items_start().min_h(px(26.)).py_0p5().gap_2p5()
                    .child(div().w(px(46.)).flex_shrink_0().pt(px(2.)).text_size(px(small - 1.)).text_color(p.faint).child(note.day.as_deref().map(crate::goal::short_day).unwrap_or_default()))
                    .child(div().flex_1().min_w_0().text_size(px(ui)).line_height(px(ui + 6.)).text_color(p.text).whitespace_normal().child(note.text.clone()))
                    .child(hover_actions("note-note", vec![icon_action(format!("note-del-{i}"), IconName::X, "Remove", Box::new(cx.listener(move |ws, _, w, cx| { ws.edit_notes(&r, |t| notes::remove_note(t, i), w, cx); })))])));
            }
            col = col.child(list);
        }
        col.children(issues).into_any_element()
    }
}

fn plural(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }
