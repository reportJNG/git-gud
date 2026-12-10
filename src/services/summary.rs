//! The tiny bilingual (English + Arabic) result that every Claude task gets.
//!
//! Responsibility: describe, extract, validate and render the short `## Result` section of a
//! history report. Pure text handling, no I/O and no processes.
//!
//! How a summary comes about, in order of preference:
//!
//! 1. **Claude writes it.** Every task prompt asks Claude to end its answer with a
//!    `<work-summary>` block ([`INSTRUCTIONS`]). [`extract`] cuts that block out of the answer and
//!    [`parse_block`] reads it.
//! 2. **A second, tiny Claude call** summarises the *saved output only* ([`summarize_prompt`]) when
//!    the block is missing or invalid and the run itself completed. The runner owns that call.
//! 3. **Facts, not prose.** For failed or interrupted runs — and whenever neither of the above
//!    works — [`fallback`] builds fixed bilingual sentences from the structured outcome. A run that
//!    failed or was interrupted never uses Claude's own wording, so a failed verification can never
//!    be summarised as a success.
//!
//! Rules enforced here: at most [`MAX_BULLETS`] bullets per language, each at most
//! [`MAX_BULLET_CHARS`] characters, Arabic bullets must really contain Arabic, and everything is
//! passed through `sanitize::redact`.
//!
//! Callers: `services::claude_runner`, `services::history`.

use crate::services::claude_events::RunState;
use crate::services::sanitize;

/// Opening tag of the block Claude is asked to write.
pub const OPEN_TAG: &str = "<work-summary>";
/// Closing tag of the block Claude is asked to write.
pub const CLOSE_TAG: &str = "</work-summary>";
/// Most bullets kept per language.
pub const MAX_BULLETS: usize = 3;
/// Longest bullet kept, in characters.
pub const MAX_BULLET_CHARS: usize = 160;

/// The text appended to every task prompt (see `claude_runner::compose_prompt`).
pub const INSTRUCTIONS: &str = "When you are completely finished, end your final answer with exactly this block. The tags are read by a program, so keep them exactly as shown:\n\
<work-summary>\n\
EN:\n\
- <one short sentence about what you actually did>\n\
AR:\n\
- <the same sentence in simple, natural Arabic>\n\
</work-summary>\n\
Rules for the block: at most 3 bullets per language and the same facts in both; tiny sentences; mention only what you really did or saw; start a bullet with \"Suggested:\" (Arabic: \"مقترح:\") for a recommendation and with \"Open:\" (Arabic: \"معلّق:\") for an unresolved problem, so finished work is never confused with advice; never say that a test or check passed unless you ran it and saw it pass.";

/// The bilingual summary: bullets in both languages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// English bullets (at most [`MAX_BULLETS`]).
    pub en: Vec<String>,
    /// Arabic bullets (at most [`MAX_BULLETS`]).
    pub ar: Vec<String>,
}

impl Summary {
    /// Both languages present and the Arabic really is Arabic.
    pub fn is_valid(&self) -> bool {
        !self.en.is_empty()
            && !self.ar.is_empty()
            && self.ar.iter().all(|b| b.chars().any(is_arabic_letter))
    }

    /// English bullets joined one per line (database column).
    pub fn en_lines(&self) -> String {
        self.en.join("\n")
    }

    /// Arabic bullets joined one per line (database column).
    pub fn ar_lines(&self) -> String {
        self.ar.join("\n")
    }

    /// The `## Result` section of a report.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("## Result\n\n**EN**\n");
        for bullet in &self.en {
            out.push_str(&format!("- {bullet}\n"));
        }
        out.push_str("\n**AR**\n");
        for bullet in &self.ar {
            out.push_str(&format!("- {bullet}\n"));
        }
        out
    }
}

/// Whether `c` is in one of the Arabic Unicode blocks.
fn is_arabic_letter(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{08A0}'..='\u{08FF}')
}

/// Cut the last `<work-summary>` block out of `answer`. Returns the answer without the block
/// (trailing whitespace trimmed) and the block's inner text, if there was a complete one.
pub fn extract(answer: &str) -> (String, Option<String>) {
    let Some(open) = answer.rfind(OPEN_TAG) else {
        return (answer.to_string(), None);
    };
    let after = &answer[open + OPEN_TAG.len()..];
    let Some(close) = after.find(CLOSE_TAG) else {
        return (answer.to_string(), None);
    };
    let inner = after[..close].to_string();
    let mut rest = String::new();
    rest.push_str(answer[..open].trim_end());
    let tail = after[close + CLOSE_TAG.len()..].trim();
    if !tail.is_empty() {
        rest.push_str("\n\n");
        rest.push_str(tail);
    }
    (rest, Some(inner))
}

