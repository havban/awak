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
    /// The Jira site from Settings, used until the chat names one.
    pub site: Option<String>,
}

const MAX: usize = 300;

/// Words shaped like ticket keys that are not tickets.
pub const NOT_TICKETS: [&str; 16] = ["UTF", "SHA", "ISO", "RFC", "AES", "PR", "HTTP", "TLS", "SSL", "MD", "CVE", "GPT", "ES", "COVID", "IPV", "X"];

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

    /// The Jira site bare keys link to: the chat's first, else Settings'.
    pub fn jira_site(&self) -> Option<&str> {
        self.jira.first().or(self.site.as_ref()).map(String::as_str)
    }

    /// Browse links for the bare ticket keys in text ("PROJ-5670"), on the
    /// chat's Jira site; none before one is known.
    fn ticket_links(&self, text: &str) -> Vec<String> {
        let Some(base) = self.jira_site() else { return vec![] };
        let mut out = vec![];
        for (_, key) in ticket_keys(text) {
            let url = format!("{base}/browse/{key}");
            if !out.contains(&url) {
                out.push(url);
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

/// Whether a word is a ticket key ("PROJ-5670"): letters (digits after the
/// first) up to 10, a dash, up to 7 digits; not a look-alike (UTF-8).
pub fn is_key(word: &str) -> bool {
    let Some((key, num)) = word.split_once('-') else { return false };
    let key_ok = key.len() >= 2 && key.len() <= 10 && key.starts_with(|c: char| c.is_ascii_uppercase()) && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let num_ok = !num.is_empty() && num.len() <= 7 && num.chars().all(|c| c.is_ascii_digit());
    key_ok && num_ok && !NOT_TICKETS.contains(&key)
}

/// The ticket keys in text, where they are: bare words ("PROJ-5670"), not
/// part of a path or link, not in `code`. A number right after a key, with
/// as many digits, is shorthand for another in its project: "PROJ-5761 and
/// 5774", "PROJ-1, 2 and 3" (but not "PROJ-5761 and 2 others").
pub fn ticket_keys(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    // Links and `code`: no keys inside.
    let mut skip: Vec<std::ops::Range<usize>> = vec![];
    let mut from = 0;
    while let Some(i) = text[from..].find("http").map(|i| i + from) {
        let end = text[i..].find(char::is_whitespace).map_or(text.len(), |e| i + e);
        if text[i..].starts_with("https://") || text[i..].starts_with("http://") {
            skip.push(i..end);
        }
        from = end.max(i + 4);
    }
    let ticks: Vec<usize> = text.match_indices('`').map(|(i, _)| i).collect();
    for pair in ticks.chunks(2) {
        if let [a, b] = pair {
            skip.push(*a..*b + 1);
        }
    }
    let skipped = |r: &std::ops::Range<usize>| skip.iter().any(|s| s.start < r.end && r.start < s.end);
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '/' || c == '_';
    let mut out: Vec<(std::ops::Range<usize>, String)> = vec![];
    let mut i = 0;
    let b = text.as_bytes();
    while i < text.len() {
        if !is_word(text[i..].chars().next().unwrap_or(' ')) {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let end = text[i..].find(|c: char| !is_word(c)).map_or(text.len(), |e| i + e);
        let word = &text[i..end];
        if word.contains('/') || !is_key(word) || skipped(&(i..end)) {
            i = end;
            continue;
        }
        out.push((i..end, word.to_string()));
        let (project, num) = word.split_once('-').unwrap_or_default();
        // Shorthand: ", 5774", " and 5774", " & 5774", ", and 5774".
        let mut at = end;
        loop {
            let rest = &text[at..];
            let sep = [", and ", ", ", " and ", " & ", " or ", ", or "].iter().find(|s| rest.starts_with(**s));
            let Some(sep) = sep else { break };
            let n0 = at + sep.len();
            let n1 = text[n0..].find(|c: char| !c.is_ascii_digit()).map_or(text.len(), |e| n0 + e);
            let next = text[n1..].chars().next();
            // Followed by a letter, a dash or a decimal point: not a key.
            let clean = next.is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '%' || (c == '.' && b.get(n1 + 1).is_some_and(u8::is_ascii_digit))));
            if n1 - n0 != num.len() || !clean || skipped(&(n0..n1)) {
                break;
            }
            out.push((n0..n1, format!("{project}-{}", &text[n0..n1])));
            at = n1;
        }
        i = at.max(end);
    }
    out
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
/// quotes, each in one form (a PR's /files page or a ticket's tracking
/// query is the PR, the ticket), leaving out noise: API calls, this
/// machine, a site's bare address, "create a pull request" links, XML and
/// SVG namespaces, the "Generated with Claude Code" footer.
pub fn links_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for url in all_links_in(text) {
        let after = url.split("://").nth(1).unwrap_or("");
        let host = after.split(['/', '?', '#']).next().unwrap_or("");
        let path = after[host.len()..].split(['?', '#']).next().unwrap_or("").trim_matches('/');
        let noise = host.is_empty()
            || !host.contains('.')
            || host.starts_with("api.")
            || host.starts_with("localhost")
            || host.starts_with("127.")
            || host == "www.w3.org"
            || path.is_empty()
            || url.contains("/api/")
            || url.contains("/rest/api/")
            || (host == "github.com" && path.split('/').nth(2) == Some("pull") && path.split('/').nth(3) == Some("new"))
            || (host == "claude.com" && path == "claude-code");
        let url = canonical(&url);
        if !noise && !out.contains(&url) {
            out.push(url);
        }
    }
    out
}

/// Query parameters that only track where a click came from.
const TRACKING: [&str; 14] = ["atlOrigin", "fbclid", "gclid", "ref", "ref_src", "source", "si", "igshid", "mc_cid", "mc_eid", "_hsenc", "_hsmi", "spm", "trk"];

/// One form per thing: a GitHub PR or issue without its sub-page
/// (/changes, /files, a comment), a ticket without query, a Jenkins build
/// without its sub-page (/console, /artifact); any other link without its
/// fragment and its tracking parameters (utm_…, atlOrigin, …).
fn canonical(url: &str) -> String {
    let (kind, _) = label(url);
    let Some((scheme, after)) = url.split_once("://") else { return url.to_string() };
    let no_frag = after.split('#').next().unwrap_or(after);
    let (path, query) = no_frag.split_once('?').unwrap_or((no_frag, ""));
    let path = path.trim_end_matches('/');
    let parts: Vec<&str> = path.split('/').collect();
    match kind {
        Kind::Pr if parts.len() >= 5 => format!("{scheme}://{}", parts[..5].join("/")),
        Kind::Ticket => format!("{scheme}://{path}"),
        // …/job/X/job/PR-755/2/console → …/job/PR-755/2
        Kind::Build => {
            let last_job = parts.iter().rposition(|p| *p == "job").map_or(parts.len(), |i| (i + 2).min(parts.len()));
            let build = parts.get(last_job).filter(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty()).map_or(last_job, |_| last_job + 1);
            format!("{scheme}://{}", parts[..build.min(parts.len())].join("/"))
        }
        _ => {
            let kept: Vec<&str> = query.split('&').filter(|kv| {
                let k = kv.split('=').next().unwrap_or("");
                !k.is_empty() && !k.starts_with("utm_") && !TRACKING.contains(&k)
            }).collect();
            if kept.is_empty() { format!("{scheme}://{path}") } else { format!("{scheme}://{path}?{}", kept.join("&")) }
        }
    }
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
        // An HTML entity after a link ("…/svg&quot;") is not the link's.
        if let Some(i) = url.find("&quot").or_else(|| url.find("&#")).or_else(|| url.find("&gt")).or_else(|| url.find("&lt")) {
            url = &url[..i];
        }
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

/// A short name for a link: "PR shop-app#755", "PROJ-5669", "Jenkins ·
/// PR-755 #2", or the host and the end of its path.
pub fn label(url: &str) -> (Kind, String) {
    let after = url.split("://").nth(1).unwrap_or(url);
    let mut parts = after.split(['?', '#']).next().unwrap_or(after).trim_end_matches('/').split('/');
    let host = parts.next().unwrap_or("");
    let path: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
    if host == "github.com" && path.len() >= 4 && path[3].chars().all(|c| c.is_ascii_digit()) {
        let what = match path[2] {
            "pull" => Some("PR"),
            "issues" => Some("Issue"),
            _ => None,
        };
        if let Some(what) = what {
            return (Kind::Pr, format!("{what} {}#{}", path[1], path[3]));
        }
    }
    if let Some(i) = path.iter().position(|p| *p == "browse")
        && let Some(key) = path.get(i + 1) {
            return (Kind::Ticket, key.to_string());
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
        let text = "Pushed: [PR-755 #2](https://ci.example.com/job/GitHub/job/acme/job/TEAM/job/APPS/job/shop-app/job/PR-755/2/), \
                    PR https://github.com/acme/shop-app/pull/755. Ticket: https://acme.atlassian.net/browse/PROJ-5669\n\
                    curl -s 'https://api.github.com/repos/x/y' http://localhost:3000/ https://jira.x.com/rest/api/3/issue/A-1 \
                    see (https://docs.gradle.org/current/userguide/x.html).";
        let urls = links_in(text);
        assert_eq!(urls, [
            "https://ci.example.com/job/GitHub/job/acme/job/TEAM/job/APPS/job/shop-app/job/PR-755/2",
            "https://github.com/acme/shop-app/pull/755",
            "https://acme.atlassian.net/browse/PROJ-5669",
            "https://docs.gradle.org/current/userguide/x.html",
        ]);
        let labels: Vec<(Kind, String)> = urls.iter().map(|u| label(u)).collect();
        assert_eq!(labels, [
            (Kind::Build, "Jenkins · PR-755 #2".into()),
            (Kind::Pr, "PR shop-app#755".into()),
            (Kind::Ticket, "PROJ-5669".into()),
            (Kind::Web, "docs.gradle.org · userguide/x.html".into()),
        ]);
    }

    /// The same PR or ticket by another address is one link; noise is left out.
    #[test]
    fn one_link_per_thing_and_no_noise() {
        let text = "https://github.com/acme/ci-jobs/pull/219 \
                    https://github.com/acme/ci-jobs/pull/219/files#diff-1 \
                    https://github.com/acme/ci-jobs/pull/new/proj-5666 \
                    https://acme.atlassian.net/browse/PROJ-5666 https://acme.atlassian.net/browse/PROJ-5666?atlOrigin=eyJ \
                    xmlns=\"http://www.w3.org/2000/svg&quot; https://ci.example.com https://acme.atlassian.net/ \
                    🤖 Generated with [Claude Code](https://claude.com/claude-code) https://teams.cloud.microsoft/l/chat/";
        assert_eq!(links_in(text), [
            "https://github.com/acme/ci-jobs/pull/219",
            "https://acme.atlassian.net/browse/PROJ-5666",
            "https://teams.cloud.microsoft/l/chat",
        ]);
        // A PR's /changes, a build's console or artifacts, tracking
        // parameters and #sections: the same thing; a search query stays.
        let more = "https://github.com/a/b/pull/7/changes https://github.com/a/b/pull/7#issuecomment-1 \
                    https://ci.x.com/job/App/job/PR-9/3/console https://ci.x.com/job/App/job/PR-9/3/artifact/app.apk https://ci.x.com/job/App/job/PR-9/3/ \
                    https://docs.x.com/guide?utm_source=slack&utm_medium=x#setup https://docs.x.com/guide \
                    https://search.x.com/find?q=awak&ref=home";
        assert_eq!(links_in(more), [
            "https://github.com/a/b/pull/7",
            "https://ci.x.com/job/App/job/PR-9/3",
            "https://docs.x.com/guide",
            "https://search.x.com/find?q=awak",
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
        o.add_text(r#"curl -s https://acme.atlassian.net/rest/api/3/issue -d '{"project":"PROJ"}'"#);
        o.add_text("PROJ-5670 is created. Uses UTF-8, SHA-256 and the PR-755 job; see https://acme.atlassian.net/browse/PROJ-5669.");
        assert_eq!(o.links.iter().map(|l| (l.kind, l.label.as_str())).collect::<Vec<_>>(), [(Kind::Ticket, "PROJ-5670"), (Kind::Ticket, "PROJ-5669")]);
        assert_eq!(o.links[0].url, "https://acme.atlassian.net/browse/PROJ-5670");
        o.add_asked("open PROJ-5670 please");
        assert!(o.asked.is_empty(), "the chat made it: still the chat's");
    }

    /// Ticket keys and their shorthand; look-alikes, links and code left out.
    #[test]
    fn ticket_keys_in_text() {
        let keys = |t: &str| ticket_keys(t).into_iter().map(|(_, k)| k).collect::<Vec<_>>();
        assert_eq!(keys("Close PROJ-5761 and 5774 / Close PROJ-5514 now"), ["PROJ-5761", "PROJ-5774", "PROJ-5514"]);
        assert_eq!(keys("PROJ-1, 2 and 3; OPS-10, 11, and 12."), ["PROJ-1", "PROJ-2", "PROJ-3", "OPS-10", "OPS-11", "OPS-12"]);
        // Not shorthand: another length, a count, a decimal, a version.
        assert_eq!(keys("PROJ-5761 and 2 others"), ["PROJ-5761"]);
        assert_eq!(keys("PROJ-12 and 34.5, PROJ-12 and 34%"), ["PROJ-12", "PROJ-12"]);
        assert_eq!(keys("PROJ-12 and 34-x"), ["PROJ-12"]);
        // Look-alikes, paths, links, branches, code.
        assert!(keys("UTF-8, SHA-256, PR-755, X-1, proj-12, A-1").is_empty());
        assert!(keys("src/PROJ-12/x feature/PROJ-12-fix PROJ-12-fix foo_PROJ-1").is_empty());
        assert!(keys("see https://acme.atlassian.net/browse/PROJ-7 and https://x.example.com/?k=PROJ-8").is_empty());
        assert_eq!(keys("run `git log PROJ-9` for PROJ-10"), ["PROJ-10"]);
        // Where: the shorthand's range is its number only.
        let t = "Close PROJ-5761 and 5774";
        assert_eq!(ticket_keys(t).iter().map(|(r, _)| &t[r.clone()]).collect::<Vec<_>>(), ["PROJ-5761", "5774"]);
        // The site from Settings until the chat names one.
        let mut o = Outputs { site: Some("https://tickets.example.com".into()), ..Outputs::default() };
        o.add_text("PROJ-1 and 2");
        assert_eq!(o.links.iter().map(|l| l.url.as_str()).collect::<Vec<_>>(), ["https://tickets.example.com/browse/PROJ-2", "https://tickets.example.com/browse/PROJ-1"], "most recent first");
        o.add_text("https://acme.atlassian.net/browse/PROJ-3");
        assert_eq!(o.jira_site(), Some("https://acme.atlassian.net"));
    }
}
