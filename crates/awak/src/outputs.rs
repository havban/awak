//! What a chat produced, for its Outputs panel: the links in Claude's
//! replies, commands and their output (pull requests, tickets, builds,
//! artifacts, pages), and the files it wrote or edited. The web app has the
//! same rules (web/src/lib/outputs.ts).

/// What a link is, for its group and label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Pr,
    Ticket,
    Build,
    Artifact,
    Web,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Pr => "Pull requests and issues",
            Kind::Ticket => "Tickets",
            Kind::Build => "Builds",
            Kind::Artifact => "Artifacts",
            Kind::Web => "Links",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub url: String,
    pub kind: Kind,
    pub label: String,
}

/// Links and files, most recent first, each once: the links the user gave
/// (`asked`), and what the chat made or found (`links`, `files`).
#[derive(Default, Debug, Clone)]
pub struct Outputs {
    pub asked: Vec<Link>,
    pub links: Vec<Link>,
    pub files: Vec<String>,
    /// Jira sites this chat used ("https://acme.atlassian.net"): bare ticket
    /// keys in its text ("PROJ-5670") become links to them.
    pub jira: Vec<String>,
}

const MAX: usize = 300;

/// Words shaped like ticket keys that are not tickets.
const NOT_TICKETS: [&str; 16] = ["UTF", "SHA", "ISO", "RFC", "AES", "PR", "HTTP", "TLS", "SSL", "MD", "CVE", "GPT", "ES", "COVID", "IPV", "X"];

impl Outputs {
    /// The links in the user's message. Whoever mentioned a link first owns
    /// it: one the chat made stays the chat's when the user pastes it back.
    pub fn add_asked(&mut self, text: &str) {
        self.learn_jira(text);
        for url in links_in(text).into_iter().chain(self.ticket_links(text)) {
            if self.links.iter().any(|l| l.url == url) {
                continue;
            }
            let (kind, label) = label(&url);
            self.asked.retain(|l| l.url != url);
            self.asked.insert(0, Link { url, kind, label });
        }
        self.asked.truncate(MAX);
    }

    /// The links in a piece of text (a reply, a command, its output), and
    /// its bare ticket keys once the chat's Jira site is known; one the user
    /// gave first stays theirs.
    pub fn add_text(&mut self, text: &str) {
        self.learn_jira(text);
        for url in links_in(text).into_iter().chain(self.ticket_links(text)) {
            if self.asked.iter().any(|l| l.url == url) {
                continue;
            }
            let (kind, label) = label(&url);
            self.links.retain(|l| l.url != url);
            self.links.insert(0, Link { url, kind, label });
        }
        self.links.truncate(MAX);
    }

    /// Notes the Jira sites in text: any address on one, API calls too.
    fn learn_jira(&mut self, text: &str) {
        for url in all_links_in(text) {
            let Some((scheme, after)) = url.split_once("://") else { continue };
            let host = after.split(['/', '?', '#']).next().unwrap_or("");
            let jira = host.ends_with(".atlassian.net") || host.starts_with("jira.") || url.contains("/browse/") && host.contains("jira");
            let base = format!("{scheme}://{host}");
            if jira && !self.jira.contains(&base) {
                self.jira.push(base);
            }
        }
    }

