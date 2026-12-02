// Where an installed server came from, and what that place offers now.
//
// Every server installed from a repository link keeps a `Source` in its
// package document — the repository, what it follows (the default branch,
// a branch, a tag, or one pinned commit), the folder, the commit installed,
// and how that commit was run. An update re-reads the same place: a branch
// is asked for its head (`git ls-remote`, no clone), a tag for the newest
// tag of the same family, a pinned commit for nothing. The answer is the
// remote's own, never a guess.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use talaria_apps::git::GitAuth;
use talaria_apps::lifecycle::{Credentials, auth_for};
use talaria_apps::source::{
    GitSource, Scheme, is_commit, local_sources_allowed, parse_source, ref_ok,
};

use crate::build::is_sha;
use crate::link::{RepoLink, parse_link, path_ok};

/// The answers `How::as_str` gives — what a stored source may say.
const HOWS: &[&str] = &["server.json", "npm", "pypi", "dockerfile", "node", "python"];

/// The `source` member of a package document.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Source {
    /// The repository's URL as git reads it (`GitSource::url`).
    pub url: String,
    /// What the server follows: a branch, a tag or a commit; None = the
    /// default branch.
    #[serde(rename = "ref", default)]
    pub git_ref: Option<String>,
    /// The folder the server lives in ("" = the repository root).
    #[serde(default)]
    pub path: String,
    /// The commit installed, 40 hex.
    pub sha: String,
    /// How that commit ran (`How::as_str`).
    pub how: String,
}

/// What a source's ref is. `Source::ref_kind` can only read the name — a
/// version-shaped ref reads as a tag, anything else but a commit id as a
/// branch; `newest` asks the remote which it really is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Default,
    Branch,
    Tag,
    Commit,
}

/// What a source's ref offers now, when it is not what was installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Newest {
    pub sha: String,
    /// The ref to install it by: the same branch, the newer tag, or None
    /// for the default branch.
    pub git_ref: Option<String>,
    /// How to show it: `main@def5678`, `v1.3.0`.
    pub label: String,
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

impl Source {
    /// Read and check a stored or posted `source` member: everything that
    /// reaches git, a path join or a label is checked here.
    pub fn from_value(v: &Value) -> Result<Source, String> {
        let s: Source = serde_json::from_value(v.clone())
            .map_err(|e| format!("Invalid input: package.source: {e}"))?;
        let link = parse_link(&s.url, s.git_ref.as_deref())
            .map_err(|e| format!("Invalid input: package.source.url: {e}"))?;
        if link.src.url != s.url || !link.path.is_empty() {
            return Err(
                "Invalid input: package.source.url must be the repository's own URL".into(),
            );
        }
        if !path_ok(&s.path) {
            return Err(
                "Invalid input: package.source.path must be a plain folder in the repository"
                    .into(),
            );
        }
        if !is_sha(&s.sha) {
            return Err("Invalid input: package.source.sha must be a full commit id".into());
        }
        if !HOWS.contains(&s.how.as_str()) {
            return Err(format!(
                "Invalid input: package.source.how must be one of {}",
                HOWS.join(", ")
            ));
        }
        Ok(s)
    }

    fn git_source(&self) -> Option<GitSource> {
        parse_source(&self.url, local_sources_allowed()).ok()
    }

    /// The link to read this source again — the repository, or its folder
    /// (`…/tree/<ref>/<folder>`). A ref with a `/` in it cannot ride in a
    /// folder link unambiguously, so the link then says HEAD: pass the ref
    /// beside it (`resolve(link, git_ref)`), or use `repo_link`.
    pub fn link(&self) -> String {
        if self.path.is_empty() {
            return self.url.clone();
        }
        let r = self
            .git_ref
            .as_deref()
            .filter(|r| !r.contains('/'))
            .unwrap_or("HEAD");
        match self.git_source() {
            Some(s) if s.host == "github.com" => format!("{}/tree/{r}/{}", self.url, self.path),
            _ => format!("{}/-/tree/{r}/{}", self.url, self.path),
        }
    }

