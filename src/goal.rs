//! A project's one goal, kept in `<project>/.parcel/goal.md` so agents working in the repo can tick it too.
//! Parsed leniently; edits change only the lines they touch, so anything else in the file stays as written.
use std::path::{Path, PathBuf};

/// Where a line sits in the file: the header (before the first `##`), or under one of the known headings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section { Head, Checks, Steps, Later, Other }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item { pub done: bool, pub text: String }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Goal {
    pub title: String,
    /// Days as `YYYY-MM-DD`.
    pub started: Option<String>,
    pub due: Option<String>,
    pub budget: Option<f64>,
    /// Set once the goal is reached; a reached goal no longer counts as open.
    pub reached: Option<String>,
    /// How many steps the goal had when its steps were first written (`Steps at start: N`); 0 or missing
    /// until then. More steps than this means the goal grew after it started.
    pub steps_at_start: Option<usize>,
    /// "Done when": observable checks that say the goal is reached.
    pub checks: Vec<Item>,
    /// The steps that move it.
    pub steps: Vec<Item>,
    /// Ideas that are not for this goal.
    pub later: Vec<String>,
}

impl Goal {
    pub fn is_open(&self) -> bool { self.reached.is_none() }

    /// Steps added since the goal started; 0 while the start count isn't set yet.
    pub fn grown(&self) -> usize {
        match self.steps_at_start { Some(n) if n > 0 => self.steps.len().saturating_sub(n), _ => 0 }
    }

    /// The start count needs writing: the steps were just written and the count isn't set yet.
    pub fn needs_start_count(&self) -> bool { self.is_open() && !self.steps.is_empty() && self.steps_at_start.unwrap_or(0) == 0 }
}

pub fn path(root: &Path) -> PathBuf { root.join(".parcel").join("goal.md") }

/// A project's goal file, wherever the project is (so saving it in the editor can re-read the goals).
pub fn is_goal_file(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "goal.md") && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == ".parcel")
}

/// The project's goal, when it has a goal file.
pub fn load(root: &Path) -> Option<Goal> { std::fs::read_to_string(path(root)).ok().map(|t| parse(&t)) }

fn section_of(heading: &str) -> Section {
    let h = heading.to_lowercase();
    if h.contains("done when") || h.contains("check") { Section::Checks }
    else if h.contains("step") { Section::Steps }
    else if h.contains("later") || h.contains("not for") { Section::Later }
    else { Section::Other }
}

/// A list line: whether it has a box (and if it is ticked), and its text. None for any other line.
fn list_item(line: &str) -> Option<(Option<bool>, &str)> {
    let t = line.trim_start();
    let rest = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ "))?.trim_start();
    for (mark, done) in [("[ ]", false), ("[x]", true), ("[X]", true)] {
        if let Some(r) = rest.strip_prefix(mark) { return Some((Some(done), r.trim())); }
    }
    Some((None, rest.trim()))
}

/// "Due: 2026-11-10" (also "**Due:**", any case) → the value after the colon.
fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (k, v) = line.trim().trim_start_matches(['*', '_']).split_once(':')?;
    k.trim().trim_end_matches(['*', '_']).eq_ignore_ascii_case(key).then(|| v.trim().trim_start_matches(['*', '_']).trim())
}

fn day(v: &str) -> Option<String> {
    let d = v.get(..10)?;
    crate::usage::parse_day(d).map(|_| d.to_string())
}

fn money(v: &str) -> Option<f64> {
    let digits: String = v.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
    digits.parse().ok()
}

/// Every non-empty list item with its section and line number, the same way for reading and for ticking.
fn items(text: &str) -> Vec<(Section, usize, Option<bool>, String)> {
    let mut section = Section::Head;
    let mut out = vec![];
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if let Some(h) = t.strip_prefix("## ") { section = section_of(h); continue; }
        if let Some((done, body)) = list_item(line) { if !body.is_empty() { out.push((section, i, done, body.to_string())); } }
    }
    out
}