    /// Browse links for the bare ticket keys in text ("PROJ-5670"), on the
    /// chat's Jira site; none before one is known.
    fn ticket_links(&self, text: &str) -> Vec<String> {
        let Some(base) = self.jira.first() else { return vec![] };
        let mut out = vec![];
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '/')) {
            // Part of a path or link (".../browse/PROJ-1") is not a bare key.
            if word.contains('/') {
                continue;
            }
            let Some((key, num)) = word.split_once('-') else { continue };
            let key_ok = key.len() >= 2 && key.len() <= 10 && key.starts_with(|c: char| c.is_ascii_uppercase()) && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            let num_ok = !num.is_empty() && num.len() <= 7 && num.chars().all(|c| c.is_ascii_digit());
            if key_ok && num_ok && !NOT_TICKETS.contains(&key) {
                let url = format!("{base}/browse/{word}");
                if !out.contains(&url) {
                    out.push(url);
                }
            }
        }
        out
    }

    /// A file a tool wrote or edited.
    pub fn add_file(&mut self, path: &str) {
        if path.trim().is_empty() {
            return;
        }
        self.files.retain(|f| f != path);
        self.files.insert(0, path.to_string());
        self.files.truncate(MAX);
    }

    pub fn len(&self) -> usize {
        self.asked.len() + self.links.len() + self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The tools that write files, and where their path is.
pub fn written_file(tool: &str, input: &serde_json::Value) -> Option<String> {
    match tool {
        "Write" | "Edit" | "MultiEdit" => input["file_path"].as_str().map(str::to_string),
        "NotebookEdit" => input["notebook_path"].as_str().map(str::to_string),
        _ => None,
    }
}

/// The http(s) links in text, without trailing punctuation, Markdown or
/// quotes, leaving out API calls and this machine (noise from commands).
pub fn links_in(text: &str) -> Vec<String> {
    all_links_in(text)
        .into_iter()
        .filter(|url| {
            let host = url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("");
            let noise = host.is_empty()
                || !host.contains('.')
                || host.starts_with("api.")
                || host.starts_with("localhost")
                || host.starts_with("127.")
                || url.contains("/api/")
                || url.contains("/rest/api/");
            !noise
        })
        .collect()
}

/// Every http(s) link in text, API calls included.
fn all_links_in(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(i) = rest.find("http") {
        let tail = &rest[i..];
        if !(tail.starts_with("https://") || tail.starts_with("http://")) {
            rest = &rest[i + 4..];
            continue;
        }
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | '\\' | '{' | '}')).unwrap_or(tail.len());
        let mut url = &tail[..end];
        // A Markdown link's ")" and a sentence's end are not the link's.
        loop {
            let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?', ']', '*']);
            let trimmed = if trimmed.ends_with(')') && trimmed.matches('(').count() < trimmed.matches(')').count() { &trimmed[..trimmed.len() - 1] } else { trimmed };
            if trimmed.len() == url.len() {
                break;
            }
            url = trimmed;
        }
        rest = &tail[end..];
        if !out.iter().any(|u| u == url) {
            out.push(url.to_string());
        }
    }
    out
}