/// Strip a list marker (`-`, `*`, `•`, `1.`) from the start of a line.
fn strip_bullet(line: &str) -> &str {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix(['-', '*', '•']) {
        return rest.trim();
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        if let Some(rest) = t[digits..].strip_prefix(['.', ')']) {
            return rest.trim();
        }
    }
    t
}

/// Keep a bullet short and clean: collapsed whitespace, redacted, cut at [`MAX_BULLET_CHARS`].
fn clean_bullet(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let safe = sanitize::redact(&sanitize::strip_ansi(&flat));
    if safe.chars().count() <= MAX_BULLET_CHARS {
        safe
    } else {
        let mut cut: String = safe.chars().take(MAX_BULLET_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

/// Read the inside of a `<work-summary>` block: an `EN:` section and an `AR:` section of bullets.
/// Extra bullets are dropped, empty ones ignored. `None` unless the result passes
/// [`Summary::is_valid`].
pub fn parse_block(inner: &str) -> Option<Summary> {
    #[derive(PartialEq)]
    enum Section {
        None,
        En,
        Ar,
    }
    let mut section = Section::None;
    let mut summary = Summary::default();
    for line in inner.lines() {
        let t = line.trim();
        let upper = t.to_uppercase();
        if upper == "EN:" || upper == "**EN**" || upper == "EN" {
            section = Section::En;
            continue;
        }
        if upper == "AR:" || upper == "**AR**" || upper == "AR" {
            section = Section::Ar;
            continue;
        }
        let bullet = clean_bullet(strip_bullet(t));
        if bullet.is_empty() {
            continue;
        }
        match section {
            Section::En if summary.en.len() < MAX_BULLETS => summary.en.push(bullet),
            Section::Ar if summary.ar.len() < MAX_BULLETS => summary.ar.push(bullet),
            _ => {}
        }
    }
    summary.is_valid().then_some(summary)
}

/// Build a summary from structured facts only (fixed sentences, no model wording). `reason` is the
/// evaluated outcome's sentence and appears, cut short, in the English line of a failure.
pub fn fallback(state: RunState, reason: &str, denials: usize) -> Summary {
    let reason_short = clean_bullet(reason);
    match state {
        RunState::Completed => Summary {
            en: vec![
                "Claude finished. It gave no usable summary; read the full output below.".into(),
            ],
            ar: vec!["أنهى Claude المهمة. لم يقدّم ملخصاً واضحاً، راجع المخرجات الكاملة أدناه.".into()],
        },
        RunState::Incomplete => Summary {
            en: vec![format!(
                "Open: Claude finished, but {denials} action(s) were refused, so the work may be incomplete."
            )],
            ar: vec![format!(
                "معلّق: أنهى Claude المهمة لكن تم رفض {denials} إجراء، فقد يكون العمل ناقصاً."
            )],
        },
        RunState::Failed => Summary {
            en: vec![format!("The task failed: {reason_short}")],
            ar: vec!["فشلت المهمة. راجع قسم الأخطاء في هذا التقرير.".into()],
        },
        RunState::Interrupted => Summary {
            en: vec!["The task was interrupted before it finished.".into()],
            ar: vec!["تم إيقاف المهمة قبل أن تنتهي.".into()],
        },
    }
}

/// Combine Claude's own summary with the run's facts. Only a completed run may use Claude's words
/// as they are; an incomplete run keeps at most two of Claude's bullets after a fixed "Open:"
/// line; failed and interrupted runs use [`fallback`] only.
pub fn for_outcome(
    claude: Option<Summary>,
    state: RunState,
    reason: &str,
    denials: usize,
) -> Summary {
    match (state, claude) {
        (RunState::Completed, Some(own)) => own,
        (RunState::Incomplete, Some(own)) => {
            let mut head = fallback(state, reason, denials);
            head.en.extend(own.en.into_iter().take(MAX_BULLETS - 1));
            head.ar.extend(own.ar.into_iter().take(MAX_BULLETS - 1));
            head
        }
        _ => fallback(state, reason, denials),
    }
}

/// The prompt of the second, tiny summarising call. It only gets the saved output and must not
/// add anything that is not in it.
pub fn summarize_prompt(output: &str) -> String {
    format!(
        "Below is the complete output of a finished coding task. Write a very short result summary of it.\n\
Use ONLY facts stated in the output; do not invent results and do not claim anything passed unless the output says so.\n\
Reply with exactly this block and nothing else:\n\
{OPEN_TAG}\nEN:\n- ...\nAR:\n- ...\n{CLOSE_TAG}\n\
At most 3 bullets per language, tiny sentences, the Arabic in simple natural Arabic. Start a bullet with \"Suggested:\" (Arabic \"مقترح:\") for a recommendation and \"Open:\" (Arabic \"معلّق:\") for an unresolved issue.\n\n\
=== OUTPUT ===\n{output}\n=== END OF OUTPUT ===\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "Did the work.\n\n<work-summary>\nEN:\n- Fixed player sync.\n- Added regression tests.\n- Open: CI was not run.\nAR:\n- إصلاح مزامنة اللاعبين.\n- إضافة اختبارات لمنع تكرار المشكلة.\n- معلّق: لم يتم تشغيل CI.\n</work-summary>\n";

    #[test]
    fn the_block_is_cut_out_of_the_answer_and_parsed() {
        let (answer, inner) = extract(BLOCK);
        assert_eq!(answer, "Did the work.");
        let summary = parse_block(&inner.unwrap()).unwrap();
        assert_eq!(summary.en.len(), 3);
        assert_eq!(summary.ar.len(), 3);
        assert_eq!(summary.en[0], "Fixed player sync.");
        assert!(summary.ar[0].contains("إصلاح"));
    }

    #[test]
    fn markdown_has_the_documented_shape() {
        let (_, inner) = extract(BLOCK);
        let md = parse_block(&inner.unwrap()).unwrap().to_markdown();
        assert!(md.starts_with("## Result\n\n**EN**\n- Fixed player sync.\n"));
        assert!(md.contains("\n**AR**\n- إصلاح مزامنة اللاعبين.\n"));
    }

    #[test]
    fn more_than_three_bullets_are_dropped_and_long_ones_cut() {
        let inner = format!(
            "EN:\n- a\n- b\n- c\n- d\n- e\nAR:\n- {}\n- ب\n",
            "ا".repeat(400)
        );
        let s = parse_block(&inner).unwrap();
        assert_eq!(s.en, ["a", "b", "c"]);
        assert_eq!(s.ar.len(), 2);
        assert_eq!(s.ar[0].chars().count(), MAX_BULLET_CHARS);
    }

    #[test]
    fn a_summary_without_real_arabic_is_rejected() {
        assert!(parse_block("EN:\n- done\nAR:\n- done again\n").is_none());
        assert!(parse_block("EN:\n- done\n").is_none());
        assert!(parse_block("AR:\n- تم\n").is_none());
        assert!(parse_block("").is_none());
    }

    #[test]
    fn an_unclosed_or_missing_block_is_not_extracted() {
        assert_eq!(extract("plain answer"), ("plain answer".to_string(), None));
        let cut = "answer <work-summary>\nEN:\n- x";
        assert_eq!(extract(cut), (cut.to_string(), None));
    }

    #[test]
    fn numbered_and_star_bullets_work_and_secrets_are_redacted() {
        let inner = "EN:\n1. Rotated key ghp_abcdefghijklmnopqrstuvwxyz0123456789\nAR:\n* تم تدوير المفتاح\n";
        let s = parse_block(inner).unwrap();
        assert_eq!(s.en[0], "Rotated key [REDACTED]");
        assert_eq!(s.ar[0], "تم تدوير المفتاح");
    }

    #[test]
    fn failed_and_interrupted_runs_never_use_claudes_wording() {
        let (_, inner) = extract(BLOCK);
        let own = parse_block(&inner.unwrap());
        let failed = for_outcome(
            own.clone(),
            RunState::Failed,
            "verification failed: not pushed",
            0,
        );
        assert!(failed.en[0].starts_with("The task failed: verification failed"));
        assert!(!failed.en.iter().any(|b| b.contains("Fixed player sync")));
        assert!(failed.is_valid());
        let interrupted = for_outcome(own, RunState::Interrupted, "x", 0);
        assert!(interrupted.en[0].contains("interrupted"));
        assert!(interrupted.is_valid());
    }

    #[test]
    fn an_incomplete_run_leads_with_the_refusal_and_keeps_two_of_claudes_bullets() {
        let (_, inner) = extract(BLOCK);
        let own = parse_block(&inner.unwrap());
        let s = for_outcome(own, RunState::Incomplete, "refused", 2);
        assert_eq!(s.en.len(), 3);
        assert!(s.en[0].starts_with("Open: Claude finished, but 2 action(s)"));
        assert_eq!(s.en[1], "Fixed player sync.");
        assert!(s.is_valid());
    }

    #[test]
    fn a_completed_run_without_a_summary_gets_the_honest_fixed_text() {
        let s = for_outcome(None, RunState::Completed, "ok", 0);
        assert!(s.en[0].contains("no usable summary"));
        assert!(s.is_valid());
    }

    #[test]
    fn instructions_mention_the_tags_and_the_limits() {
        assert!(INSTRUCTIONS.contains(OPEN_TAG) && INSTRUCTIONS.contains(CLOSE_TAG));
        assert!(INSTRUCTIONS.contains("at most 3 bullets"));
        assert!(summarize_prompt("out").contains("=== OUTPUT ===\nout\n"));
    }
}
