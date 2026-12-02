//! Suggestions for the prompt composer (Mac chat, mirrored on the phone): what to say next when the field is
//! empty, read from the agent's last reply, and earlier prompts that match what is being typed. Heuristics only:
//! no model is asked, so they are instant and free.

/// The last finished word when the system's spelling checker finds it misspelled: (its byte range in `text`,
/// the best guess). macOS only (NSSpellChecker, every language the system knows, detected by itself); None
/// elsewhere and for words with digits, paths or code in them.
pub fn spelling_fix(text: &str) -> Option<(std::ops::Range<usize>, String)> {
    let trimmed = text.trim_end();
    if trimmed.len() == text.len() || trimmed.is_empty() { return None; }
    let start = trimmed.rfind(|c: char| c.is_whitespace()).map(|i| i + 1).unwrap_or(0);
    let word = trimmed[start..].trim_matches(|c: char| ".,!?;:\"'()".contains(c));
    if word.chars().count() < 3 || !word.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-') { return None; }
    let at = start + trimmed[start..].find(word)?;
    let fix = mac_spell::guess(word)?;
    (fix != word).then(|| (at..at + word.len(), fix))
}

#[cfg(target_os = "macos")]
mod mac_spell {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::msg_send;
    use objc2_foundation::{NSArray, NSRange, NSString};

    /// The checker's best guess for a misspelled word (None when it is spelled right or has no guess).
    pub fn guess(word: &str) -> Option<String> {
        let cls = AnyClass::get(c"NSSpellChecker")?;
        let checker: Option<Retained<AnyObject>> = unsafe { msg_send![cls, sharedSpellChecker] };
        let checker = checker?;
        let s = NSString::from_str(word);
        let none: Option<&NSString> = None;
        let mut count: isize = 0;
        let bad: NSRange = unsafe { msg_send![&*checker, checkSpellingOfString: &*s, startingAt: 0isize, language: none, wrap: false, inSpellDocumentWithTag: 0isize, wordCount: &mut count] };
        if bad.length == 0 { return None; }
        let guesses: Option<Retained<NSArray<NSString>>> = unsafe { msg_send![&*checker, guessesForWordRange: bad, inString: &*s, language: none, inSpellDocumentWithTag: 0isize] };
        let first = guesses?.firstObject()?;
        Some(first.to_string())
    }
}

#[cfg(not(target_os = "macos"))]
mod mac_spell { pub fn guess(_: &str) -> Option<String> { None } }

/// Whether the person writes Turkish: most of their recent prompts carry Turkish letters.
pub fn prefers_turkish(history: &[String]) -> bool {
    let recent: Vec<&String> = history.iter().rev().take(20).collect();
    if recent.is_empty() { return false; }
    let tr = recent.iter().filter(|p| p.chars().any(|c| "çğıöşüÇĞİÖŞÜ".contains(c))).count();
    tr * 2 >= recent.len()
}

/// What the person will likely say next, from the agent's last reply: an answer to its question, fixing what
/// failed, verifying or shipping what was done, or simply going on. At most four, the likeliest first.
pub fn next_steps(last_reply: &str, turkish: bool) -> Vec<&'static str> {
    let t = last_reply.to_lowercase();
    let tail: String = t.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect();
    let has = |words: &[&str], s: &str| words.iter().any(|w| s.contains(w));
    let pick = |en: &'static str, tr: &'static str| if turkish { tr } else { en };
    let mut out: Vec<&'static str> = vec![];
    // It asks something: yes / no first.
    let asks = tail.trim_end().ends_with('?') || has(&["should i", "shall i", "want me to", "would you like", "do you want", "ister misin", "yapayım mı", "edeyim mi", "mı?", "mi?"], &tail);
    if asks { out.push(pick("Yes, go ahead", "Evet, devam et")); out.push(pick("No", "Hayır")); }
    // Something failed.
    if has(&["error", "failed", "failing", "doesn't compile", "panicked", "exception", "hata", "başarısız", "derlenmiyor"], &tail) {
        out.push(pick("Fix it", "Düzelt"));
    }
    // Work was done: check it, then ship it.
    if has(&["done", "updated", "added", "fixed", "implemented", "created", "changed", "tamam", "eklendi", "düzeltildi", "güncellendi", "hazır", "bitti"], &tail) {
        if !has(&["test result: ok", "all tests pass", "tests pass", "testler geçti"], &t) { out.push(pick("Run the tests", "Testleri çalıştır")); }
        out.push(pick("Commit and push", "Commit'le ve pushla"));
        out.push(pick("Review your changes", "Değişiklikleri gözden geçir"));
    }
    if out.is_empty() && !last_reply.trim().is_empty() { out.push(pick("Continue", "Devam et")); out.push(pick("Explain", "Açıkla")); }
    out.dedup();
    out.truncate(4);
    out
}

