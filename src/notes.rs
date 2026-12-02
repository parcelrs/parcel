//! A project's to-dos and notes, kept in `<project>/.parcel/notes.md` beside the goal so agents working in
//! the repo can read them too. Parsed leniently; edits change only the lines they touch.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Todo {
    pub done: bool,
    pub text: String,
    /// Line of the `- [ ]` item in the file.
    pub line: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    /// `YYYY-MM-DD` when the note starts with a day.
    pub day: Option<String>,
    pub text: String,
    /// Lines of the note in the file: the bullet and its indented continuation lines.
    pub lines: std::ops::Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    pub todos: Vec<Todo>,
    pub notes: Vec<Note>,
}

impl Notes {
    pub fn open_todos(&self) -> usize { self.todos.iter().filter(|t| !t.done).count() }
    pub fn is_empty(&self) -> bool { self.todos.is_empty() && self.notes.is_empty() }
}

pub fn path(root: &Path) -> PathBuf { root.join(".parcel").join("notes.md") }

/// A project's notes file, wherever the project is (so saving it in the editor re-reads the notes).
pub fn is_notes_file(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n == "notes.md") && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n == ".parcel")
}

pub fn load(root: &Path) -> Option<Notes> { std::fs::read_to_string(path(root)).ok().map(|t| parse(&t)) }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section { Todos, Notes, Other }

fn section_of(heading: &str) -> Section {
    let h = heading.to_lowercase();
    if h.contains("to do") || h.contains("todo") || h.contains("to-do") || h.contains("task") { Section::Todos }
    else if h.contains("note") || h.contains("idea") { Section::Notes }
    else { Section::Other }
}

/// `- [ ] text` / `- [x] text` → (done, text).
fn todo_line(line: &str) -> Option<(bool, &str)> {
    let rest = line.trim_start().strip_prefix("- ").or_else(|| line.trim_start().strip_prefix("* "))?;
    if let Some(t) = rest.strip_prefix("[ ] ") { Some((false, t.trim())) }
    else if let Some(t) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) { Some((true, t.trim())) }
    else if rest == "[ ]" || rest == "[x]" { Some((rest == "[x]", "")) }
    else { None }
}

fn bullet(line: &str) -> Option<&str> {
    let t = line.trim_start();
    t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).map(str::trim)
}

fn leading_day(text: &str) -> Option<(String, &str)> {
    let day = text.get(..10)?;
    let ok = day.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    if !ok { return None }
    let rest = text[10..].trim_start().trim_start_matches(['·', '-', '—', ':']).trim_start();
    Some((day.to_string(), rest))
}

/// To-dos are `- [ ]` items anywhere (a "## To do" heading is the usual place); notes are the other bullets
/// under a "## Notes" heading, with indented lines after a bullet kept as part of it.
pub fn parse(text: &str) -> Notes {
    let mut out = Notes::default();
    let mut section = Section::Other;
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("# ")) { section = section_of(h); i += 1; continue; }
        if let Some((done, t)) = todo_line(line) {
            if !t.is_empty() { out.todos.push(Todo { done, text: t.to_string(), line: i }); }
            i += 1;
            continue;
        }
        if section == Section::Notes {
            if let Some(b) = bullet(line) {
                let start = i;
                let mut parts = vec![b.to_string()];
                i += 1;
                while i < lines.len() && (lines[i].starts_with("  ") || lines[i].starts_with('\t')) && bullet(lines[i]).is_none() {
                    parts.push(lines[i].trim().to_string());
                    i += 1;
                }
                let joined = parts.join("\n");
                let (day, body) = match leading_day(&joined) { Some((d, rest)) => (Some(d), rest.to_string()), None => (None, joined.clone()) };
                if !body.trim().is_empty() || day.is_some() { out.notes.push(Note { day, text: body, lines: start..i }); }
                continue;
            }
        }
        i += 1;
    }
    out
}

pub fn template() -> String { "# Notes\n\n## To do\n\n## Notes\n".to_string() }

/// The line index just after the last item of `section`, or just after its heading; `None` without the heading.
fn section_end(lines: &[&str], want: Section) -> Option<usize> {
    let mut end = None;
    let mut section = Section::Other;
    for (i, line) in lines.iter().enumerate() {
        if let Some(h) = line.strip_prefix("## ") {
            if end.is_some() { break; }
            section = section_of(h);
            if section == want { end = Some(i + 1); }
            continue;
        }
        if section == want && !line.trim().is_empty() { end = Some(i + 1); }
    }
    end
}

fn ensure_section(lines: &mut Vec<String>, want: Section) -> usize {
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    if let Some(end) = section_end(&borrowed, want) { return end }
    if lines.last().is_some_and(|l| !l.trim().is_empty()) { lines.push(String::new()); }
    lines.push(format!("## {}", if want == Section::Todos { "To do" } else { "Notes" }));
    lines.len()
}

