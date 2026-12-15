//! A worktree per job: a crew job whose folder is in a git repository runs
//! on its own branch (`awak/<job>-<title>`), in its own git worktree under
//! awak's data folder, so jobs working in parallel never step on each other
//! or on the user's own checkout. Only git here; crew.rs decides when.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};

/// A job's branch and worktree, kept on the job (jobs.json), so they
/// survive restarts.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Tree {
    /// The repository's main checkout (its top folder).
    pub repo: String,
    /// The worktree's folder.
    pub path: String,
    /// Where the worker runs: the worktree, or the same subfolder of it as
    /// the job's folder in the repository.
    pub cwd: String,
    pub branch: String,
    /// What the branch was made from ("origin/main", "main").
    pub base: String,
    /// Uncommitted files (untracked ones too), at the last check.
    #[serde(default)]
    pub dirty: u32,
    /// Commits on the branch that are not in its base.
    #[serde(default)]
    pub ahead: u32,
    /// Commits only this branch has (on no remote, not in the base): lost
    /// with the branch.
    #[serde(default)]
    pub unpushed: u32,
    /// The worktree is gone (cleaned up, removed by the user, or deleted
    /// by hand); the branch may still be there.
    #[serde(default)]
    pub removed: bool,
    /// Kept after its job ended, and why ("2 uncommitted changes").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

impl Tree {
    /// Nothing would be lost if the worktree went: no uncommitted changes,
    /// and every commit is merged or pushed.
    pub fn saved(&self) -> bool {
        self.dirty == 0 && self.unpushed == 0
    }

    /// Why it cannot go without losing work, in words; None: it can.
    pub fn unsaved(&self) -> Option<String> {
        let n = |k: u32, one: &str, many: &str| if k == 1 { format!("1 {one}") } else { format!("{k} {many}") };
        let mut parts = vec![];
        if self.dirty > 0 {
            parts.push(n(self.dirty, "uncommitted change", "uncommitted changes"));
        }
        if self.unpushed > 0 {
            parts.push(n(self.unpushed, "unpushed commit", "unpushed commits"));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// Creating worktrees one at a time: two jobs starting together on one
/// repository would otherwise fetch and write its refs at once.
static CREATING: Mutex<()> = Mutex::new(());

/// Runs git there; its output, or why it failed. Never asks for a password
/// (a fetch that would ask fails instead), and gives up after `secs`.
fn git_in(dir: &Path, args: &[&str], secs: u64) -> anyhow::Result<String> {
    let mut child = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GCM_INTERACTIVE", "never")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("git: {e}"))?;
    // Read both pipes while it runs, so a big output cannot block it.
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut s);
        s
    });
    let until = Instant::now() + Duration::from_secs(secs);
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("git {} took longer than {secs}s", args.first().unwrap_or(&""));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, stderr) = (reader.join().unwrap_or_default(), err_reader.join().unwrap_or_default());
    if !status.success() {
        bail!("git {}: {}", args.join(" "), stderr.trim());
    }
    Ok(stdout)
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    git_in(dir, args, 30)
}

