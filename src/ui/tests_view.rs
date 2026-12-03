//! Tests, in the right panel's own tab: run the project's tests here, watch the results come in, open what failed
//! at the line it panicked, run just the ones that failed again, hand them to an agent. Under them the branch's CI
//! jobs, with the failing tests read from a failed job's log, so "fails only on Windows" can be seen from here.
//! The running and reading is `crate::testrun`; CI comes from `crate::github`.
use super::*;
use super::theme::Palette;
use super::view::{hover_action, shimmer, Tipped as _};
use crate::github::{CheckState, CiRun};
use crate::testrun::{self, Case, Outcome, Plan, Report};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How a run ended.
pub(super) struct Finished { pub stopped: bool, pub secs: f32 }

/// One folder's tests: what ran, what it said, and the run in progress. Kept while Parcel runs.
pub(super) struct TestState {
    pub plan: Plan,
    parser: testrun::Parser,
    /// For a run narrowed to the tests that failed: the report it lays its results over.
    base: Option<Report>,
    pub report: Report,
    pub run: Option<testrun::Run>,
    pub started: Instant,
    pub finished: Option<Finished>,
    /// The last lines of output, for runs whose tool gives no per-test results.
    pub output: VecDeque<String>,
}

/// What a CI job's log said.
pub(super) enum CiLog { Loading, Ready(Vec<(String, Report)>), Failed(String) }

/// The branch's CI runs as last read.
#[derive(Default)]
pub(super) struct CiState {
    pub runs: Vec<CiRun>,
    pub loading: bool,
    pub at: Option<Instant>,
    pub error: Option<String>,
    pub logs: HashMap<u64, CiLog>,
}

/// A narrowed run's results laid over the report it narrowed: each test it ran replaces its older result.
fn overlay(base: &Report, fresh: &Report) -> Report {
    let mut out = base.clone();
    out.summary = None;
    for c in &fresh.cases {
        match out.cases.iter_mut().find(|o| o.name == c.name) { Some(o) => *o = c.clone(), None => out.cases.push(c.clone()) }
    }
    out.problem = fresh.problem.clone();
    out
}

/// "2 failed · 248 passed · 3 ignored" (only what there is).
fn counts_text(r: &Report) -> String {
    let (passed, failed, ignored) = r.counts();
    let mut parts = vec![];
    if failed > 0 { parts.push(format!("{failed} failed")); }
    if passed > 0 || failed == 0 { parts.push(format!("{passed} passed")); }
    if ignored > 0 { parts.push(format!("{ignored} ignored")); }
    parts.join(" · ")
}

fn seconds_text(s: f32) -> String { if s < 60. { format!("{:.0} s", s.max(1.)) } else { format!("{} min {} s", (s / 60.) as u32, (s % 60.) as u32) } }