pub fn parse(text: &str) -> Goal {
    let mut g = Goal::default();
    let mut head = true;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("## ") { head = false; continue; }
        if !head { continue; }
        if let Some(title) = t.strip_prefix("# ") { if g.title.is_empty() { g.title = title.trim().to_string(); } continue; }
        if let Some(v) = field(t, "started") { g.started = day(v); }
        else if let Some(v) = field(t, "due") { g.due = day(v); }
        else if let Some(v) = field(t, "budget") { g.budget = money(v); }
        else if let Some(v) = field(t, "steps at start") { g.steps_at_start = v.split_whitespace().next().and_then(|n| n.parse().ok()); }
        else if let Some(v) = field(t, "reached") { g.reached = day(v).or_else(|| (!v.is_empty()).then(|| v.to_string())); }
    }
    for (section, _, done, body) in items(text) {
        match section {
            Section::Checks => g.checks.push(Item { done: done == Some(true), text: body }),
            Section::Steps => g.steps.push(Item { done: done == Some(true), text: body }),
            Section::Later => g.later.push(body),
            _ => {}
        }
    }
    g
}

/// Flips a list line's box; a plain bullet gets a ticked one.
fn flip(line: &str) -> String {
    let indent = line.len() - line.trim_start().len();
    let (head, rest) = line.split_at(indent + 2);
    let (pad, body) = rest.split_at(rest.len() - rest.trim_start().len());
    if let Some(r) = body.strip_prefix("[ ]") { format!("{head}{pad}[x]{r}") }
    else if let Some(r) = body.strip_prefix("[x]").or_else(|| body.strip_prefix("[X]")) { format!("{head}{pad}[ ]{r}") }
    else { format!("{head}{pad}[x] {body}") }
}

/// The text with the `index`-th item of `section` ticked or unticked; None when there is no such item.
pub fn toggle(text: &str, section: Section, index: usize) -> Option<String> {
    let line = items(text).into_iter().filter(|(s, ..)| *s == section).nth(index)?.1;
    Some(text.split_inclusive('\n').enumerate().map(|(i, l)| {
        if i != line { return l.to_string(); }
        let (body, end) = match l.strip_suffix("\r\n") { Some(b) => (b, "\r\n"), None => match l.strip_suffix('\n') { Some(b) => (b, "\n"), None => (l, "") } };
        format!("{}{end}", flip(body))
    }).collect())
}

/// The text with `Reached: <day>` set (replacing an earlier one), or removed when `day` is None. A new line
/// goes after the header's last field, else after the title.
pub fn set_reached(text: &str, day: Option<&str>) -> String { set_head_field(text, "Reached", day.map(str::to_string)) }

/// The text with `Steps at start: <n>` set (replacing an earlier one).
pub fn set_steps_at_start(text: &str, n: usize) -> String { set_head_field(text, "Steps at start", Some(n.to_string())) }

/// The text with the header field `key` set to `value` (replacing an earlier one), or removed when None.
fn set_head_field(text: &str, key: &str, value: Option<String>) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let head_end = lines.iter().position(|l| l.trim_start().starts_with("## ")).unwrap_or(lines.len());
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let new_line = value.map(|v| format!("{key}: {v}{newline}"));
    let mut out = String::new();
    if let Some(i) = lines[..head_end].iter().position(|l| field(l, key).is_some()) {
        for (j, l) in lines.iter().enumerate() { if j == i { if let Some(n) = &new_line { out.push_str(n); } } else { out.push_str(l); } }
        return out;
    }
    let Some(new_line) = new_line else { return text.to_string() };
    let after = lines[..head_end].iter().rposition(|l| ["started", "due", "budget", "steps at start", "reached"].iter().any(|k| field(l, k).is_some()))
        .or_else(|| lines[..head_end].iter().position(|l| l.trim_start().starts_with("# ")));
    match after {
        Some(i) => {
            for (j, l) in lines.iter().enumerate() {
                out.push_str(l);
                if j == i { if !l.ends_with('\n') { out.push_str(newline); } out.push_str(&new_line); }
            }
        }
        None => { out.push_str(&new_line); out.push_str(text); }
    }
    out
}

