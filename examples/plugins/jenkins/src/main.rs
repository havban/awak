//! Jenkins in awak: an example plugin you can use as it is.
//!
//! - Settings: Jenkins URL, user, API token (secret), the crew member who
//!   gets failed builds.
//! - Sidebar "Jenkins": each job with its status (refreshed every minute).
//! - Page "Jenkins builds": a card per job with Build, Give to <crew
//!   member> (a crew job with the failure and the end of its log) and Open.
//! - Tools for agents: `status`, `build` and `log`.
//! - A notification when a job that was green turns red.
//!
//! Build: `cargo build --release -p awak-jenkins-plugin`, then copy
//! `target/release/jenkins-plugin` and `plugin.json` into
//! `<awak data>/plugins/jenkins/`, press Settings → Plugins → Reload and
//! fill in its settings.

use std::collections::HashMap;
use std::time::Duration;

use awak_plugin::*;
use base64::Engine;

#[derive(Default)]
struct Jenkins {
    url: String,
    auth: Option<String>,
    crew: String,
    jobs: Vec<Job>,
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Job {
    name: String,
    url: String,
    status: Status,
    last: String,
}

impl Jenkins {
    fn get(&self, path: &str) -> Result<Value, String> {
        if self.url.is_empty() {
            return Err("set the Jenkins URL in Settings → Plugins".into());
        }
        let mut r = ureq::get(&format!("{}/{}", self.url.trim_end_matches('/'), path.trim_start_matches('/'))).timeout(Duration::from_secs(20));
        if let Some(a) = &self.auth {
            r = r.set("Authorization", a);
        }
        r.call().map_err(|e| e.to_string())?.into_json().map_err(|e| e.to_string())
    }

    fn get_text(&self, path: &str) -> Result<String, String> {
        let mut r = ureq::get(&format!("{}/{}", self.url.trim_end_matches('/'), path.trim_start_matches('/'))).timeout(Duration::from_secs(20));
        if let Some(a) = &self.auth {
            r = r.set("Authorization", a);
        }
        r.call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())
    }

    fn post(&self, path: &str) -> Result<(), String> {
        let mut r = ureq::post(&format!("{}/{}", self.url.trim_end_matches('/'), path.trim_start_matches('/'))).timeout(Duration::from_secs(20));
        if let Some(a) = &self.auth {
            r = r.set("Authorization", a);
        }
        r.call().map(|_| ()).map_err(|e| e.to_string())
    }

    /// Reads the jobs; tells awak if one went from green to red.
    fn poll(&mut self, host: &Host) {
        let v = match self.get("api/json?tree=jobs[name,url,color,lastBuild[number,result,timestamp]]") {
            Ok(v) => v,
            Err(e) => {
                self.error = Some(e);
                host.refresh_sidebar();
                return;
            }
        };
        self.error = None;
        let jobs: Vec<Job> = v["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|j| {
                let color = j["color"].as_str().unwrap_or("");
                let status = if color.ends_with("_anime") {
                    Status::Running
                } else if color.starts_with("red") {
                    Status::Failed
                } else if color.starts_with("blue") {
                    Status::Ok
                } else if color.starts_with("yellow") {
                    Status::Waiting
                } else {
                    Status::None
                };
                let last = j["lastBuild"]["number"].as_u64().map(|n| format!("#{n} {}", j["lastBuild"]["result"].as_str().unwrap_or("building").to_lowercase())).unwrap_or_default();
                Job { name: j["name"].as_str().unwrap_or("").into(), url: j["url"].as_str().unwrap_or("").into(), status, last }
            })
            .collect();
        for j in &jobs {
            let was = self.jobs.iter().find(|o| o.name == j.name).map(|o| o.status);
            if was == Some(Status::Ok) && j.status == Status::Failed {
                host.notify(&format!("Jenkins: {} failed", j.name), &j.last, None);
            }
        }
        if jobs != self.jobs {
            self.jobs = jobs;
            host.refresh_sidebar();
            host.refresh_page("builds");
        }
    }

    fn log_tail(&self, job: &str, lines: usize) -> Result<String, String> {
        let text = self.get_text(&format!("job/{job}/lastBuild/consoleText"))?;
        let all: Vec<&str> = text.lines().collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }
}

impl Plugin for Jenkins {
    fn info(&self) -> Info {
        Info::new("jenkins", env!("CARGO_PKG_VERSION"), "Jenkins builds in awak")
            .page_with_icon("builds", "Jenkins builds", "🔧")
            .sidebar("Jenkins")
            .setting(Field::string("url", "Jenkins URL").help("e.g. https://ci.example.com"))
            .setting(Field::string("user", "User"))
            .setting(Field::secret("token", "API token").help("Jenkins → your name → Configure → API Token"))
            .setting(Field::string("crew", "Crew member for failed builds").help("A name from awak's crew, e.g. Haruka"))
            .tools()
    }