fn join(lines: Vec<String>) -> String { let mut s = lines.join("\n"); s.push('\n'); s }

/// `text` with `item` added at the end of the to-dos.
pub fn add_todo(text: &str, item: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let at = ensure_section(&mut lines, Section::Todos);
    lines.insert(at, format!("- [ ] {}", item.trim()));
    join(lines)
}

/// `text` with a dated note added at the end of the notes; further lines of `item` are indented under it.
pub fn add_note(text: &str, item: &str, day: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let at = ensure_section(&mut lines, Section::Notes);
    let mut parts = item.trim().lines();
    let first = parts.next().unwrap_or("").trim();
    lines.insert(at, format!("- {day} {first}"));
    for (n, more) in parts.enumerate() { lines.insert(at + 1 + n, format!("  {}", more.trim())); }
    join(lines)
}

pub fn toggle_todo(text: &str, index: usize) -> Option<String> {
    let todo = parse(text).todos.get(index)?.clone();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let line = lines.get_mut(todo.line)?;
    let (from, to) = if todo.done { ("[x] ", "[ ] ") } else { ("[ ] ", "[x] ") };
    let lower = line.replacen("[X] ", "[x] ", 1);
    *line = lower.replacen(from, to, 1);
    Some(join(lines))
}

pub fn remove_todo(text: &str, index: usize) -> Option<String> {
    let todo = parse(text).todos.get(index)?.clone();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if todo.line >= lines.len() { return None }
    lines.remove(todo.line);
    Some(join(lines))
}

pub fn remove_note(text: &str, index: usize) -> Option<String> {
    let note = parse(text).notes.get(index)?.clone();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if note.lines.end > lines.len() { return None }
    lines.drain(note.lines);
    Some(join(lines))
}

/// `text` without the done to-dos.
pub fn clear_done(text: &str) -> String {
    let done: Vec<usize> = parse(text).todos.iter().filter(|t| t.done).map(|t| t.line).collect();
    let lines: Vec<String> = text.lines().enumerate().filter(|(i, _)| !done.contains(i)).map(|(_, l)| l.to_string()).collect();
    join(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_todos_and_dated_notes() {
        let t = "# Notes\n\n## To do\n- [ ] Fix login\n- [x] Bump php\n\n## Notes\n- 2026-11-05 Server needs php 8.3\n  from MAMP\n- Plain idea\n";
        let n = parse(t);
        assert_eq!(n.todos.len(), 2);
        assert_eq!((n.todos[0].done, n.todos[0].text.as_str(), n.todos[0].line), (false, "Fix login", 3));
        assert!(n.todos[1].done);
        assert_eq!(n.notes.len(), 2);
        assert_eq!(n.notes[0].day.as_deref(), Some("2026-11-05"));
        assert_eq!(n.notes[0].text, "Server needs php 8.3\nfrom MAMP");
        assert_eq!(n.notes[0].lines, 7..9);
        assert_eq!(n.notes[1].day, None);
        assert_eq!(n.open_todos(), 1);
    }

    #[test]
    fn adds_into_the_right_section_and_creates_it() {
        let t = add_todo(&template(), "First");
        assert_eq!(t, "# Notes\n\n## To do\n- [ ] First\n\n## Notes\n");
        let t = add_todo(&t, "Second");
        assert_eq!(parse(&t).todos.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["First", "Second"]);
        let t = add_note(&t, "Line one\nline two", "2026-11-05");
        assert!(t.ends_with("## Notes\n- 2026-11-05 Line one\n  line two\n"), "{t}");
        // No headings at all: the section is appended.
        let t = add_note("Just text\n", "Hi", "2026-11-05");
        assert_eq!(t, "Just text\n\n## Notes\n- 2026-11-05 Hi\n");
        assert_eq!(parse(&t).notes[0].text, "Hi");
    }

    #[test]
    fn toggles_removes_and_clears() {
        let t = "## To do\n- [ ] a\n- [x] b\n- [ ] c\n\n## Notes\n- one\n  more\n- two\n";
        let t2 = toggle_todo(t, 0).unwrap();
        assert!(parse(&t2).todos[0].done);
        let t3 = toggle_todo(&t2, 1).unwrap();
        assert!(!parse(&t3).todos[1].done);
        let t4 = remove_todo(t, 2).unwrap();
        assert_eq!(parse(&t4).todos.len(), 2);
        let t5 = remove_note(t, 0).unwrap();
        assert_eq!(t5, "## To do\n- [ ] a\n- [x] b\n- [ ] c\n\n## Notes\n- two\n");
        let t6 = clear_done(t);
        assert_eq!(parse(&t6).todos.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(parse(&t6).notes.len(), 2);
    }
}