impl Workspace {
    /// The folder's test command, found in the background (a few small files read).
    pub(super) fn detect_tests(&mut self, root: PathBuf, force: bool, cx: &mut Context<Self>) {
        if !force && self.test_plans.contains_key(&root) { return; }
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let plan = cx.background_spawn(async move { testrun::detect(&r) }).await;
            let _ = this.update(cx, |ws, cx| { ws.test_plans.insert(root, plan); cx.notify(); });
        }).detach();
    }

    pub(super) fn tests_plan(&self) -> Option<&Plan> { self.test_plans.get(&self.current()?.root)?.as_ref() }

    /// The Tests tab is there when there is something to run or to read: a test command, a result, or CI on GitHub.
    pub(crate) fn tests_visible(&self) -> bool {
        let Some(root) = self.current().map(|p| &p.root) else { return false };
        self.test_plans.get(root).is_some_and(|p| p.is_some()) || self.tests.contains_key(root) || self.branch_checks().is_some()
    }

    /// The label of the Tests tab: how the last run went, at a glance.
    pub(crate) fn tests_label(&self) -> String {
        let Some(st) = self.current().and_then(|p| self.tests.get(&p.root)) else { return "Tests".into() };
        if st.run.is_some() { return "Tests …".into(); }
        let (_, failed, _) = st.report.counts();
        if st.report.problem.is_some() || failed > 0 && st.finished.is_some() { format!("Tests ✕{}", failed.max(1)) } else if st.finished.as_ref().is_some_and(|f| !f.stopped) { "Tests ✓".into() } else { "Tests".into() }
    }

    /// Chooses a tab of the right panel; Tests reads the CI when it comes up.
    pub(crate) fn set_right_tab(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        self.right_tab = tab;
        if tab == RightTab::Tests { self.tests_opened(cx); }
        cx.notify();
    }

    /// Tests came to the front: the folder's command is looked for and the CI read, when due.
    pub(crate) fn tests_opened(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.current().map(|p| p.root.clone()) { self.detect_tests(root, true, cx); }
        self.refresh_ci(false, cx);
    }

    /// Runs the folder's tests in the background; `only_failed` runs just the ones that failed last time (where the
    /// tool can). One run at a time: tests are heavy, and this machine may not have much to spare.
    pub(crate) fn run_tests(&mut self, only_failed: bool, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let Some(plan) = self.test_plans.get(&root).cloned().flatten() else { return };
        if let Some(busy) = self.tests.iter().find(|(_, s)| s.run.is_some()).map(|(r, _)| r.clone()) {
            let name = busy.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            crate::ui::toast(if busy == root { "The tests are already running here".to_string() } else { format!("Tests are running in {name}; one run at a time") }, cx);
            return;
        }
        let only: Vec<String> = if only_failed && plan.runner.can_filter() { self.tests.get(&root).map(|s| s.report.failed().map(|c| c.name.clone()).collect()).unwrap_or_default() } else { vec![] };
        // A command line with hundreds of names is not worth it: everything runs.
        let only = if only.len() > 150 { vec![] } else { only };
        let (run, rx) = match testrun::start(&plan, &only) { Ok(x) => x, Err(e) => { crate::ui::toast(e, cx); return; } };
        let base = (!only.is_empty()).then(|| self.tests.get(&root).map(|s| s.report.clone())).flatten();
        self.tests.insert(root.clone(), TestState {
            parser: testrun::Parser::new(Some(plan.runner)), report: base.clone().unwrap_or_default(), base, plan, run: Some(run),
            started: Instant::now(), finished: None, output: VecDeque::new(),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            use std::sync::mpsc::TryRecvError;
            loop {
                let mut events = vec![];
                let mut closed = false;
                loop {
                    match rx.try_recv() {
                        Ok(e) => events.push(e),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => { closed = true; break; }
                    }
                    if events.len() >= 2000 { break; }
                }
                let mut done = events.iter().any(|e| matches!(e, testrun::Event::Done { .. }));
                // The run's thread is gone without a word: the run is over all the same.
                if closed && !done { events.push(testrun::Event::Done { code: None, stopped: false }); done = true; }
                if !events.is_empty() && this.update(cx, |ws, cx| ws.apply_test_events(&root, events, cx)).is_err() { return; }
                if done { break; }
                cx.background_executor().timer(Duration::from_millis(90)).await;
            }
        }).detach();
    }

    pub(crate) fn stop_tests(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = self.current().and_then(|p| self.tests.get(&p.root)).and_then(|s| s.run.clone()) { run.stop(); }
        cx.notify();
    }

    /// Takes what a run printed since the last look: results show as they come, the end is told once.
    fn apply_test_events(&mut self, root: &Path, events: Vec<testrun::Event>, cx: &mut Context<Self>) {
        let Some(st) = self.tests.get_mut(root) else { return };
        let mut ended = false;
        for e in events {
            match e {
                testrun::Event::Line(l) => {
                    st.parser.feed(&l);
                    st.output.push_back(l);
                    if st.output.len() > 600 { st.output.pop_front(); }
                }
                testrun::Event::Done { code, stopped } => {
                    st.parser.finish(code, stopped);
                    st.finished = Some(Finished { stopped, secs: st.started.elapsed().as_secs_f32() });
                    st.run = None;
                    ended = true;
                }
            }
        }
        st.report = match &st.base { Some(base) => overlay(base, &st.parser.report), None => st.parser.report.clone() };
        if ended {
            let (_, failed, _) = st.report.counts();
            let line = if st.report.problem.is_some() { "Tests didn't run".to_string() } else if st.finished.as_ref().is_some_and(|f| f.stopped) { "Tests stopped".to_string() }
                else if failed > 0 { format!("Tests: {}", counts_text(&st.report)) }
                else { match st.report.counts().0 { 0 => "Tests finished".to_string(), 1 => "The test passed".to_string(), n => format!("All {n} tests passed") } };
            // Told in a toast only when the result isn't in front of the user already.
            let here = self.right_tab == RightTab::Tests && self.current().is_some_and(|p| p.root == root) && !self.state.layout.right_hidden;
            if !here { crate::ui::toast(line, cx); }
        }
        cx.notify();
    }

    // ───────────────────────────── CI ─────────────────────────────

    /// Reads the branch's CI runs and their jobs in the background (at most every 30 s unless `force`); while one is
    /// still running, again every 20 s as long as Tests is in front.
    pub(crate) fn refresh_ci(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let Some(branch) = self.git_status.as_ref().and_then(|s| s.branch.clone()) else { return };
        if self.github_now().is_none() { return; }
        let ci = self.tests_ci.entry(root.clone()).or_default();
        if ci.loading || (!force && ci.at.is_some_and(|t| t.elapsed() < Duration::from_secs(30))) { return; }
        ci.loading = true;
        ci.at = Some(Instant::now());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (r, b) = (root.clone(), branch.clone());
            let result = cx.background_spawn(async move { crate::github::ci_runs(&r, &b) }).await;
            let again = this.update(cx, |ws, cx| {
                let ci = ws.tests_ci.entry(root.clone()).or_default();
                ci.loading = false;
                match result {
                    Ok(runs) => {
                        // A run that changed has a new log to read: the old one is dropped.
                        ci.logs.retain(|id, _| runs.iter().any(|r| r.id == *id && r.state != CheckState::Pending));
                        ci.error = None;
                        ci.runs = runs;
                    }
                    Err(e) => ci.error = Some(e),
                }
                cx.notify();
                ci.runs.iter().any(|r| r.state == CheckState::Pending) && ws.right_tab == RightTab::Tests && ws.current().is_some_and(|p| p.root == root)
            }).unwrap_or(false);
            if again {
                cx.background_executor().timer(Duration::from_secs(20)).await;
                let _ = this.update(cx, |ws, cx| if ws.right_tab == RightTab::Tests { ws.refresh_ci(true, cx) });
            }
        }).detach();
    }

    /// Reads a finished run's failed jobs' logs for the tests that failed in them.
    fn load_ci_log(&mut self, run_id: u64, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let ci = self.tests_ci.entry(root.clone()).or_default();
        if ci.logs.contains_key(&run_id) { return; }
        ci.logs.insert(run_id, CiLog::Loading);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let result = cx.background_spawn(async move { crate::github::failed_log(&r, run_id).map(|t| testrun::parse_log(&t)) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.tests_ci.entry(root).or_default().logs.insert(run_id, match result { Ok(jobs) => CiLog::Ready(jobs), Err(e) => CiLog::Failed(e) });
                cx.notify();
            });
        }).detach();
    }

    fn rerun_ci_failed(&mut self, run_id: u64, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let result = cx.background_spawn(async move { crate::github::rerun_failed(&r, run_id) }).await;
            let _ = this.update(cx, |ws, cx| {
                match result { Ok(m) => crate::ui::toast(m, cx), Err(e) => crate::ui::toast(format!("Couldn't run them again: {e}"), cx) }
                if let Some(ci) = ws.tests_ci.get_mut(&root) { ci.logs.remove(&run_id); }
            });
            // GitHub takes a moment to start the new attempt.
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |ws, cx| ws.refresh_ci(true, cx));
        }).detach();
    }

    // ───────────────────────────── actions on results ─────────────────────────────

    /// Hands failing tests (name, what they printed) to an agent, as the ship card's "Fix CI" does.
    fn fix_tests(&mut self, failing: Vec<(String, String)>, line: String, window: &mut Window, cx: &mut Context<Self>) {
        if failing.is_empty() { return; }
        let mut text = String::new();
        for (name, output) in failing.iter().take(6) {
            text.push_str(&format!("\n--- {name}\n"));
            let output: String = output.chars().take(1500).collect();
            text.push_str(&output);
            text.push('\n');
        }
        let names = failing.iter().take(30).map(|(n, _)| format!("- {n}")).collect::<Vec<_>>().join("\n");
        let more = failing.len().saturating_sub(30);
        let prompt = format!("These tests fail in this project (`{line}`):\n{names}{}\n\nWhat they printed:\n{text}\nFind the cause and fix the code. Don't skip, ignore or delete the tests, and don't loosen what they check. Run `{line}` again to confirm.",
            if more > 0 { format!("\n… and {more} more") } else { String::new() });
        self.agent_task("fix_ci", prompt, "fix the failing tests", window, cx);
    }

    /// Opens a file of the project at a line (the place a test panicked), as the tool printed it.
    fn open_test_location(&mut self, root: &Path, file: &str, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        let path = if Path::new(file).is_absolute() { PathBuf::from(file) } else { root.join(file.replace('\\', "/")) };
        if !path.is_file() { crate::ui::toast(format!("{file} isn't in this folder"), cx); return; }
        self.open_local_file(path.clone(), window, cx);
        let editor = self.tabs.iter().find_map(|t| match &t.kind { TabKind::File(f) if matches!(&f.origin, FileOrigin::Local(p) if *p == path) => Some(f.editor.clone()), _ => None });
        if let Some(editor) = editor {
            editor.update(cx, |e, cx| e.set_cursor_position(gpui_component::input::Position::new(line.saturating_sub(1), 0), window, cx));
        }
    }

    // ───────────────────────────── drawing ─────────────────────────────

    /// One quiet row: how the last run went (or the command, before any), what to do next at its end (run again,
    /// only the failed ones when some failed), then what failed, and under them what passed on request, the
    /// output only when the tool gave nothing better, and the branch's CI only where it needs a look.
    pub(super) fn render_tests(&self, p: &Palette, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.right_ui();
        let small = (ui - 2.).max(10.);
        let Some(root) = self.current().map(|p| p.root.clone()) else { return div().into_any_element() };
        let plan = self.test_plans.get(&root).cloned().flatten();
        let st = self.tests.get(&root);
        let running = st.is_some_and(|s| s.run.is_some());
        let mut col = v_flex().w_full().px_1p5().gap(px(2.)).pb_2();

        if let Some(plan) = &plan {
            let (icon, text, color): (Option<AnyElement>, String, Hsla) = match st {
                None => (None, plan.line.clone(), p.faint),
                Some(s) => {
                    let (_, failed, _) = s.report.counts();
                    if running {
                        let of = if s.base.is_none() && s.report.expected > 0 { format!(" of {}", s.report.expected) } else { String::new() };
                        (Some(super::icons::spinner(12., p.warning).into_any_element()), format!("Running · {}{of}", s.report.cases.len()), p.muted)
                    } else if s.report.problem.is_some() {
                        (Some(Icon::new(IconName::CircleX).size(px(12.)).text_color(p.danger).into_any_element()), "Didn't run".into(), p.danger)
                    } else if s.finished.as_ref().is_some_and(|f| f.stopped) {
                        (Some(Icon::new(IconName::CircleMinus).size(px(12.)).text_color(p.muted).into_any_element()), format!("Stopped · {}", counts_text(&s.report)), p.muted)
                    } else {
                        let time = s.finished.as_ref().map(|f| format!(" · {}", seconds_text(f.secs))).unwrap_or_default();
                        let icon = if failed > 0 { Icon::new(IconName::CircleX).size(px(12.)).text_color(p.danger) } else { Icon::new(IconName::CircleCheck).size(px(12.)).text_color(p.success) };
                        (Some(icon.into_any_element()), format!("{}{time}", counts_text(&s.report)), if failed > 0 { p.danger } else { p.muted })
                    }
                }
            };
            let narrow = !running && plan.runner.can_filter() && st.is_some_and(|s| s.report.counts().1 > 0 && s.report.problem.is_none());
            col = col.child(h_flex().h(px(30.)).px_2().gap_1p5().items_center().text_size(px(small)).text_color(color)
                .children(icon)
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(narrow, |d| d.child(div().id("tests-run-failed").flex_shrink_0().h(px(22.)).px_1p5().flex().items_center().rounded(px(6.)).cursor_pointer().text_color(p.muted)
                    .hover(|d| d.bg(p.control_hover).text_color(p.text)).active(|d| d.bg(p.control_press))
                    .tip("Run only the tests that failed")
                    .child("Run failed")
                    .on_click(cx.listener(|ws, _, _, cx| ws.run_tests(true, cx)))))
                .child(if running {
                    super::view::tip_button("tests-stop", IconName::Square, "Stop the run", p, cx.listener(|ws, _, _, cx| ws.stop_tests(cx))).into_any_element()
                } else {
                    super::view::tip_button("tests-run", IconName::Play, if st.is_some() { "Run the tests again · at a low priority" } else { "Run the tests · at a low priority" }, p, cx.listener(|ws, _, _, cx| ws.run_tests(false, cx))).into_any_element()
                }));
            // The first run compiles for a while: what it is doing, one line.
            if running && st.is_some_and(|s| s.report.cases.is_empty()) {
                if let Some(line) = st.and_then(|s| s.output.iter().rev().find(|l| !l.trim().is_empty())) {
                    col = col.child(div().px_2().pb_1().text_size(px(small - 0.5)).text_color(p.faint).truncate().child(line.trim().to_string()));
                }
            }
        }

        if let Some(s) = st { col = col.children(self.render_test_results(s, &root, small, p, cx)); }
        if let Some(ci) = self.render_ci(&root, small, p, cx) { col = col.child(ci); }
        if plan.is_none() && st.is_none() && self.tests_ci.get(&root).is_none_or(|c| c.runs.is_empty()) {
            col = col.child(div().p_3().text_size(px(ui)).text_color(p.faint).child("No tests found in this folder"));
        }
        col.into_any_element()
    }

    /// A disclosure row: a chevron and a line; what it opens is the caller's.
    fn disclosure(&self, id: &'static str, key: String, text: String, small: f32, p: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.tests_open.contains(&key);
        h_flex().id(id).h(px(24.)).px_2().gap_1p5().items_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .text_size(px(small)).text_color(p.muted)
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).text_color(p.icon))
            .child(div().child(text))
            .on_click(cx.listener(move |ws, _, _, cx| { if !ws.tests_open.remove(&key) { ws.tests_open.insert(key.clone()); } cx.notify(); }))
    }

    /// What failed, what the tool said when nothing could be read, and the passed ones behind a disclosure.
    fn render_test_results(&self, s: &TestState, root: &Path, small: f32, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = vec![];
        let mono = self.mono_font(cx);
        let key = |name: &str| format!("{}\0{name}", root.display());
        if let Some(problem) = &s.report.problem {
            let failing = vec![("the test command".to_string(), problem.clone())];
            let line = s.plan.line.clone();
            let text: String = problem.lines().take(14).collect::<Vec<_>>().join("\n");
            out.push(v_flex().id("tests-problem").mx_1().mt_1().p_2().gap_1p5().rounded(px(8.)).bg(p.card).border_1().border_color(p.danger.opacity(0.35))
                .child(div().font_family(mono.clone()).text_size(px(small)).text_color(p.text).child(text))
                .child(h_flex().child(super::view::ghost_button("tests-problem-fix", "Fix with agent", p).on_click(cx.listener(move |ws, _, w, cx| ws.fix_tests(failing.clone(), line.clone(), w, cx)))))
                .into_any_element());
        }
        let failed: Vec<&Case> = s.report.cases.iter().filter(|c| c.outcome == Outcome::Failed).collect();
        let hidden = failed.len().saturating_sub(200);
        for (i, c) in failed.into_iter().take(200).enumerate() { out.push(self.test_row(i, c, root, &key(&c.name), &s.plan.line, small, p, &mono, cx)); }
        if hidden > 0 { out.push(div().px_2().py_1().text_size(px(small)).text_color(p.faint).child(format!("{hidden} more")).into_any_element()); }
        // The rest: ignored and passed, one line until asked (a lot of rows: capped).
        let others: Vec<&Case> = s.report.cases.iter().filter(|c| c.outcome != Outcome::Failed).collect();
        if !others.is_empty() && s.run.is_none() {
            let (passed, _, ignored) = s.report.counts();
            let text = if ignored > 0 { format!("{passed} passed · {ignored} ignored") } else { format!("{passed} passed") };
            let k = key("\u{1}passed");
            let open = self.tests_open.contains(&k);
            out.push(self.disclosure("tests-passed-toggle", k, text, small, p, cx).into_any_element());
            if open {
                let mut sorted = others;
                sorted.sort_by_key(|c| c.outcome == Outcome::Passed);
                let more = sorted.len().saturating_sub(300);
                for (i, c) in sorted.into_iter().take(300).enumerate() { out.push(self.test_row(1000 + i, c, root, &key(&c.name), &s.plan.line, small, p, &mono, cx)); }
                if more > 0 { out.push(div().px_2().py_1().text_size(px(small)).text_color(p.faint).child(format!("{more} more")).into_any_element()); }
            }
        }
        // A tool whose text gives no list of tests: its output is the result.
        if s.report.cases.is_empty() && s.report.problem.is_none() && s.finished.is_some() && !s.output.is_empty() {
            let k = key("\u{1}output");
            let open = self.tests_open.contains(&k);
            out.push(self.disclosure("tests-output-toggle", k, "Output".into(), small, p, cx).into_any_element());
            if open {
                out.push(div().mx_1().p_2().rounded(px(7.)).bg(p.card).border_1().border_color(p.border).font_family(mono.clone()).text_size(px(small - 0.5)).text_color(p.muted)
                    .children(s.output.iter().rev().take(80).rev().map(|l| div().child(if l.is_empty() { " ".to_string() } else { l.clone() }))).into_any_element());
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn test_row(&self, i: usize, c: &Case, root: &Path, key: &str, line: &str, small: f32, p: &Palette, mono: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let failed = c.outcome == Outcome::Failed;
        let open = failed && self.tests_open.contains(key);
        let (module, leaf) = match c.name.rsplit_once("::") { Some((m, l)) => (format!("{m}::"), l.to_string()), None => (String::new(), c.name.clone()) };
        let icon = match c.outcome {
            Outcome::Failed => Icon::new(IconName::CircleX).size(px(12.)).text_color(p.danger),
            Outcome::Ignored => Icon::new(IconName::CircleMinus).size(px(12.)).text_color(p.faint),
            Outcome::Passed => Icon::new(IconName::CircleCheck).size(px(12.)).text_color(p.faint),
        };
        let id = format!("{i}-{}", c.name);
        let (k, k2) = (key.to_string(), key.to_string());
        let ground = p.row_solid_hover;
        let (name_fix, out_fix, line_fix) = (c.name.clone(), c.output.clone(), line.to_string());
        let (name_copy, root_open, at) = (c.name.clone(), root.to_path_buf(), c.at.clone());
        let tip = if c.suite.is_empty() { c.name.clone() } else { format!("{} · {}", c.name, c.suite) };
        let row = h_flex().id(SharedString::from(format!("test-{id}"))).group("test-row").relative().h(px(26.)).px_2().gap_1p5().items_center().rounded(px(6.))
            .when(failed, |d| d.cursor_pointer().hover(|d| d.bg(p.row_hover)))
            .tip(tip)
            .child(div().flex_shrink_0().child(icon))
            .child(h_flex().min_w_0().flex_1().overflow_hidden().text_size(px(small)).child(div().min_w_0().truncate().text_color(p.faint).child(module))
                .child(div().flex_shrink_0().text_color(if failed { p.text } else { p.muted }).child(leaf)))
            .when(failed, |d| d.child(h_flex().absolute().top_0().bottom_0().right_0().pl(px(18.)).pr(px(4.)).gap(px(2.)).items_center().rounded_r(px(6.))
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.4)))
                .opacity(0.).group_hover("test-row", |s| s.opacity(1.))
                .when_some(at.clone(), |d, (file, ln)| { let root = root_open.clone(); d.child(hover_action(SharedString::from(format!("test-open-{id}")), IconName::FileText, "Open at the line it failed", p,
                    cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.open_test_location(&root, &file, ln, w, cx); }))) })
                .child(hover_action(SharedString::from(format!("test-fix-{id}")), IconName::Sparkles, "Fix with agent", p,
                    cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.fix_tests(vec![(name_fix.clone(), out_fix.clone())], line_fix.clone(), w, cx); })))
                .child(hover_action(SharedString::from(format!("test-copy-{id}")), IconName::Copy, "Copy the name", p,
                    cx.listener(move |_, _, _, cx| { cx.stop_propagation(); cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone())); crate::ui::toast("Test name copied", cx); })))))
            .when(failed, |d| d.on_click(cx.listener(move |ws, _, _, cx| { if !ws.tests_open.remove(&k) { ws.tests_open.insert(k.clone()); } cx.notify(); })));
        let _ = &k2;
        if !open { return row.into_any_element(); }
        let text: String = c.output.lines().take(40).collect::<Vec<_>>().join("\n");
        let more = c.output.lines().count().saturating_sub(40);
        let output = c.output.clone();
        v_flex().w_full().child(row)
            .child(v_flex().mx_1().mb_1().p_2().gap_1().rounded(px(7.)).bg(p.card).border_1().border_color(p.border)
                .when_some(c.at.clone(), |d, (file, ln)| d.child(div().text_size(px(small - 0.5)).text_color(p.faint).child(format!("{file}:{ln}"))))
                .child(div().font_family(mono.clone()).text_size(px(small - 0.5)).text_color(p.text).child(if text.is_empty() { "It printed nothing.".to_string() } else { text }))
                .when(more > 0, |d| d.child(div().text_size(px(small - 0.5)).text_color(p.faint).child(format!("… {more} more lines"))))
                .when(!c.output.is_empty(), |d| d.child(h_flex().child(super::view::ghost_button(SharedString::from(format!("test-copy-out-{id}")), "Copy output", p)
                    .on_click(cx.listener(move |_, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(output.clone())); crate::ui::toast("Output copied", cx); }))))))
            .into_any_element()
    }

    /// The branch's CI, only as loud as it is: one faint line per run, and under it the jobs that didn't pass
    /// (a failed one opens to the tests its log names). Its actions come on hover.
    fn render_ci(&self, root: &Path, small: f32, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ci = self.tests_ci.get(root)?;
        if ci.runs.is_empty() { return None; }
        let local = self.tests.get(root);
        let mut col = v_flex().w_full().gap(px(2.)).mt_2();
        for run in &ci.runs {
            let finished = run.state != CheckState::Pending;
            let total = run.jobs.len();
            let passed = run.jobs.iter().filter(|j| j.state == CheckState::Passing).count();
            let any_bad = run.jobs.iter().any(|j| matches!(j.state, CheckState::Failing | CheckState::Stopped));
            let (url, run_id) = (run.url.clone(), run.id);
            let ground = p.row_solid_hover;
            let summary = if total == 0 { String::new() } else if passed == total { format!(" · all {total} passed") } else { format!(" · {passed} of {total} passed") };
            col = col.child(h_flex().id(SharedString::from(format!("ci-run-{}", run.id))).group("ci-run").relative().h(px(24.)).px_2().gap_1p5().items_center().rounded(px(6.))
                .text_size(px(small)).text_color(p.faint)
                .hover(|d| d.bg(p.row_hover))
                .child(div().min_w_0().truncate().child(format!("CI · {} {}{summary}", run.workflow, run.sha.chars().take(7).collect::<String>())))
                .child(h_flex().absolute().top_0().bottom_0().right_0().pl(px(18.)).pr(px(4.)).gap(px(2.)).items_center().rounded_r(px(6.))
                    .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.4)))
                    .opacity(0.).group_hover("ci-run", |s| s.opacity(1.))
                    .when(finished && any_bad, |d| d.child(hover_action(SharedString::from(format!("ci-rerun-{}", run.id)), IconName::RotateCw, "Run the failed jobs again", p,
                        cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.rerun_ci_failed(run_id, cx); }))))
                    .child(hover_action(SharedString::from(format!("ci-open-{}", run.id)), IconName::ExternalLink, "Open on GitHub", p, move |_, _, cx| { cx.stop_propagation(); cx.open_url(&url); }))));
            for job in run.jobs.iter().filter(|j| j.state != CheckState::Passing) {
                let bad = job.state == CheckState::Failing;
                let key = format!("ci:{}:{}", run.id, job.name);
                let open = self.tests_open.contains(&key);
                let (job_url, job_name, k) = (job.url.clone(), job.name.clone(), key.clone());
                col = col.child(h_flex().id(SharedString::from(format!("ci-job-{key}"))).h(px(24.)).px_2().gap_1p5().items_center().rounded(px(6.)).text_size(px(small)).text_color(if bad { p.danger } else { p.muted })
                    .cursor_pointer().hover(|d| d.bg(p.row_hover))
                    .child(super::github_view::check_icon(job.state, 12., p))
                    .child(div().flex_1().min_w_0().truncate().child(job.name.clone()))
                    .child(div().flex_shrink_0().text_color(p.faint).child(match (job.state, job.seconds) {
                        (CheckState::Stopped, _) => "cancelled".to_string(),
                        (CheckState::Pending, _) => "running".to_string(),
                        (_, Some(s)) => seconds_text(s as f32),
                        _ => String::new(),
                    }))
                    .when(bad && finished, |d| d.child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).text_color(p.icon)))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        // Only a failed job has tests to read; the others open on GitHub.
                        if !bad { if !job_url.is_empty() { cx.open_url(&job_url); } return; }
                        if !finished { crate::ui::toast("GitHub gives a run's logs once the whole run has finished", cx); return; }
                        if !ws.tests_open.remove(&k) { ws.tests_open.insert(k.clone()); ws.load_ci_log(run_id, cx); }
                        cx.notify();
                    })));
                if bad && finished && open {
                    col = col.child(self.render_ci_failures(ci, run_id, &job_name, &job.url, local.map(|s| &s.report), small, p, cx));
                }
            }
        }
        Some(col.into_any_element())
    }

    /// The tests a failed job's log names; each says when it passes here.
    #[allow(clippy::too_many_arguments)]
    fn render_ci_failures(&self, ci: &CiState, run_id: u64, job: &str, job_url: &str, local: Option<&Report>, small: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut col = v_flex().mx_1().mb_1().px_2().py_1().gap(px(1.)).rounded(px(7.)).bg(p.card).border_1().border_color(p.border);
        let note = |t: String| div().text_size(px(small)).text_color(p.faint).child(t);
        match ci.logs.get(&run_id) {
            None | Some(CiLog::Loading) => col = col.child(shimmer(SharedString::from(format!("ci-log-{run_id}")), "Reading the log…", p.muted)),
            Some(CiLog::Failed(e)) => col = col.child(note(format!("Couldn't read the log: {e}"))),
            Some(CiLog::Ready(jobs)) => {
                let report = jobs.iter().find(|(n, _)| n == job).map(|(_, r)| r);
                let failing: Vec<&Case> = report.map(|r| r.failed().collect()).unwrap_or_default();
                if failing.is_empty() { col = col.child(note("No failing test is named in its log.".into())); }
                for (i, c) in failing.iter().take(40).enumerate() {
                    let passes_here = local.is_some_and(|r| r.cases.iter().any(|l| l.name == c.name && l.outcome == Outcome::Passed));
                    col = col.child(h_flex().id(SharedString::from(format!("ci-fail-{run_id}-{i}"))).h(px(22.)).gap_1p5().items_center().text_size(px(small))
                        .tip(c.name.clone())
                        .child(Icon::new(IconName::CircleX).size(px(11.)).text_color(p.danger))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(c.name.clone()))
                        .when(passes_here, |d| d.child(div().flex_shrink_0().text_color(p.success).child("passes here"))));
                }
                if failing.len() > 40 { col = col.child(note(format!("{} more", failing.len() - 40))); }
                // What to hand an agent: the failing tests of this job, with their output.
                let pairs: Vec<(String, String)> = failing.iter().map(|c| (c.name.clone(), c.output.clone())).collect();
                let line = self.tests_plan().map(|pl| pl.line.clone()).unwrap_or_else(|| "the project's tests".into());
                if !pairs.is_empty() {
                    col = col.child(h_flex().pt_1().child(super::view::ghost_button(SharedString::from(format!("ci-fix-{run_id}")), "Fix with agent", p)
                        .on_click(cx.listener(move |ws, _, w, cx| ws.fix_tests(pairs.clone(), line.clone(), w, cx)))));
                }
            }
        }
        if !job_url.is_empty() {
            let url = job_url.to_string();
            col = col.child(div().id(SharedString::from(format!("ci-job-open-{run_id}-{job}"))).pt_0p5().text_size(px(small)).text_color(p.muted).cursor_pointer().hover(|d| d.text_color(p.text)).child("Open the job on GitHub").on_click(move |_, _, cx| cx.open_url(&url)));
        }
        col.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named, not `super::*`: that brings gpui's own `test` attribute in, which shadows the standard one.
    use super::{counts_text, overlay, seconds_text};
    use crate::testrun::{Case, Outcome, Report};

    fn case(name: &str, outcome: Outcome) -> Case { Case { name: name.into(), suite: String::new(), outcome, output: String::new(), at: None } }

    #[test]
    fn a_narrowed_run_replaces_only_the_tests_it_ran() {
        let base = Report { cases: vec![case("a", Outcome::Passed), case("b", Outcome::Failed), case("c", Outcome::Failed)], expected: 3, ..Default::default() };
        let fresh = Report { cases: vec![case("b", Outcome::Passed), case("c", Outcome::Failed)], expected: 2, ..Default::default() };
        let merged = overlay(&base, &fresh);
        assert_eq!(merged.cases.iter().map(|c| (c.name.as_str(), c.outcome)).collect::<Vec<_>>(), [("a", Outcome::Passed), ("b", Outcome::Passed), ("c", Outcome::Failed)]);
        assert_eq!((merged.counts(), merged.expected), ((2, 1, 0), 3));
    }

    #[test]
    fn the_counts_read_plainly() {
        let r = Report { cases: vec![case("a", Outcome::Passed), case("b", Outcome::Failed), case("c", Outcome::Ignored)], ..Default::default() };
        assert_eq!(counts_text(&r), "1 failed · 1 passed · 1 ignored");
        assert_eq!(counts_text(&Report::default()), "0 passed");
        assert_eq!((seconds_text(41.2), seconds_text(125.)), ("41 s".to_string(), "2 min 5 s".to_string()));
    }
}