    fn settings_changed(&mut self, s: &HashMap<String, String>, host: &Host) {
        self.url = s.get("url").cloned().unwrap_or_default();
        self.crew = s.get("crew").cloned().unwrap_or_default();
        let (user, token) = (s.get("user").cloned().unwrap_or_default(), s.get("token").cloned().unwrap_or_default());
        self.auth = (!user.is_empty()).then(|| format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{token}"))));
        self.poll(host);
    }

    fn sidebar(&mut self, _host: &Host) -> Vec<Item> {
        if let Some(e) = &self.error {
            return vec![Item::new("error", "Jenkins not reachable").subtitle(e).status(Status::Failed)];
        }
        self.jobs.iter().map(|j| Item::new(&j.name, &j.name).subtitle(&j.last).status(j.status).url(&j.url)).collect()
    }

    fn page(&mut self, _page: &str, _host: &Host) -> View {
        let mut v = View::new("Jenkins builds");
        if let Some(e) = &self.error {
            return v.text(&format!("Jenkins is not reachable: {e}"));
        }
        let failed = self.jobs.iter().filter(|j| j.status == Status::Failed).count();
        v = v.text(&format!("{} jobs on {}, {failed} failing.", self.jobs.len(), self.url));
        let items = self
            .jobs
            .iter()
            .map(|j| {
                let mut it = Item::new(&j.name, &j.name).subtitle(&j.last).status(j.status).url(&j.url).action("build", "Build");
                if j.status == Status::Failed && !self.crew.is_empty() {
                    it.actions.push(Action::new("crew", &format!("Give to {}", self.crew)).primary());
                }
                it
            })
            .collect();
        v.items(items).buttons(vec![Action::new("poll", "Refresh now")])
    }

    fn action(&mut self, call: ActionCall, host: &Host) -> ActionResult {
        let job = call.item.clone().unwrap_or_default();
        match call.action.as_str() {
            "poll" => {
                self.poll(host);
                ActionResult::refresh()
            }
            "build" => match self.post(&format!("job/{job}/build")) {
                Ok(()) => ActionResult { toast: Some(format!("{job}: build started")), refresh: true, open: None },
                Err(e) => ActionResult::toast(&format!("{job}: {e}")),
            },
            "crew" => {
                let log = self.log_tail(&job, 60).unwrap_or_else(|e| format!("(log not read: {e})"));
                let url = self.jobs.iter().find(|j| j.name == job).map(|j| j.url.clone()).unwrap_or_default();
                let prompt = format!("The Jenkins job {job} is failing ({url}). Find out why and fix it.\n\nEnd of the last build's log:\n```\n{log}\n```");
                match host.add_job(&self.crew, &format!("Fix the failing {job} build"), &prompt) {
                    Ok(_) => ActionResult::toast(&format!("Given to {}", self.crew)),
                    Err(e) => ActionResult::toast(&e),
                }
            }
            _ => ActionResult::default(),
        }
    }

    fn tools(&self) -> Vec<Tool> {
        vec![
            Tool { name: "status".into(), description: "Jenkins jobs and their last build results".into(), input_schema: json!({"type": "object", "properties": {}}) },
            Tool {
                name: "build".into(),
                description: "Starts a build of a Jenkins job".into(),
                input_schema: json!({"type": "object", "properties": {"job": {"type": "string"}}, "required": ["job"]}),
            },
            Tool {
                name: "log".into(),
                description: "The end of a Jenkins job's last build log".into(),
                input_schema: json!({"type": "object", "properties": {"job": {"type": "string"}, "lines": {"type": "integer"}}, "required": ["job"]}),
            },
        ]
    }

    fn call_tool(&mut self, name: &str, args: &Value, host: &Host) -> Result<String, String> {
        let job = args["job"].as_str().unwrap_or("");
        match name {
            "status" => {
                self.poll(host);
                if let Some(e) = &self.error {
                    return Err(e.clone());
                }
                Ok(self.jobs.iter().map(|j| format!("{}: {:?} {}", j.name, j.status, j.last)).collect::<Vec<_>>().join("\n"))
            }
            "build" => self.post(&format!("job/{job}/build")).map(|_| format!("Build of {job} started")),
            "log" => self.log_tail(job, args["lines"].as_u64().unwrap_or(80) as usize),
            _ => Err(format!("no tool {name}")),
        }
    }

    fn tick_every(&self) -> Option<Duration> {
        Some(Duration::from_secs(60))
    }

    fn tick(&mut self, host: &Host) {
        self.poll(host);
    }
}

fn main() {
    awak_plugin::run(Jenkins::default());
}
