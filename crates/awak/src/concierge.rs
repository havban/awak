//! The Concierge (the inbox chat's persona): a greeting and a quick word
//! when the user asks something, written by awak itself from what it knows,
//! so they cost no AI tokens and show at once.

use chrono::Timelike;

#[cfg(test)]
use crate::app::Shared;

/// "Good morning" … by the local hour.
fn hello(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        _ => "Hello",
    }
}

/// The welcome at the top of the inbox chat: a greeting, then what waits.
#[cfg(test)]
pub fn greeting(app: &Shared) -> (String, Vec<String>) {
    let jobs = app.jobs.lock().unwrap().clone();
    let next = crate::pagewatch::load(app).into_iter().filter_map(|w| w.next).min();
    greeting_from(&crate::replies::load(app), &crate::review::load(app), &jobs, next)
}

/// greeting, from what the caller holds (the window keeps all of it).
pub fn greeting_from(replies: &[crate::replies::Reply], reviews: &[crate::review::Review], jobs: &[crate::crew::Job], next: Option<chrono::DateTime<chrono::Utc>>) -> (String, Vec<String>) {
    let title = format!("{}. Welcome back.", hello(chrono::Local::now().hour()));
    let mut lines = vec![];
    let replies = replies.iter().filter(|r| r.state == crate::replies::State::Pending).count();
    if replies > 0 {
        lines.push(format!("{replies} {} for your OK in Replies.", if replies == 1 { "reply waits" } else { "replies wait" }));
    }
    let held = reviews.iter().filter(|r| r.hold.is_some() && !r.dismissed && !matches!(r.state, crate::review::State::WaitingFix | crate::review::State::Waiting)).count();
    let watched = reviews.iter().filter(|r| !r.dismissed && matches!(r.state, crate::review::State::WaitingFix | crate::review::State::Waiting | crate::review::State::Reviewing)).count();
    if held > 0 {
        lines.push(format!("{held} {} your OK to approve.", if held == 1 { "review needs" } else { "reviews need" }));
    }
    if watched > 0 {
        lines.push(format!("{watched} {} under way or watched for fixes.", if watched == 1 { "review is" } else { "reviews are" }));
    }
    let doing = jobs.iter().filter(|j| j.column == crate::crew::Column::Doing).count();
    let review = jobs.iter().filter(|j| j.column == crate::crew::Column::Review).count();
    if doing > 0 {
        lines.push(format!("Your crew is on {doing} {}.", if doing == 1 { "job" } else { "jobs" }));
    }
    if review > 0 {
        lines.push(format!("{review} finished {} for your review.", if review == 1 { "job waits" } else { "jobs wait" }));
    }
    if let Some(t) = next {
        lines.push(format!("I look at Slack and Teams again at {}.", t.with_timezone(&chrono::Local).format("%H:%M")));
    }
    if lines.is_empty() {
        lines.push("All quiet: nothing waits for you. Ask me anything about your work.".into());
    }
    (title, lines)
}

/// A quick word when the user asks something (before Claude answers).
pub fn ack(text: &str) -> String {
    let t = text.trim();
    let pick = |all: &[&'static str]| all[t.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize)) % all.len()];
    if t.ends_with('?') || ["what", "why", "how", "when", "where", "who", "which", "status", "apa", "kenapa", "bagaimana", "kapan"].iter().any(|w| t.to_lowercase().starts_with(w)) {
        pick(&["Let me look into that for you.", "Of course, one moment while I check.", "Good question, let me find out."]).to_string()
    } else {
        pick(&["Certainly, one moment.", "Right away.", "Of course, I'll see to it.", "With pleasure, I'm on it.", "Noted, I'm on it now."]).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets_by_the_hour_and_answers_at_once() {
        assert_eq!((hello(8), hello(14), hello(19), hello(2)), ("Good morning", "Good afternoon", "Good evening", "Hello"));
        assert!(ack("status?").contains("check") || ack("status?").contains("look") || ack("status?").contains("find"));
        assert_eq!(ack("post the summary in the thread"), ack("post the summary in the thread"), "the same words, the same reply");
        let dir = crate::test_dir().join(format!("awak-concierge-test-{}", std::process::id()));
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let (title, lines) = greeting(&app);
        assert!(title.ends_with("Welcome back.") && lines[0].starts_with("All quiet"), "{title} {lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