    /// The `RepoLink` to resolve this source again, following `git_ref`
    /// instead when one is given ("HEAD" = the default branch).
    pub fn repo_link(&self, git_ref: Option<&str>) -> Result<RepoLink, String> {
        let src = parse_source(&self.url, local_sources_allowed())?;
        let git_ref = match git_ref.map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => Some(r.to_string()),
            None => self.git_ref.clone(),
        };
        if let Some(r) = &git_ref {
            ref_ok(r)?;
        }
        if !path_ok(&self.path) {
            return Err(format!(
                "the folder \"{}\" is not a plain path inside the repository",
                self.path
            ));
        }
        Ok(RepoLink {
            src,
            git_ref: git_ref.filter(|r| r != "HEAD"),
            path: self.path.clone(),
        })
    }

    /// `owner/repo`, or `owner/repo/src/x` for a folder.
    pub fn repo_label(&self) -> String {
        let repo = self
            .git_source()
            .map(|s| s.repo)
            .unwrap_or_else(|| self.url.clone());
        if self.path.is_empty() {
            repo
        } else {
            format!("{repo}/{}", self.path)
        }
    }

    /// What is installed: `main@abc1234` for a branch, the tag for a tag,
    /// `abc1234` for the default branch or a pinned commit.
    pub fn current_label(&self) -> String {
        match self.ref_kind() {
            RefKind::Default | RefKind::Commit => short(&self.sha).to_string(),
            RefKind::Tag => self.git_ref.clone().unwrap_or_default(),
            RefKind::Branch => format!(
                "{}@{}",
                self.git_ref.as_deref().unwrap_or_default(),
                short(&self.sha)
            ),
        }
    }

    /// What updates follow, in words.
    pub fn tracks(&self) -> String {
        let repo = self.repo_label();
        match self.ref_kind() {
            RefKind::Default => format!("the default branch of {repo}"),
            RefKind::Commit => format!("commit {} (pinned)", short(&self.sha)),
            RefKind::Tag => format!("tags of {repo}"),
            RefKind::Branch => format!("{} of {repo}", self.git_ref.as_deref().unwrap_or_default()),
        }
    }

    /// The kind the ref's name suggests (see `RefKind`).
    pub fn ref_kind(&self) -> RefKind {
        match self.git_ref.as_deref() {
            None | Some("HEAD") => RefKind::Default,
            Some(r) if is_commit(r) => RefKind::Commit,
            Some(r) if tag_shaped(r) => RefKind::Tag,
            Some(_) => RefKind::Branch,
        }
    }

    /// The host's page comparing what is installed with `to_sha`, where the
    /// host has one at a known address (GitHub, GitLab).
    pub fn compare_url(&self, to_sha: &str) -> Option<String> {
        if !to_sha.bytes().all(|b| b.is_ascii_hexdigit()) || to_sha.is_empty() {
            return None;
        }
        let src = self.git_source()?;
        match src.host.as_str() {
            "github.com" => Some(format!(
                "https://github.com/{}/compare/{}...{to_sha}",
                src.repo, self.sha
            )),
            "gitlab.com" => Some(format!(
                "https://gitlab.com/{}/-/compare/{}...{to_sha}",
                src.repo, self.sha
            )),
            _ => None,
        }
    }
}

// ── the host a link names ────────────────────────────────────────────────────

/// Why a fetch of `host` is refused, or None. A link is admin-pasted — and,
/// through a shared deep link, admin-opened — so a host that resolves into
/// this deployment's own network is read only through a git host the
/// operator registered there (a login was found for it), never on a link's
/// word. Local sources (a dev stack's file:// or loopback http) are the
/// operator's own opt-in. A host that does not resolve at all is left to
/// git, whose own error says so.
pub(crate) fn host_refusal(
    https: bool,
    credentialed: bool,
    host: &str,
    blocked: Option<&str>,
) -> Option<String> {
    if !https || credentialed {
        return None;
    }
    let why = blocked?;
    if why.starts_with("could not resolve") {
        return None;
    }
    Some(format!(
        "{host} is not on the public internet ({why}); a repository on a private network is read only through a git host registered under Admin → Git hosts"
    ))
}