/// The text with the `index`-th item of `from` moved to the end of `to` (a step gets an open box, an idea a
/// plain bullet). An empty placeholder item under `to` is used up; a missing `to` heading is added at the end.
/// Only the moved line (and the placeholder) change. None when there is no such item.
pub fn move_item(text: &str, from: Section, index: usize, to: Section) -> Option<String> {
    let (_, src, _, body) = items(text).into_iter().filter(|(s, ..)| *s == from).nth(index)?;
    Some(place(text, Some(src), to, &body))
}

/// The text with `body` added as a new item at the end of `to` (the section is created when missing).
pub fn add_item(text: &str, to: Section, body: &str) -> String { place(text, None, to, body.trim()) }

/// `body` placed at the end of `to`, with line `skip` (the item it came from) left out.
fn place(text: &str, skip: Option<usize>, to: Section, body: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let moved = match to { Section::Steps | Section::Checks => format!("- [ ] {body}"), _ => format!("- {body}") };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Where it goes: the target's empty placeholder, else after its last item, else after its heading.
    let mut section = Section::Head;
    let (mut heading, mut last, mut empty) = (None, None, None);
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if let Some(h) = t.strip_prefix("## ") { section = section_of(h.trim_end()); if section == to && heading.is_none() { heading = Some(i); } continue; }
        if section != to || heading.is_none() { continue; }
        if let Some((_, b)) = list_item(l.trim_end_matches(['\r', '\n'])) {
            if b.is_empty() { if empty.is_none() { empty = Some(i); } } else { last = Some(i); }
        }
    }
    let mut out = String::new();
    let ensure_break = |out: &mut String| if !out.is_empty() && !out.ends_with('\n') { out.push_str(newline); };
    for (i, l) in lines.iter().enumerate() {
        if Some(i) == skip { continue; }
        if Some(i) == empty && last.is_none() { out.push_str(&moved); out.push_str(newline); continue; }
        out.push_str(l);
        if Some(i) == last.or(heading).filter(|_| empty.is_none() || last.is_some()) { ensure_break(&mut out); out.push_str(&moved); out.push_str(newline); }
    }
    if heading.is_none() {
        ensure_break(&mut out);
        let title = match to { Section::Steps => "Steps", Section::Checks => "Done when", _ => "Later" };
        if !out.is_empty() && !out.ends_with(&format!("{newline}{newline}")) { out.push_str(newline); }
        out.push_str(&format!("## {title}{newline}{moved}{newline}"));
    }
    out
}

/// A new goal file: the sentence, today as the start, a due day and a budget, and empty lists to fill in.
pub fn template(title: &str, started: &str, due: &str, budget: f64) -> String {
    format!("# {}\nStarted: {started}\nDue: {due}\nBudget: ${budget:.0}\nSteps at start: 0\n\n## Done when\n- [ ] \n\n## Steps\n- [ ] \n\n## Later\n", title.trim())
}

/// `day` moved by `n` days.
pub fn add_days(day: &str, n: i64) -> Option<String> { crate::usage::parse_day(day).map(|d| crate::usage::format_day(d + n)) }

/// Days from `from` to `to` (negative when `to` is earlier).
pub fn days_between(from: &str, to: &str) -> Option<i64> { Some(crate::usage::parse_day(to)? - crate::usage::parse_day(from)?) }

