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
/// that starts the same way, else the words that usually follow the last ones in earlier prompts, else the rest of
/// the word being typed from the words around (the conversation, file names, earlier prompts), the most frequent
/// first. None when nothing fits well.
pub fn complete(typed: &str, history: &[String], vocab: &[String]) -> Option<String> {
    if typed.trim().chars().count() < 2 || typed.starts_with('/') || typed.ends_with('\n') { return None; }
    let low = typed.to_lowercase();
    // A whole earlier prompt (newest first), when at least a few characters already match.
    if low.trim().chars().count() >= 4 {
        if let Some(p) = history.iter().rev().find(|p| p.len() > typed.len() && p.to_lowercase().starts_with(&low)) {
            return Some(p[typed.len()..].to_string());
        }
    }
    if let Some(p) = phrase(typed, history) { return Some(p); }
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

/// How the person usually goes on after the words just typed, wherever in a prompt they come: up to three words back
/// are looked for (the longest run that is known wins), and as many follow as earlier prompts agree on.
fn phrase(typed: &str, history: &[String]) -> Option<String> {
    let mut before: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    let part = if typed.ends_with(char::is_whitespace) { String::new() } else { before.pop()? };
    let prompts: Vec<(Vec<&str>, Vec<String>)> = history.iter().rev().map(|p| { let w: Vec<&str> = p.split_whitespace().take(120).collect(); let low = w.iter().map(|x| x.to_lowercase()).collect(); (w, low) }).collect();
    for k in (1..=before.len().min(3)).rev() {
        let ctx = &before[before.len() - k..];
        // Where it was said, the newest prompt first: (prompt, the word that follows).
        let mut at: Vec<(usize, usize)> = vec![];
        for (p, (_, low)) in prompts.iter().enumerate() {
            for i in k..low.len() { if low[i - k..i] == *ctx && low[i].starts_with(&part) && low[i].len() > part.len() { at.push((p, i)); } }
        }
        // One word alone says little: it takes two prompts that agree.
        let least = if k == 1 { 2 } else { 1 };
        let mut said: Vec<&str> = vec![];
        for n in 0..6 {
            let mut best: Option<(&str, usize)> = None;
            for &(p, i) in &at {
                let Some(w) = prompts[p].1.get(i + n) else { continue };
                let c = at.iter().filter(|&&(q, j)| prompts[q].1.get(j + n) == Some(w)).count();
                if best.is_none_or(|(_, most)| c > most) { best = Some((w, c)); }
            }
            let Some((w, c)) = best else { break };
            if c < least || (c == 1 && n >= 5) { break; }
            at.retain(|&(p, i)| prompts[p].1.get(i + n).is_some_and(|x| x == w));
            let (p, i) = at[0];
            said.push(prompts[p].0[i + n]);
            if w.ends_with(['.', '!', '?', ':']) { break; }
        }
        if said.is_empty() { continue; }
        let all = said.join(" ");
        return all.char_indices().nth(part.chars().count()).map(|(i, _)| all[i..].to_string());
    }
    None
}

/// What stands in the empty field, for Tab to take: an answer when the agent asks or something failed, else what the
/// person says most (three times at least, a few words), else the first of `next_steps`.
pub fn likely_next(last_reply: &str, said: &[String], turkish: bool) -> Option<String> {
    let first = *next_steps(last_reply, turkish).first()?;
    if ["Yes, go ahead", "Evet, devam et", "Fix it", "Düzelt"].contains(&first) { return Some(first.into()); }
    let mut best: Option<(&String, usize)> = None;
    for s in said.iter().rev().filter(|s| (2..=40).contains(&s.trim().chars().count()) && !s.starts_with('/') && !s.contains('\n')) {
        let c = said.iter().filter(|x| x.trim().to_lowercase() == s.trim().to_lowercase()).count();
        if c >= 3 && best.is_none_or(|(_, most)| c > most) { best = Some((s, c)); }
    }
    Some(best.map(|(s, _)| s.trim().to_string()).unwrap_or_else(|| first.into()))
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
    fn goes_on_the_way_earlier_prompts_did() {
        let h: Vec<String> = ["fix the login page and run the tests", "please run the tests on the server", "now check the login page"].map(String::from).into();
        assert_eq!(complete("then run ", &h, &[]).as_deref(), Some("the tests"));
        assert_eq!(complete("ok run the te", &h, &[]).as_deref(), Some("sts on the server"));
        // One word seen once isn't enough to guess from.
        assert_eq!(complete("I now ", &h, &[]), None);
        let tr: Vec<String> = ["değişiklikleri commitle ve pushla", "hepsini commitle ve pushla"].map(String::from).into();
        assert_eq!(complete("şimdi commitle ", &tr, &[]).as_deref(), Some("ve pushla"));
        assert_eq!(complete("Şimdi Commitle v", &tr, &[]).as_deref(), Some("e pushla"));
    }
    #[test]
    fn the_empty_field_guesses_what_is_said_most() {
        let said: Vec<String> = ["devam et", "Devam et", "hata var", "devam et"].map(String::from).into();
        assert_eq!(likely_next("Tamam, eklendi.", &said, true).as_deref(), Some("devam et"));
        assert_eq!(likely_next("Bunu da ekleyeyim mi?", &said, true).as_deref(), Some("Evet, devam et"));
        assert_eq!(likely_next("Done.", &said[2..], false).as_deref(), Some("Run the tests"));
        assert_eq!(likely_next("", &said, true), None);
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