/// A short name for a link: "PR Instore#755", "PROJ-5669", "Jenkins ·
/// PR-755 #2", or the host and the end of its path.
pub fn label(url: &str) -> (Kind, String) {
    let after = url.split("://").nth(1).unwrap_or(url);
    let mut parts = after.split(['?', '#']).next().unwrap_or(after).trim_end_matches('/').split('/');
    let host = parts.next().unwrap_or("");
    let path: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
    if host == "github.com" && path.len() >= 4 {
        let what = match path[2] {
            "pull" => Some("PR"),
            "issues" => Some("Issue"),
            _ => None,
        };
        if let Some(what) = what {
            return (Kind::Pr, format!("{what} {}#{}", path[1], path[3]));
        }
    }
    if let Some(i) = path.iter().position(|p| *p == "browse") {
        if let Some(key) = path.get(i + 1) {
            return (Kind::Ticket, key.to_string());
        }
    }
    if host.contains("jenkins") || path.windows(2).any(|w| w[0] == "job") {
        // …/job/A/job/B/job/PR-755/2 → "Jenkins · PR-755 #2"
        let jobs: Vec<&str> = path.windows(2).filter(|w| w[0] == "job").map(|w| w[1]).collect();
        let build = path.last().filter(|p| p.chars().all(|c| c.is_ascii_digit())).map(|n| format!(" #{n}")).unwrap_or_default();
        if let Some(job) = jobs.last() {
            return (Kind::Build, format!("Jenkins · {job}{build}"));
        }
    }
    if host == "claude.ai" && path.first() == Some(&"artifact") || after.contains("/artifact/") {
        return (Kind::Artifact, format!("Artifact · {}", path.last().unwrap_or(&host)));
    }
    let tail = path.iter().rev().take(2).rev().cloned().collect::<Vec<_>>().join("/");
    (Kind::Web, if tail.is_empty() { host.to_string() } else { format!("{host} · {tail}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_labels() {
        let text = "Pushed: [PR-755 #2](https://jenkins-build-ci-2.gdn-app.com/job/GitHub/job/acme/job/GDN/job/APPS/job/Instore/job/PR-755/2/), \
                    PR https://github.com/acme/Instore/pull/755. Ticket: https://acme.atlassian.net/browse/PROJ-5669\n\
                    curl -s 'https://api.github.com/repos/x/y' http://localhost:3000/ https://jira.x.com/rest/api/3/issue/A-1 \
                    see (https://docs.gradle.org/current/userguide/x.html).";
        let urls = links_in(text);
        assert_eq!(urls, [
            "https://jenkins-build-ci-2.gdn-app.com/job/GitHub/job/acme/job/GDN/job/APPS/job/Instore/job/PR-755/2/",
            "https://github.com/acme/Instore/pull/755",
            "https://acme.atlassian.net/browse/PROJ-5669",
            "https://docs.gradle.org/current/userguide/x.html",
        ]);
        let labels: Vec<(Kind, String)> = urls.iter().map(|u| label(u)).collect();
        assert_eq!(labels, [
            (Kind::Build, "Jenkins · PR-755 #2".into()),
            (Kind::Pr, "PR Instore#755".into()),
            (Kind::Ticket, "PROJ-5669".into()),
            (Kind::Web, "docs.gradle.org · userguide/x.html".into()),
        ]);
    }

    #[test]
    fn most_recent_first_once() {
        let mut o = Outputs::default();
        o.add_text("https://github.com/a/b/pull/1 and https://github.com/a/b/pull/2");
        o.add_text("again https://github.com/a/b/pull/1");
        assert_eq!(o.links.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["PR b#1", "PR b#2"]);
        o.add_file("/w/a.rs");
        o.add_file("/w/b.rs");
        o.add_file("/w/a.rs");
        assert_eq!(o.files, ["/w/a.rs", "/w/b.rs"]);
        assert_eq!(written_file("Edit", &serde_json::json!({"file_path": "/w/c.rs"})).as_deref(), Some("/w/c.rs"));
        assert_eq!(written_file("Read", &serde_json::json!({"file_path": "/w/c.rs"})), None);

        // The user's links are theirs: not listed again when Claude uses or
        // repeats them.
        o.add_asked("check https://jenkins.x.com/job/App/job/PR-9/3/ and https://github.com/a/b/pull/2");
        o.add_text("Looked at https://jenkins.x.com/job/App/job/PR-9/3/ for you; opened https://github.com/a/b/pull/7");
        assert_eq!(o.asked.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["Jenkins · PR-9 #3"], "PR b#2 was the chat's first: it stays the chat's");
        assert_eq!(o.links.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(), ["PR b#7", "PR b#1", "PR b#2"]);
        assert_eq!(o.len(), 1 + 3 + 2);

        // A bare ticket key ("PROJ-5670 is created") becomes a link once the
        // chat's Jira site is known (an API call is enough); look-alikes not.
        let mut o = Outputs::default();
        o.add_text("PROJ-5670 is created");
        assert!(o.links.is_empty(), "no Jira site yet");
        o.add_text(r#"curl -s https://acme.atlassian.net/rest/api/3/issue -d '{"project":"GOTH"}'"#);
        o.add_text("PROJ-5670 is created. Uses UTF-8, SHA-256 and the PR-755 job; see https://acme.atlassian.net/browse/PROJ-5669.");
        assert_eq!(o.links.iter().map(|l| (l.kind, l.label.as_str())).collect::<Vec<_>>(), [(Kind::Ticket, "PROJ-5670"), (Kind::Ticket, "PROJ-5669")]);
        assert_eq!(o.links[0].url, "https://acme.atlassian.net/browse/PROJ-5670");
        o.add_asked("open PROJ-5670 please");
        assert!(o.asked.is_empty(), "the chat made it: still the chat's");
    }
}