/// `host_refusal` for one fetch about to run.
pub(crate) async fn guard_host(src: &GitSource, auth: &GitAuth) -> Result<(), String> {
    let https = src.scheme == Scheme::Https;
    let credentialed = matches!(auth, GitAuth::Login { .. });
    if !https || credentialed {
        return Ok(());
    }
    let blocked = talaria_safe_fetch::assert_fetchable_url(&src.url)
        .await
        .err()
        .map(|e| e.0);
    match host_refusal(https, credentialed, &src.host, blocked.as_deref()) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

// ── what the remote offers now ───────────────────────────────────────────────

fn with_note(err: String, note: &Option<String>) -> String {
    match note {
        Some(n) => format!("{err} — {n}"),
        None => err,
    }
}

/// What `src`'s ref points at now, when that is not what was installed.
/// Ok(None): up to date, or pinned to a commit.
pub async fn newest(creds: &impl Credentials, src: &Source) -> Result<Option<Newest>, String> {
    if src.ref_kind() == RefKind::Commit {
        return Ok(None);
    }
    let git = parse_source(&src.url, local_sources_allowed())?;
    let (auth, note) = auth_for(creds, &git, None).await?;
    guard_host(&git, &auth).await?;
    let patterns: Vec<String> = match src.git_ref.as_deref().filter(|r| *r != "HEAD") {
        None => vec!["HEAD".into()],
        Some(r) => vec![format!("refs/heads/{r}"), "refs/tags/*".into()],
    };
    let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
    let out = crate::git::ls_remote(&git, &patterns, &auth)
        .await
        .map_err(|e| with_note(e, &note))?;
    pick_newest(&out, src).map_err(|e| with_note(e, &note))
}

/// `newest`'s reading of `git ls-remote --symref` output (pure).
pub(crate) fn pick_newest(ls_remote: &str, src: &Source) -> Result<Option<Newest>, String> {
    let mut refs: Vec<(&str, &str)> = Vec::new();
    let mut head_target: Option<&str> = None;
    for line in ls_remote.lines() {
        let Some((left, name)) = line.split_once('\t') else {
            continue;
        };
        if let Some(target) = left.strip_prefix("ref: ") {
            if name == "HEAD" {
                head_target = Some(target.trim());
            }
            continue;
        }
        refs.push((left.trim(), name.trim()));
    }
    let find = |name: &str| {
        refs.iter()
            .find(|(_, r)| *r == name)
            .map(|(sha, _)| sha.to_string())
    };
    let repo = src.repo_label();
    match src.git_ref.as_deref().filter(|r| *r != "HEAD") {
        None => {
            let head = find("HEAD").ok_or_else(|| format!("{repo} has no default branch"))?;
            if head == src.sha {
                return Ok(None);
            }
            let label = match head_target.and_then(|t| t.strip_prefix("refs/heads/")) {
                Some(branch) => format!("{branch}@{}", short(&head)),
                None => short(&head).to_string(),
            };
            Ok(Some(Newest {
                sha: head,
                git_ref: None,
                label,
            }))
        }
        Some(r) => {
            if let Some(sha) = find(&format!("refs/heads/{r}")) {
                if sha == src.sha {
                    return Ok(None);
                }
                let label = format!("{r}@{}", short(&sha));
                return Ok(Some(Newest {
                    sha,
                    git_ref: Some(r.to_string()),
                    label,
                }));
            }
            // A tag: each one's commit, peeled through an annotated tag.
            let mut tags: Vec<(String, String)> = Vec::new();
            for (sha, name) in &refs {
                let Some(tag) = name.strip_prefix("refs/tags/") else {
                    continue;
                };
                if let Some(peeled) = tag.strip_suffix("^{}") {
                    match tags.iter_mut().find(|(n, _)| n == peeled) {
                        Some(t) => t.1 = sha.to_string(),
                        None => tags.push((peeled.to_string(), sha.to_string())),
                    }
                } else if !tags.iter().any(|(n, _)| n == tag) {
                    tags.push((tag.to_string(), sha.to_string()));
                }
            }
            let Some(current) = tags.iter().find(|(n, _)| n == r).map(|(_, s)| s.clone()) else {
                return Err(format!("{repo} no longer has a branch or tag named {r}"));
            };
            let names: Vec<&str> = tags.iter().map(|(n, _)| n.as_str()).collect();
            if let Some(next) = newest_tag(r, names)
                && let Some(sha) = tags
                    .iter()
                    .find(|(n, _)| *n == next)
                    .map(|(_, s)| s.clone())
            {
                return Ok(Some(Newest {
                    sha,
                    git_ref: Some(next.clone()),
                    label: next,
                }));
            }
            // No newer tag; the same tag moved to another commit is new too.
            if current == src.sha {
                Ok(None)
            } else {
                let label = format!("{r}@{}", short(&current));
                Ok(Some(Newest {
                    sha: current,
                    git_ref: Some(r.to_string()),
                    label,
                }))
            }
        }
    }
}

// ── versions ─────────────────────────────────────────────────────────────────

/// A tag split at its version: `v1.2.0` → ("v", "1.2.0"),
/// `server-memory@1.4.0` → ("server-memory@", "1.4.0"), `2025.7.1` →
/// ("", "2025.7.1"). The version starts at the first digit that begins the
/// string or follows a separator (or a lone `v`): `mcp2-server@1.0` is
/// ("mcp2-server@", "1.0").
pub(crate) fn split_version(tag: &str) -> Option<(&str, &str)> {
    let bytes = tag.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if !b.is_ascii_digit() {
            continue;
        }
        let starts = i == 0
            || matches!(bytes[i - 1], b'@' | b'-' | b'_' | b'/' | b'.')
            || (matches!(bytes[i - 1], b'v' | b'V')
                && (i == 1 || !bytes[i - 2].is_ascii_alphanumeric()));
        if starts {
            return Some((&tag[..i], &tag[i..]));
        }
    }
    None
}