/// "Nov 10" for `2026-11-10`.
pub fn short_day(day: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = day.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(0);
    let d: u32 = day.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(0);
    match MONTHS.get(m.wrapping_sub(1)) { Some(name) if d > 0 => format!("{name} {d}"), _ => day.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Ship Parcel 1.0 to the Mac App Store\nStarted: 2026-11-03\nDue: 2026-11-10\nBudget: $60\n\n## Done when\n- [x] Release build passes on macOS\n- [ ] Tag v1.0.0 pushed\n\n## Steps\n- [x] Spend popover with a daily chart\n- [ ] Deck: switch between projects with running agents\n\nSome note an agent left.\n\n## Later\n- Server tags\n- FTPS resume\n";

    #[test]
    fn parses_the_sample() {
        let g = parse(SAMPLE);
        assert_eq!(g.title, "Ship Parcel 1.0 to the Mac App Store");
        assert_eq!(g.started.as_deref(), Some("2026-11-03"));
        assert_eq!(g.due.as_deref(), Some("2026-11-10"));
        assert_eq!(g.budget, Some(60.));
        assert!(g.is_open());
        assert_eq!(g.checks, vec![Item { done: true, text: "Release build passes on macOS".into() }, Item { done: false, text: "Tag v1.0.0 pushed".into() }]);
        assert_eq!(g.steps.len(), 2);
        assert!(g.steps[0].done && !g.steps[1].done);
        assert_eq!(g.later, vec!["Server tags".to_string(), "FTPS resume".to_string()]);
    }

    #[test]
    fn parses_leniently() {
        let g = parse("**Due:** 2026-12-01 (Monday)\n# Title\nbudget: $1,200.50\n## Next steps\n* [X] Done\n- plain step\n- [ ] \n## Notes\n- not counted\n");
        assert_eq!(g.title, "Title");
        assert_eq!(g.due.as_deref(), Some("2026-12-01"));
        assert_eq!(g.budget, Some(1200.5));
        assert_eq!(g.steps, vec![Item { done: true, text: "Done".into() }, Item { done: false, text: "plain step".into() }]);
        assert!(g.checks.is_empty() && g.later.is_empty());
        assert_eq!(parse(""), Goal::default());
    }

    #[test]
    fn toggles_only_that_line() {
        let t = toggle(SAMPLE, Section::Steps, 1).unwrap();
        assert!(t.contains("- [x] Deck: switch between projects with running agents\n"));
        assert_eq!(t.lines().count(), SAMPLE.lines().count());
        assert_eq!(t.replace("- [x] Deck", "- [ ] Deck"), SAMPLE);
        let t = toggle(SAMPLE, Section::Checks, 0).unwrap();
        assert!(t.contains("- [ ] Release build passes on macOS\n"));
        assert!(toggle(SAMPLE, Section::Steps, 5).is_none());
        // A plain bullet gets a ticked box; Windows line ends stay.
        assert_eq!(toggle("## Steps\r\n- plain\r\n", Section::Steps, 0).unwrap(), "## Steps\r\n- [x] plain\r\n");
    }

    #[test]
    fn sets_and_clears_reached() {
        let t = set_reached(SAMPLE, Some("2026-11-12"));
        assert!(t.contains("Budget: $60\nReached: 2026-11-12\n\n## Done when"));
        assert_eq!(parse(&t).reached.as_deref(), Some("2026-11-12"));
        let again = set_reached(&t, Some("2026-11-13"));
        assert_eq!(again.matches("Reached:").count(), 1);
        assert_eq!(set_reached(&t, None), SAMPLE);
        assert_eq!(set_reached("# Only a title", Some("2026-01-02")), "# Only a title\nReached: 2026-01-02\n");
    }

    #[test]
    fn template_reads_back() {
        let g = parse(&template("  Catalog in three languages ", "2026-11-03", "2026-11-17", 50.));
        assert_eq!(g.title, "Catalog in three languages");
        assert_eq!((g.started.as_deref(), g.due.as_deref(), g.budget), (Some("2026-11-03"), Some("2026-11-17"), Some(50.)));
        assert!(g.steps.is_empty() && g.checks.is_empty() && g.is_open());
    }

    #[test]
    fn steps_at_start_reads_writes_and_counts_growth() {
        let fresh = parse(&template("Goal", "2026-11-03", "2026-11-17", 50.));
        assert_eq!(fresh.steps_at_start, Some(0));
        assert!(!fresh.needs_start_count() && fresh.grown() == 0);
        // Steps written, count not set yet (missing or 0): it needs writing.
        assert!(parse(SAMPLE).needs_start_count());
        let t = set_steps_at_start(SAMPLE, 2);
        assert!(t.contains("Budget: $60\nSteps at start: 2\n\n## Done when"));
        let g = parse(&t);
        assert_eq!(g.steps_at_start, Some(2));
        assert!(!g.needs_start_count() && g.grown() == 0);
        // Replaces, never duplicates; the template's 0 is replaced in place.
        let t = set_steps_at_start(&t, 1);
        assert_eq!(t.matches("Steps at start:").count(), 1);
        assert_eq!(parse(&t).grown(), 1);
        let tpl = set_steps_at_start(&template("G", "2026-11-03", "2026-11-17", 50.), 4);
        assert!(tpl.contains("Budget: $50\nSteps at start: 4\n"));
        // Reached goes after it; a reached goal doesn't need the count.
        let r = set_reached(&t, Some("2026-11-12"));
        assert!(r.contains("Steps at start: 1\nReached: 2026-11-12\n"));
        assert!(!parse(&r).needs_start_count());
        assert_eq!(parse("# T\nSteps at start: 3 (Nov 3)\n").steps_at_start, Some(3));
    }

    #[test]
    fn moves_between_steps_and_later() {
        // Later → Steps: appended after the last step with an open box; only those two lines change.
        let t = move_item(SAMPLE, Section::Later, 1, Section::Steps).unwrap();
        assert!(t.contains("- [ ] Deck: switch between projects with running agents\n- [ ] FTPS resume\n\nSome note"));
        assert!(t.ends_with("## Later\n- Server tags\n"));
        assert_eq!(t.lines().count(), SAMPLE.lines().count());
        let g = parse(&t);
        assert_eq!(g.steps.len(), 3);
        assert_eq!(g.later, vec!["Server tags".to_string()]);
        // Steps → Later: a plain bullet at the end of Later; back again gives the sample.
        let back = move_item(&t, Section::Steps, 2, Section::Later).unwrap();
        assert_eq!(back, SAMPLE);
        assert!(move_item(SAMPLE, Section::Later, 9, Section::Steps).is_none());
        // The template's empty placeholder is used up; an empty Later gets the idea under its heading.
        let tpl = template("G", "2026-11-03", "2026-11-17", 50.);
        let t = move_item(&format!("{tpl}- Idea\n"), Section::Later, 0, Section::Steps).unwrap();
        assert!(t.contains("## Steps\n- [ ] Idea\n\n## Later\n"));
        assert_eq!(parse(&t).steps.len(), 1);
        let t2 = move_item(&t, Section::Steps, 0, Section::Later).unwrap();
        assert!(t2.ends_with("## Later\n- Idea\n"));
        // No Later heading: one is added at the end; Windows line ends stay.
        let t = move_item("# G\r\n## Steps\r\n- [ ] a\r\n- [ ] b", Section::Steps, 1, Section::Later).unwrap();
        assert_eq!(t, "# G\r\n## Steps\r\n- [ ] a\r\n\r\n## Later\r\n- b\r\n");
    }

    #[test]
    fn day_math() {
        assert_eq!(add_days("2026-11-03", 14).as_deref(), Some("2026-11-17"));
        assert_eq!(add_days("2026-12-25", 10).as_deref(), Some("2027-01-04"));
        assert_eq!(days_between("2026-11-03", "2026-11-10"), Some(7));
        assert_eq!(days_between("2026-11-10", "2026-11-03"), Some(-7));
        assert_eq!(short_day("2026-11-10"), "Nov 10");
        assert!(is_goal_file(&path(Path::new("/tmp/project"))));
        assert!(!is_goal_file(Path::new("/tmp/project/goal.md")));
    }
}