/// The rest of what is being typed, to show faintly after it and take with Tab: the rest of an earlier prompt
/// that starts the same way, else the rest of the word being typed from the words around (the conversation,
/// file names, earlier prompts), the most frequent first. None when nothing fits well.
pub fn complete(typed: &str, history: &[String], vocab: &[String]) -> Option<String> {
    if typed.trim().chars().count() < 2 || typed.starts_with('/') || typed.ends_with('\n') { return None; }
    let low = typed.to_lowercase();
    // A whole earlier prompt (newest first), when at least a few characters already match.
    if low.trim().chars().count() >= 4 {
        if let Some(p) = history.iter().rev().find(|p| p.len() > typed.len() && p.to_lowercase().starts_with(&low)) {
            return Some(p[typed.len()..].to_string());
        }
    }
    // The word under the cursor.
    if typed.ends_with(char::is_whitespace) { return None; }
    let start = typed.rfind(|c: char| c.is_whitespace() || "\"'`(".contains(c)).map(|i| i + 1).unwrap_or(0);
    let word = &typed[start..];
    if word.chars().count() < 2 { return None; }
    let wl = word.to_lowercase();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in vocab.iter().chain(history.iter()).flat_map(|t| t.split(|c: char| c.is_whitespace() || "\"'`(),;:".contains(c))) {
        let w = w.trim_end_matches(['.', '!', '?']);
        if w.chars().count() > word.chars().count() + 1 && w.chars().count() >= 4 && w.to_lowercase().starts_with(&wl) { *counts.entry(w).or_default() += 1; }
    }
    let best = counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.len().cmp(&a.0.len())))?.0;
    // Keep what was typed (its case), add the rest.
    best.char_indices().nth(word.chars().count()).map(|(i, _)| best[i..].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_question_gets_yes_and_no() {
        assert_eq!(next_steps("I can also add tests. Should I?", false)[..2], ["Yes, go ahead", "No"]);
        assert_eq!(next_steps("Bunu da ekleyeyim mi?", true)[..2], ["Evet, devam et", "Hayır"]);
    }
    #[test]
    fn done_work_is_checked_then_shipped() {
        let s = next_steps("Done. I updated the parser and added a test.", false);
        assert_eq!(s, ["Run the tests", "Commit and push", "Review your changes"]);
    }
    #[test]
    fn failures_ask_for_a_fix() { assert!(next_steps("The build failed with 3 errors.", false).contains(&"Fix it")); }
    #[test]
    fn completes_a_prompt_then_a_word() {
        let h: Vec<String> = vec!["commit and push the fix".into()];
        assert_eq!(complete("commit a", &h, &[]).as_deref(), Some("nd push the fix"));
        let v: Vec<String> = vec!["see src/ui/chat_view.rs and transcript.rs".into(), "transcript parsing".into()];
        assert_eq!(complete("look at transc", &h, &v).as_deref(), Some("ript"));
        assert_eq!(complete("look at ", &h, &v), None);
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn a_misspelled_word_gets_its_correction() {
        let (range, fix) = spelling_fix("please fix the conection ").expect("a guess");
        assert_eq!((range, fix.as_str()), (15..24, "connection"));
        assert!(spelling_fix("please fix the connection ").is_none());
        assert!(spelling_fix("please fix the conection").is_none());
    }
    #[test]
    fn turkish_is_read_from_history() {
        assert!(prefers_turkish(&["düzelt".into(), "testleri çalıştır".into(), "ok".into()]));
        assert!(!prefers_turkish(&["fix it".into(), "run tests".into()]));
    }
}