/// Does a ref's name look like a release tag (`v1.2.0`, `2025.7.1`,
/// `pkg@1.2.0`)? A hint only (`RefKind`): `release-1.2` reads as a branch.
fn tag_shaped(r: &str) -> bool {
    split_version(r).is_some_and(|(prefix, version)| {
        (prefix.is_empty() || prefix == "v" || prefix == "V" || prefix.ends_with('@'))
            && parse_version(version).is_some()
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Chunk {
    Num(u64),
    Word(String),
}

#[derive(Debug)]
struct Version {
    release: Vec<u64>,
    /// 0 dev, 1 pre-release, 2 release, 3 post-release.
    rank: u8,
    tail: Vec<Chunk>,
}

fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim();
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let s = s.split('+').next().unwrap_or(s);
    if s.contains('!') {
        // A PEP 440 epoch: rare, and not comparable by these rules.
        return None;
    }
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let release_s = s[..end].trim_end_matches('.');
    if release_s.is_empty() || !release_s.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let release = release_s
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    let rest = s[end..]
        .trim_start_matches(['-', '.', '_'])
        .to_ascii_lowercase();
    let rank = if rest.is_empty() {
        2
    } else if rest.starts_with("post") {
        3
    } else if rest.starts_with("dev") {
        0
    } else {
        1
    };
    let mut tail = Vec::new();
    let mut word = String::new();
    let mut num = String::new();
    let flush = |word: &mut String, num: &mut String, tail: &mut Vec<Chunk>| {
        if !num.is_empty() {
            tail.push(Chunk::Num(num.parse().unwrap_or(u64::MAX)));
            num.clear();
        }
        if !word.is_empty() {
            tail.push(Chunk::Word(std::mem::take(word)));
        }
    };
    for c in rest.chars() {
        if c.is_ascii_digit() {
            if !word.is_empty() {
                flush(&mut word, &mut num, &mut tail);
            }
            num.push(c);
        } else if c.is_ascii_alphabetic() {
            if !num.is_empty() {
                flush(&mut word, &mut num, &mut tail);
            }
            word.push(c);
        } else {
            flush(&mut word, &mut num, &mut tail);
        }
    }
    flush(&mut word, &mut num, &mut tail);
    Some(Version {
        release,
        rank,
        tail,
    })
}

fn cmp_tail(a: &[Chunk], b: &[Chunk]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let o = match (x, y) {
            (Chunk::Num(m), Chunk::Num(n)) => m.cmp(n),
            (Chunk::Word(m), Chunk::Word(n)) => m.cmp(n),
            // semver: numeric identifiers sort below alphanumeric ones
            (Chunk::Num(_), Chunk::Word(_)) => Ordering::Less,
            (Chunk::Word(_), Chunk::Num(_)) => Ordering::Greater,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

/// Order two versions as package registries and release tags spell them —
/// semver and PEP 440 alike: numeric release parts compared as numbers
/// (`1.2.10` > `1.2.9`, `2.0` = `2.0.0`), dev releases below pre-releases
/// (`rc1`, `beta.2`, `a1`) below the release below post-releases. A leading
/// `v` and build metadata (`+…`) are ignored. None when either is not a
/// version.
pub fn version_cmp(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (parse_version(a)?, parse_version(b)?);
    let len = a.release.len().max(b.release.len());
    for i in 0..len {
        let (x, y) = (
            a.release.get(i).copied().unwrap_or(0),
            b.release.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return Some(x.cmp(&y));
        }
    }
    Some(a.rank.cmp(&b.rank).then_with(|| cmp_tail(&a.tail, &b.tail)))
}

/// Is `candidate` a newer version than `current` (see `version_cmp`)?
/// False whenever either is not a version.
pub fn version_newer(candidate: &str, current: &str) -> bool {
    version_cmp(candidate, current) == Some(Ordering::Greater)
}

fn is_prerelease(version: &str) -> bool {
    parse_version(version).is_some_and(|v| v.rank < 2)
}

/// The newest tag among `names` that is newer than `current` and of its
/// family (the same prefix: `v1.2.0` → `v…`, `server@1.2` → `server@…`).
/// Pre-releases are offered only to a pre-release.
pub(crate) fn newest_tag<'a>(
    current: &str,
    names: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let (prefix, version) = split_version(current)?;
    parse_version(version)?;
    let pre_ok = is_prerelease(version);
    names
        .into_iter()
        .filter_map(|n| {
            let (p, v) = split_version(n)?;
            (p.eq_ignore_ascii_case(prefix) && v != version).then_some((n, v))
        })
        .filter(|(_, v)| pre_ok || !is_prerelease(v))
        .filter(|(_, v)| version_newer(v, version))
        .max_by(|a, b| version_cmp(a.1, b.1).unwrap_or(Ordering::Equal))
        .map(|(n, _)| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const NEW: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn src(git_ref: Option<&str>, path: &str) -> Source {
        Source {
            url: "https://github.com/o/r".into(),
            git_ref: git_ref.map(str::to_string),
            path: path.into(),
            sha: SHA.into(),
            how: "dockerfile".into(),
        }
    }

    #[test]
    fn a_source_round_trips_and_refuses_what_it_cannot_reread() {
        let v = json!({"url": "https://github.com/o/r", "ref": "main", "path": "src/x", "sha": SHA, "how": "node"});
        let s = Source::from_value(&v).unwrap();
        assert_eq!(serde_json::to_value(&s).unwrap(), v);
        let no_ref = json!({"url": "https://github.com/o/r", "sha": SHA, "how": "npm"});
        let s = Source::from_value(&no_ref).unwrap();
        assert_eq!((s.git_ref, s.path.as_str()), (None, ""));
        for (key, bad) in [
            ("url", json!("https://github.com/o/r/tree/main/x")),
            ("url", json!("http://github.com/o/r")),
            ("url", json!("https://u:p@github.com/o/r")),
            ("ref", json!("--upload-pack=x")),
            ("path", json!("../etc")),
            ("sha", json!("main")),
            ("how", json!("shell")),
        ] {
            let mut doc = v.clone();
            doc[key] = bad.clone();
            assert!(Source::from_value(&doc).is_err(), "{key}={bad}");
        }
    }

    #[test]
    fn a_source_says_what_is_installed_and_what_it_follows() {
        let main = src(Some("main"), "src/x");
        assert_eq!(main.ref_kind(), RefKind::Branch);
        assert_eq!(main.current_label(), "main@0123456");
        assert_eq!(main.tracks(), "main of o/r/src/x");
        assert_eq!(main.repo_label(), "o/r/src/x");
        assert_eq!(main.link(), "https://github.com/o/r/tree/main/src/x");
        let tag = src(Some("v1.2.0"), "");
        assert_eq!(tag.ref_kind(), RefKind::Tag);
        assert_eq!(tag.current_label(), "v1.2.0");
        assert_eq!(tag.tracks(), "tags of o/r");
        assert_eq!(tag.link(), "https://github.com/o/r");
        let default = src(None, "");
        assert_eq!(default.ref_kind(), RefKind::Default);
        assert_eq!(default.current_label(), "0123456");
        assert_eq!(default.tracks(), "the default branch of o/r");
        let pinned = src(Some(SHA), "");
        assert_eq!(pinned.ref_kind(), RefKind::Commit);
        assert_eq!(pinned.tracks(), "commit 0123456 (pinned)");
        assert_eq!(src(Some("release-1.2"), "").ref_kind(), RefKind::Branch);
        assert_eq!(src(Some("server@1.4.0"), "").ref_kind(), RefKind::Tag);
        // A ref with a slash never rides in the folder link.
        let feature = src(Some("feature/x"), "pkg");
        assert_eq!(feature.link(), "https://github.com/o/r/tree/HEAD/pkg");
        let l = feature.repo_link(None).unwrap();
        assert_eq!(
            (l.git_ref.as_deref(), l.path.as_str()),
            (Some("feature/x"), "pkg")
        );
        // A ref given wins; HEAD is the default branch.
        assert_eq!(
            feature.repo_link(Some("v2")).unwrap().git_ref.as_deref(),
            Some("v2")
        );
        assert_eq!(feature.repo_link(Some("HEAD")).unwrap().git_ref, None);
        assert!(feature.repo_link(Some("-x")).is_err());
    }

    #[test]
    fn a_compare_page_is_offered_where_the_host_has_one() {
        let s = src(Some("main"), "");
        assert_eq!(
            s.compare_url(NEW).as_deref(),
            Some(format!("https://github.com/o/r/compare/{SHA}...{NEW}").as_str())
        );
        let mut gl = s.clone();
        gl.url = "https://gitlab.com/g/sub/r".into();
        assert_eq!(
            gl.compare_url(NEW).as_deref(),
            Some(format!("https://gitlab.com/g/sub/r/-/compare/{SHA}...{NEW}").as_str())
        );
        assert_eq!(gl.link(), "https://gitlab.com/g/sub/r");
        let mut other = s.clone();
        other.url = "https://codeberg.org/o/r".into();
        assert_eq!(other.compare_url(NEW), None);
        assert_eq!(s.compare_url("main...evil"), None);
    }

    #[test]
    fn a_private_address_is_read_only_through_a_registered_host() {
        let blocked = Some("refusing git.corp.example — it resolves to 10.0.0.5 (private network)");
        let refused = host_refusal(true, false, "git.corp.example", blocked).unwrap();
        assert!(
            refused.starts_with("git.corp.example is not on the public internet"),
            "{refused}"
        );
        assert!(refused.contains("Admin → Git hosts"), "{refused}");
        // A registered host's login, a local source, a public host, a name
        // that does not resolve (git says so itself): not refused here.
        assert_eq!(host_refusal(true, true, "git.corp.example", blocked), None);
        assert_eq!(host_refusal(false, false, "", blocked), None);
        assert_eq!(host_refusal(true, false, "github.com", None), None);
        assert_eq!(
            host_refusal(
                true,
                false,
                "nope.example",
                Some("could not resolve nope.example")
            ),
            None
        );
    }

    #[test]
    fn versions_order_as_registries_and_tags_spell_them() {
        let newer = [
            ("1.2.10", "1.2.9"),
            ("2.0.0", "1.99.99"),
            ("v1.3.0", "1.2.0"),
            ("2026.11.27", "2025.7.1"),
            ("1.0.0", "1.0.0-rc.1"),
            ("1.0.0-rc.2", "1.0.0-rc.1"),
            ("1.0.0-rc.10", "1.0.0-rc.9"),
            ("1.0.0-beta", "1.0.0-alpha"),
            ("1.0.0rc1", "1.0.0b2"),
            ("1.0.0", "1.0.0.dev3"),
            ("1.0.0.post1", "1.0.0"),
            ("1.0.0-alpha.beta", "1.0.0-alpha.1"),
            ("1.0.1", "1.0.0+build.9"),
        ];
        for (a, b) in newer {
            assert!(version_newer(a, b), "{a} > {b}");
            assert!(!version_newer(b, a), "{b} < {a}");
        }
        for (a, b) in [
            ("2.0", "2.0.0"),
            ("v1.2.0", "1.2.0"),
            ("1.0.0+a", "1.0.0+b"),
        ] {
            assert_eq!(version_cmp(a, b), Some(Ordering::Equal), "{a} = {b}");
        }
        for (a, b) in [
            ("latest", "1.0.0"),
            ("1.0.0", "main"),
            ("1!2.0", "1.0"),
            ("", "1"),
        ] {
            assert!(!version_newer(a, b), "{a} vs {b}");
            assert_eq!(version_cmp(a, b), None, "{a} vs {b}");
        }
    }

    #[test]
    fn the_newest_tag_is_of_the_same_family_and_not_a_prerelease() {
        let tags = [
            "v1.2.0",
            "v1.10.0",
            "v1.3.0",
            "v2.0.0-rc.1",
            "1.9.0",
            "server@3.0.0",
            "nightly",
        ];
        assert_eq!(newest_tag("v1.2.0", tags).as_deref(), Some("v1.10.0"));
        // A pre-release current is offered pre-releases.
        assert_eq!(
            newest_tag("v2.0.0-beta.1", tags).as_deref(),
            Some("v2.0.0-rc.1")
        );
        assert_eq!(newest_tag("1.0.0", tags).as_deref(), Some("1.9.0"));
        assert_eq!(
            newest_tag("server@1.0.0", tags).as_deref(),
            Some("server@3.0.0")
        );
        assert_eq!(newest_tag("v1.10.0", tags), None);
        assert_eq!(newest_tag("nightly", tags), None);
        assert_eq!(
            split_version("mcp2-server@1.0"),
            Some(("mcp2-server@", "1.0"))
        );
        assert_eq!(split_version("v1.2"), Some(("v", "1.2")));
        assert_eq!(split_version("nightly"), None);
    }

    #[test]
    fn the_remote_says_what_each_kind_of_ref_offers() {
        let ls = format!(
            "ref: refs/heads/main\tHEAD\n{NEW}\tHEAD\n{NEW}\trefs/heads/main\n\
             {SHA}\trefs/heads/stable\n\
             aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/tags/v1.2.0\n{SHA}\trefs/tags/v1.2.0^{{}}\n\
             bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\trefs/tags/v1.3.0\n{NEW}\trefs/tags/v1.3.0^{{}}\n\
             cccccccccccccccccccccccccccccccccccccccc\trefs/tags/v2.0.0-rc.1\n"
        );
        // The default branch moved: its name is in the label.
        let n = pick_newest(&ls, &src(None, "")).unwrap().unwrap();
        assert_eq!(
            (n.sha.as_str(), n.git_ref.as_deref(), n.label.as_str()),
            (NEW, None, "main@fedcba9")
        );
        // A branch that moved, and one that did not.
        let n = pick_newest(&ls, &src(Some("main"), "")).unwrap().unwrap();
        assert_eq!(
            (n.git_ref.as_deref(), n.label.as_str()),
            (Some("main"), "main@fedcba9")
        );
        assert_eq!(pick_newest(&ls, &src(Some("stable"), "")).unwrap(), None);
        // A tag: the newer release, peeled to its commit; no pre-release.
        let n = pick_newest(&ls, &src(Some("v1.2.0"), "")).unwrap().unwrap();
        assert_eq!(
            (n.sha.as_str(), n.git_ref.as_deref(), n.label.as_str()),
            (NEW, Some("v1.3.0"), "v1.3.0")
        );
        // The newest tag, unmoved: nothing.
        let mut at_new = src(Some("v1.3.0"), "");
        at_new.sha = NEW.into();
        assert_eq!(pick_newest(&ls, &at_new).unwrap(), None);
        // The same tag moved under us: offered again at its new commit.
        let mut moved = src(Some("v1.3.0"), "");
        moved.sha = SHA.into();
        let n = pick_newest(&ls, &moved).unwrap().unwrap();
        assert_eq!((n.sha.as_str(), n.label.as_str()), (NEW, "v1.3.0@fedcba9"));
        // Gone.
        let err = pick_newest(&ls, &src(Some("v0.9.0"), "")).unwrap_err();
        assert_eq!(err, "o/r no longer has a branch or tag named v0.9.0");
        // Up to date on the default branch.
        let mut current = src(None, "");
        current.sha = NEW.into();
        assert_eq!(pick_newest(&ls, &current).unwrap(), None);
    }
}