fn count(dir: &Path, args: &[&str]) -> u32 {
    git(dir, args).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// The repository a folder is in: its top folder, if it has a commit to
/// branch from. None: not in a git repository (or a bare or empty one).
pub fn top_of(folder: &Path) -> Option<PathBuf> {
    let top = git(folder, &["rev-parse", "--show-toplevel"]).ok()?;
    let top = PathBuf::from(top.trim());
    git(&top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).ok()?;
    top.is_dir().then_some(top)
}

/// The remote branches come from: "origin" if there is one, else the first.
fn remote_of(top: &Path) -> Option<String> {
    let remotes = git(top, &["remote"]).ok()?;
    let list: Vec<&str> = remotes.lines().map(str::trim).filter(|r| !r.is_empty()).collect();
    list.iter().find(|r| **r == "origin").or(list.first()).map(|r| r.to_string())
}

fn has_ref(top: &Path, r: &str) -> bool {
    git(top, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).is_ok()
}

/// What a job's branch starts from: the default branch, fresh from the
/// remote (fetched first, best effort: offline it uses what it has). The
/// local copy when it has everything the remote has (and maybe more not
/// pushed yet), else the remote's. Without a remote: the branch checked out.
pub fn base_of(top: &Path) -> String {
    let current = git(top, &["branch", "--show-current"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let local = if current.is_empty() { "HEAD".to_string() } else { current.clone() };
    let Some(remote) = remote_of(top) else { return local };
    if let Err(e) = git_in(top, &["fetch", "--quiet", "--no-tags", &remote], 20) {
        tracing::info!("worktree: no fetch in {} ({e}); using what it has", top.display());
    }
    // The remote's default branch (its HEAD), else the one checked out here.
    let default = git(top, &["symbolic-ref", "--quiet", "--short", &format!("refs/remotes/{remote}/HEAD")])
        .ok()
        .and_then(|s| s.trim().strip_prefix(&format!("{remote}/")).map(str::to_string))
        .unwrap_or(current);
    let theirs = format!("{remote}/{default}");
    if default.is_empty() || !has_ref(top, &theirs) {
        return local;
    }
    let mine_has_theirs = has_ref(top, &format!("refs/heads/{default}")) && git(top, &["merge-base", "--is-ancestor", &theirs, &default]).is_ok();
    if mine_has_theirs { default } else { theirs }
}

/// "Fix the login page!" → "fix-the-login-page", at most `max` characters.
pub fn slug(title: &str, max: usize) -> String {
    let s: String = title.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    s.chars().take(max).collect::<String>().trim_end_matches('-').to_string()
}

/// A branch name and a folder no one has yet: with "-2", "-3"… after them
/// when taken (by another job's branch, a remote's, or a folder).
fn free_names(top: &Path, root: &Path, branch: &str, folder: &str) -> (String, PathBuf) {
    let taken = |b: &str, p: &Path| {
        p.exists() || has_ref(top, &format!("refs/heads/{b}")) || git(top, &["for-each-ref", "--count=1", "--format=%(refname)", &format!("refs/remotes/*/{b}")]).is_ok_and(|s| !s.trim().is_empty())
    };
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let (b, p) = (format!("{branch}{suffix}"), root.join(format!("{folder}{suffix}")));
        if !taken(&b, &p) {
            return (b, p);
        }
    }
    unreachable!()
}

/// Where a repository's job worktrees go: `root` (awak's data folder), or
/// beside the repository when that would put them inside it.
fn root_for(top: &Path, root: &Path) -> PathBuf {
    // As git names folders (links resolved), even before it exists.
    let root = match (std::fs::canonicalize(root), root.parent().and_then(|p| std::fs::canonicalize(p).ok()), root.file_name()) {
        (Ok(r), _, _) => r,
        (_, Some(p), Some(n)) => p.join(n),
        _ => root.to_path_buf(),
    };
    if root.starts_with(top) {
        return top.parent().unwrap_or(top).join(".awak-worktrees");
    }
    root
}

/// Makes a job's branch and worktree for work in `folder`: None when the
/// folder is not in a git repository (the job runs there as before).
pub fn create(root: &Path, folder: &Path, job: &str, title: &str) -> anyhow::Result<Option<Tree>> {
    let folder = std::fs::canonicalize(folder).map_err(|e| anyhow!("{}: {e}", folder.display()))?;
    let Some(top) = top_of(&folder) else { return Ok(None) };
    let _one = CREATING.lock().unwrap_or_else(|e| e.into_inner());
    let base = base_of(&top);
    let short: String = job.chars().take(6).collect();
    let words = slug(title, 40);
    let branch = if words.is_empty() { format!("awak/{short}") } else { format!("awak/{short}-{words}") };
    let repo_name = top.file_name().map(|n| slug(&n.to_string_lossy(), 30)).filter(|n| !n.is_empty()).unwrap_or_else(|| "repo".into());
    let root = root_for(&top, root);
    std::fs::create_dir_all(&root)?;
    let (branch, path) = free_names(&top, &root, &branch, &format!("{repo_name}-{short}"));
    let p = path.display().to_string();
    // --no-track: the branch is the job's own, pushed under its own name.
    git(&top, &["worktree", "add", "--quiet", "--no-track", "-b", &branch, &p, &base])?;
    let sub = folder.strip_prefix(&top).ok().filter(|s| !s.as_os_str().is_empty()).map(Path::to_path_buf);
    let cwd = match &sub {
        Some(s) if path.join(s).is_dir() => path.join(s),
        _ => path.clone(),
    };
    copy_env_files(&top, &path, sub.as_deref());
    Ok(Some(Tree {
        repo: top.display().to_string(),
        path: p,
        cwd: cwd.display().to_string(),
        branch,
        base,
        ..Tree::default()
    }))
}

/// `.env` and `.env.local` (in the repository's top folder and the job's
/// subfolder) are never in git but often needed to build or test. Copied
/// only when git ignores them there, so they cannot be committed from the
/// worktree either; never a link.
fn copy_env_files(top: &Path, path: &Path, sub: Option<&Path>) {
    let dirs: Vec<PathBuf> = std::iter::once(PathBuf::new()).chain(sub.map(Path::to_path_buf)).collect();
    for d in dirs {
        for name in [".env", ".env.local"] {
            let rel = d.join(name);
            let (from, to) = (top.join(&rel), path.join(&rel));
            let plain = std::fs::symlink_metadata(&from).is_ok_and(|m| m.file_type().is_file());
            let ignored = git(top, &["check-ignore", "--quiet", "--no-index", &rel.display().to_string()]).is_ok();
            let untracked = git(top, &["ls-files", "--error-unmatch", &rel.display().to_string()]).is_err();
            if plain && ignored && untracked && !to.exists() && to.parent().is_some_and(Path::is_dir) {
                let _ = std::fs::copy(&from, &to);
            }
        }
    }
}

/// Brings a job's worktree back where it was (same folder, so its chat's
/// conversation goes on): from its branch, or the remote's copy of it, or
/// (the branch merged and deleted) anew from its base.
pub fn restore(t: &mut Tree) -> anyhow::Result<()> {
    if Path::new(&t.path).is_dir() && !t.removed {
        return Ok(());
    }
    let top = PathBuf::from(&t.repo);
    let _one = CREATING.lock().unwrap_or_else(|e| e.into_inner());
    // A folder left behind by hand-deleting: git forgets it first.
    let _ = git(&top, &["worktree", "prune"]);
    if Path::new(&t.path).exists() {
        bail!("{} is in the way", t.path);
    }
    let remote = remote_of(&top).map(|r| format!("{r}/{}", t.branch));
    if has_ref(&top, &format!("refs/heads/{}", t.branch)) {
        git(&top, &["worktree", "add", "--quiet", &t.path, &t.branch])?;
    } else if let Some(r) = remote.filter(|r| has_ref(&top, r)) {
        git(&top, &["worktree", "add", "--quiet", "--no-track", "-b", &t.branch, &t.path, &r])?;
    } else {
        git(&top, &["worktree", "add", "--quiet", "--no-track", "-b", &t.branch, &t.path, &t.base])?;
    }
    if let Some(p) = Path::new(&t.cwd).parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::create_dir_all(&t.cwd);
    t.removed = false;
    t.kept = None;
    Ok(())
}

/// Looks again: uncommitted files, commits ahead of the base, commits no
/// remote has. A worktree deleted by hand counts as removed. True when
/// something changed.
pub fn check(t: &mut Tree) -> bool {
    let before = t.clone();
    if t.removed {
        return false;
    }
    let path = PathBuf::from(&t.path);
    if !path.is_dir() {
        t.removed = true;
        t.dirty = 0;
        return *t != before;
    }
    // Plain `git status` would take the index lock the agent may need.
    t.dirty = git(&path, &["status", "--porcelain", "--untracked-files=normal"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u32).unwrap_or(0);
    t.ahead = count(&path, &["rev-list", "--count", &format!("{}..HEAD", t.base)]);
    t.unpushed = count(&path, &["rev-list", "--count", "HEAD", "--not", &t.base, "--remotes"]);
    *t != before
}

/// Removes a job's worktree. Never over uncommitted changes unless
/// `force`; the branch stays when it has commits the base lacks (pushed
/// or not), so no commit is lost either way.
pub fn remove(t: &mut Tree, force: bool) -> anyhow::Result<()> {
    check(t);
    if t.removed {
        let _ = git(Path::new(&t.repo), &["worktree", "prune"]);
        return Ok(());
    }
    if t.dirty > 0 && !force {
        bail!("{} has uncommitted changes", t.path);
    }
    let top = PathBuf::from(&t.repo);
    let mut args = vec!["worktree", "remove"];
    if force {
        // Twice: also when git has it locked.
        args.extend(["--force", "--force"]);
    }
    args.push(&t.path);
    git(&top, &args)?;
    // Nothing of its own (merged, or never used): the branch goes too.
    if count(&top, &["rev-list", "--count", &t.branch, "--not", &t.base]) == 0 {
        let _ = git(&top, &["branch", "-D", &t.branch]);
    }
    t.removed = true;
    t.kept = None;
    t.dirty = 0;
    Ok(())
}

/// Forgets worktrees whose folders are gone (`git worktree prune`).
pub fn prune(repo: &Path) {
    let _ = git(repo, &["worktree", "prune"]);
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Runs git in a test fixture, as a fixed author, and fails loudly.
    pub fn sh(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repository with one commit on main, cloned from a bare "remote"
    /// (origin), in a fresh folder: (the clone, the remote).
    pub fn fixture(dir: &Path) -> (PathBuf, PathBuf) {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let (seed, remote, repo) = (dir.join("seed"), dir.join("remote.git"), dir.join("shop"));
        std::fs::create_dir_all(&seed).unwrap();
        sh(&seed, &["init", "-q"]);
        std::fs::write(seed.join("README.md"), "# shop\n").unwrap();
        std::fs::write(seed.join(".gitignore"), ".env\n").unwrap();
        std::fs::create_dir_all(seed.join("api")).unwrap();
        std::fs::write(seed.join("api/main.rs"), "fn main() {}\n").unwrap();
        sh(&seed, &["add", "."]);
        sh(&seed, &["commit", "-qm", "first"]);
        sh(&dir, &["clone", "-q", "--bare", seed.to_str().unwrap(), remote.to_str().unwrap()]);
        sh(&dir, &["clone", "-q", remote.to_str().unwrap(), repo.to_str().unwrap()]);
        (repo, remote)
    }

    fn commit(dir: &Path, file: &str, msg: &str) {
        std::fs::write(dir.join(file), msg).unwrap();
        sh(dir, &["add", file]);
        sh(dir, &["commit", "-qm", msg]);
    }

    #[test]
    fn a_branch_and_worktree_per_job() {
        let dir = crate::test_dir().join(format!("awak-wt-basic-{}", std::process::id()));
        let (repo, remote) = fixture(&dir);
        let root = dir.join("data/worktrees");
        std::fs::write(repo.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::write(repo.join("notes.txt"), "mine, not the job's\n").unwrap();
        // The remote moved on since the clone: the branch starts from it.
        let other = dir.join("other");
        sh(&dir, &["clone", "-q", remote.to_str().unwrap(), other.to_str().unwrap()]);
        commit(&other, "CHANGELOG.md", "newer on the remote");
        sh(&other, &["push", "-q", "origin", "main"]);

        let t = create(&root, &repo.join("api"), "ab12cd34", "Fix the login page!").unwrap().unwrap();
        assert_eq!(t.branch, "awak/ab12cd-fix-the-login-page");
        assert_eq!(t.base, "origin/main", "the local main is behind: the fresh remote one");
        assert_eq!(t.repo, repo.display().to_string());
        assert!(t.path.starts_with(&root.canonicalize().unwrap().display().to_string()) && t.path.ends_with("shop-ab12cd"), "{}", t.path);
        assert_eq!(t.cwd, format!("{}/api", t.path), "the same subfolder as the job's");
        assert!(Path::new(&t.path).join("CHANGELOG.md").exists(), "made from the fetched remote branch");
        assert_eq!(sh(Path::new(&t.path), &["branch", "--show-current"]), t.branch);
        assert_eq!(sh(&repo, &["branch", "--show-current"]), "main", "the main checkout stays where it was");
        assert!(Path::new(&t.path).join(".env").exists(), "ignored .env copied");
        assert!(!Path::new(&t.path).join("notes.txt").exists(), "other untracked files are not");
        assert!(sh(&repo, &["worktree", "list"]).contains(&t.path));

        // Another job with the same title on the same repository: its own.
        let t2 = create(&root, &repo, "ab12cd99", "Fix the login page!").unwrap().unwrap();
        assert_eq!((t2.branch.as_str(), t2.path.ends_with("shop-ab12cd-2")), ("awak/ab12cd-fix-the-login-page-2", true), "a suffix, not a clash");
        assert_eq!(t2.cwd, t2.path);
        // Not a git repository: nothing made.
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        assert!(create(&root, &dir.join("plain"), "ffff0000", "x").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_and_cleanup() {
        let dir = crate::test_dir().join(format!("awak-wt-clean-{}", std::process::id()));
        let (repo, _remote) = fixture(&dir);
        let root = dir.join("data/worktrees");
        // No remote fetch needed: local main has everything origin has.
        let mut t = create(&root, &repo, "c0ffee00", "Add a cart").unwrap().unwrap();
        assert_eq!(t.base, "main");
        let p = PathBuf::from(&t.path);
        assert!(!check(&mut t) || t.saved(), "untouched: nothing to lose");
        assert!(t.saved());

        // Dirty: kept.
        std::fs::write(p.join("cart.rs"), "struct Cart;\n").unwrap();
        check(&mut t);
        assert_eq!((t.dirty, t.ahead, t.unpushed), (1, 0, 0));
        assert_eq!(t.unsaved().as_deref(), Some("1 uncommitted change"));
        assert!(remove(&mut t, false).is_err(), "never over uncommitted changes");
        assert!(p.exists());
        // Committed, not pushed: still kept.
        sh(&p, &["add", "cart.rs"]);
        sh(&p, &["commit", "-qm", "cart"]);
        check(&mut t);
        assert_eq!((t.dirty, t.ahead, t.unpushed), (0, 1, 1));
        assert_eq!(t.unsaved().as_deref(), Some("1 unpushed commit"));
        // Pushed: nothing to lose; removed, and the branch (with its own
        // commit) stays.
        sh(&p, &["push", "-q", "origin", &t.branch]);
        check(&mut t);
        assert_eq!((t.dirty, t.ahead, t.unpushed), (0, 1, 0));
        assert!(t.saved());
        remove(&mut t, false).unwrap();
        assert!(t.removed && !p.exists());
        assert!(has_ref(&repo, &format!("refs/heads/{}", t.branch)), "a branch with work stays");
        // Back for more feedback: restored from its branch, same folder.
        restore(&mut t).unwrap();
        assert!(!t.removed && p.join("cart.rs").exists());
        assert_eq!(sh(&p, &["branch", "--show-current"]), t.branch);

        // Merged into main and clean: removed, and the branch with it.
        let mut m = create(&root, &repo, "beef0001", "Docs").unwrap().unwrap();
        let mp = PathBuf::from(&m.path);
        commit(&mp, "DOCS.md", "docs");
        check(&mut m);
        assert_eq!(m.unpushed, 1);
        sh(&repo, &["merge", "-q", "--ff-only", &m.branch]);
        check(&mut m);
        assert!(m.saved(), "merged into its base: {m:?}");
        remove(&mut m, false).unwrap();
        assert!(!has_ref(&repo, &format!("refs/heads/{}", m.branch)), "a merged branch goes with it");

        // Dirty, removed on purpose (the second confirmation): forced.
        let mut d = create(&root, &repo, "dead0001", "Scratch").unwrap().unwrap();
        std::fs::write(PathBuf::from(&d.path).join("tmp.txt"), "x").unwrap();
        remove(&mut d, true).unwrap();
        assert!(d.removed && !Path::new(&d.path).exists());

        // Deleted by hand: seen as removed; prune forgets it.
        let mut h = create(&root, &repo, "abcd0001", "Gone").unwrap().unwrap();
        std::fs::remove_dir_all(&h.path).unwrap();
        assert!(check(&mut h) && h.removed);
        assert!(sh(&repo, &["worktree", "list", "--porcelain"]).contains(&h.path), "git still lists it");
        prune(&repo);
        assert!(!sh(&repo, &["worktree", "list", "--porcelain"]).contains(&h.path), "pruned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No remote (offline or none at all): from the branch checked out; a
    /// fetch that fails is no failure.
    #[test]
    fn without_a_remote() {
        let dir = crate::test_dir().join(format!("awak-wt-local-{}", std::process::id()));
        let (repo, remote) = fixture(&dir);
        let root = dir.join("data/worktrees");
        std::fs::remove_dir_all(&remote).unwrap();
        sh(&repo, &["checkout", "-qb", "feature"]);
        commit(&repo, "f.txt", "feature work");
        let t = create(&root, &repo, "1234abcd", "Offline").unwrap().unwrap();
        assert_eq!(t.base, "main", "the remote's default branch, as last fetched");
        sh(&repo, &["remote", "remove", "origin"]);
        let t = create(&root, &repo, "5678abcd", "No remote").unwrap().unwrap();
        assert_eq!(t.base, "feature", "no remote: the branch checked out");
        assert!(Path::new(&t.path).join("f.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worktrees_never_inside_the_repository() {
        let dir = crate::test_dir().join(format!("awak-wt-inside-{}", std::process::id()));
        let (repo, _) = fixture(&dir);
        let t = create(&repo.join("data"), &repo, "aaaa1111", "x").unwrap().unwrap();
        assert!(t.path.starts_with(&dir.canonicalize().unwrap().join(".awak-worktrees").display().to_string()), "{}", t.path);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
