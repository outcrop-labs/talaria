// The link an admin pastes. People copy repository links out of a browser,
// so the forms accepted are the ones a browser and a README show: the repo
// page, its `.git` clone URL, a folder in it (`/tree/<ref>/<folder>`, the
// monorepo case — modelcontextprotocol/servers keeps one server per
// folder), the `git@github.com:` clone form and bare `owner/repo`. A query
// or a fragment (`?tab=readme-ov-file`, `#readme`) is dropped: git reads
// neither. What reaches git is `talaria_apps::source::parse_source`'s
// answer — the same rules an app install from git follows (https only, no
// credential in the URL).

use talaria_apps::source::{GitSource, local_sources_allowed, parse_source, ref_ok};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoLink {
    pub src: GitSource,
    /// The branch, tag or commit to read; None = the default branch.
    pub git_ref: Option<String>,
    /// A folder inside the repository, without leading or trailing slash;
    /// "" is its root.
    pub path: String,
}

const SHAPE: &str = "link to a repository (https://github.com/owner/repo) or a folder in one (https://github.com/owner/repo/tree/main/folder)";

fn is_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// One folder path inside a checkout: plain names only, so it can never
/// climb out of the checkout or name an option.
pub fn path_ok(path: &str) -> bool {
    path.is_empty()
        || (path.len() <= 300
            && path.split('/').all(|seg| {
                !seg.is_empty()
                    && seg != "."
                    && seg != ".."
                    && !seg.starts_with('-')
                    && seg.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b'+')
                    })
            }))
}

/// Parse a pasted link. `git_ref`, when given, wins over a ref the link
/// names.
pub fn parse_link(raw: &str, git_ref: Option<&str>) -> Result<RepoLink, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(format!("paste a {SHAPE}"));
    }
    let url = if let Some(rest) = raw.strip_prefix("git@github.com:") {
        format!("https://github.com/{rest}")
    } else if raw.starts_with("github.com/") || raw.starts_with("www.github.com/") {
        format!("https://{raw}")
    } else if !raw.contains("://")
        && let Some((owner, name)) = raw.split_once('/')
        && is_name(owner)
        && is_name(name.trim_end_matches('/'))
    {
        format!("https://github.com/{}", raw.trim_end_matches('/'))
    } else {
        raw.to_string()
    };
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let parsed = url::Url::parse(url).map_err(|_| format!("that is not a link: {SHAPE}"))?;
    // Refused here, before the URL is rebuilt from its parts (which would
    // drop the credential silently): a token belongs to the registered git
    // host, never in a link that is recorded and shared.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(
            "the link carries a credential: remove it — a private repository is read with the registered git host's login".into(),
        );
    }
    let host = parsed.host_str().unwrap_or_default().to_lowercase();
    let segments: Vec<&str> = parsed
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let (repo_segments, link_ref, path_segments): (Vec<&str>, Option<&str>, Vec<&str>) = if host
        == "github.com"
        || host == "www.github.com"
    {
        // The clone URL's `.git` names the same repository.
        let mut segments = segments.clone();
        if let Some(name) = segments.get_mut(1) {
            let n: &str = name;
            *name = n.strip_suffix(".git").unwrap_or(n);
        }
        match segments.as_slice() {
            [owner, name] => (vec![*owner, *name], None, Vec::new()),
            [owner, name, "tree", r, rest @ ..] => (vec![*owner, *name], Some(*r), rest.to_vec()),
            [_, _, "blob", ..] => {
                return Err(format!("that links to a file — {SHAPE}, not a file in it"));
            }
            _ => return Err(SHAPE.to_string()),
        }
    } else if let Some(at) = segments.iter().position(|s| *s == "-")
        && segments.get(at + 1) == Some(&"tree")
    {
        // GitLab and its kin: `group/repo/-/tree/<ref>/<folder>`.
        let r = segments.get(at + 2).copied();
        let rest = segments
            .get(at + 3..)
            .map(<[&str]>::to_vec)
            .unwrap_or_default();
        (segments[..at].to_vec(), r, rest)
    } else {
        (segments.clone(), None, Vec::new())
    };
    let base = format!(
        "{}://{}{}/{}",
        parsed.scheme(),
        parsed.host_str().unwrap_or_default(),
        parsed.port().map(|p| format!(":{p}")).unwrap_or_default(),
        repo_segments.join("/")
    );
    // file:// sources (a dev stack's local repo) keep their whole path.
    let base = if parsed.scheme() == "file" {
        url.to_string()
    } else if host == "www.github.com" {
        base.replacen("www.github.com", "github.com", 1)
    } else {
        base
    };
    let src = parse_source(&base, local_sources_allowed())?;
    let git_ref = match git_ref.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => Some(r.to_string()),
        None => link_ref.map(str::to_string),
    };
    if let Some(r) = &git_ref {
        ref_ok(r)?;
    }
    let path = path_segments.join("/");
    if !path_ok(&path) {
        return Err(format!(
            "the folder \"{path}\" is not a plain path inside the repository"
        ));
    }
    Ok(RepoLink { src, git_ref, path })
}

/// Does `candidate` — a package's repository field, a project URL — name the
/// same repository as `link`? Read the way package registries spell it:
/// `git+https://…/repo.git`, `git://…`, `git@host:owner/repo`,
/// `github:owner/repo`, bare `owner/repo` (npm's GitHub shorthand), with
/// any `/tree/…` folder after it. Case-insensitive: hosts and GitHub owners
/// are.
pub fn points_back(candidate: &str, link: &RepoLink) -> bool {
    let c = candidate.trim();
    let c = c.strip_prefix("git+").unwrap_or(c);
    let normalized = if let Some(rest) = c.strip_prefix("github:") {
        format!("github.com/{rest}")
    } else if let Some(rest) = c.strip_prefix("git@") {
        rest.replacen(':', "/", 1)
    } else if let Some((_, rest)) = c.split_once("://") {
        // Drop a user (`ssh://git@host/…`).
        rest.rsplit_once('@')
            .filter(|(user, _)| !user.contains('/'))
            .map(|(_, r)| r.to_string())
            .unwrap_or_else(|| rest.to_string())
    } else if c.split('/').count() == 2 && !c.contains('.') {
        format!("github.com/{c}")
    } else {
        c.to_string()
    };
    let normalized = normalized.to_lowercase();
    let (host, path) = normalized.split_once('/').unwrap_or((&normalized, ""));
    let host = host.split(':').next().unwrap_or(host);
    let host = host.strip_prefix("www.").unwrap_or(host);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let want = link.src.repo.to_lowercase();
    host == link.src.host
        && (path == want
            || path
                .strip_prefix(&want)
                .is_some_and(|rest| rest.starts_with('/') || rest.starts_with(".git/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(raw: &str) -> RepoLink {
        parse_link(raw, None).unwrap()
    }

    #[test]
    fn every_form_a_browser_or_readme_shows_names_the_same_repository() {
        for raw in [
            "https://github.com/owner/repo",
            "https://github.com/owner/repo/",
            "https://github.com/owner/repo.git",
            "https://www.github.com/owner/repo",
            "https://github.com/owner/repo?tab=readme-ov-file",
            "https://github.com/owner/repo#readme",
            "github.com/owner/repo",
            "git@github.com:owner/repo.git",
            "owner/repo",
            "  owner/repo/  ",
        ] {
            let l = link(raw);
            assert_eq!(l.src.url, "https://github.com/owner/repo", "{raw}");
            assert_eq!(l.src.host, "github.com", "{raw}");
            assert_eq!(l.src.repo, "owner/repo", "{raw}");
            assert_eq!(l.git_ref, None, "{raw}");
            assert_eq!(l.path, "", "{raw}");
        }
    }

    #[test]
    fn a_folder_link_carries_its_ref_and_folder() {
        let l = link("https://github.com/modelcontextprotocol/servers/tree/main/src/fetch");
        assert_eq!(l.src.repo, "modelcontextprotocol/servers");
        assert_eq!(l.git_ref.as_deref(), Some("main"));
        assert_eq!(l.path, "src/fetch");
        let l = link("https://github.com/o/r/tree/v1.2.0");
        assert_eq!(l.git_ref.as_deref(), Some("v1.2.0"));
        assert_eq!(l.path, "");
    }

    #[test]
    fn a_ref_given_beside_the_link_wins() {
        let l = parse_link("https://github.com/o/r/tree/main/pkg", Some("v2")).unwrap();
        assert_eq!(l.git_ref.as_deref(), Some("v2"));
        assert_eq!(l.path, "pkg");
        // A blank one is no ref.
        assert_eq!(parse_link("o/r", Some("  ")).unwrap().git_ref, None);
    }

    #[test]
    fn gitlab_folder_links_split_at_the_dash() {
        let l = link("https://gitlab.com/group/sub/repo/-/tree/dev/server");
        assert_eq!(l.src.url, "https://gitlab.com/group/sub/repo");
        assert_eq!(l.src.repo, "group/sub/repo");
        assert_eq!(l.git_ref.as_deref(), Some("dev"));
        assert_eq!(l.path, "server");
        assert_eq!(link("https://codeberg.org/o/r").src.repo, "o/r");
    }

    #[test]
    fn what_is_not_a_repository_is_refused_with_the_shape_to_paste() {
        for raw in [
            "",
            "https://github.com/owner",
            "https://github.com/owner/repo/issues/4",
            "https://github.com/owner/repo/blob/main/README.md",
            "http://github.com/owner/repo",
            "https://user:pw@github.com/owner/repo",
            "not a link",
        ] {
            assert!(parse_link(raw, None).is_err(), "{raw}");
        }
        assert!(parse_link("o/r", Some("--upload-pack=x")).is_err());
        assert!(parse_link("https://github.com/o/r/tree/main/-x", None).is_err());
    }

    #[test]
    fn registry_spellings_point_back_to_the_repository() {
        let l = link("https://github.com/modelcontextprotocol/servers/tree/main/src/fetch");
        for c in [
            "git+https://github.com/modelcontextprotocol/servers.git",
            "https://github.com/modelcontextprotocol/servers",
            "https://github.com/ModelContextProtocol/Servers/tree/main/src/fetch",
            "git://github.com/modelcontextprotocol/servers.git",
            "git@github.com:modelcontextprotocol/servers.git",
            "ssh://git@github.com/modelcontextprotocol/servers.git",
            "github:modelcontextprotocol/servers",
            "modelcontextprotocol/servers",
        ] {
            assert!(points_back(c, &l), "{c}");
        }
        for c in [
            "https://github.com/modelcontextprotocol/servers-archived",
            "https://github.com/someone-else/servers",
            "https://gitlab.com/modelcontextprotocol/servers",
            "",
        ] {
            assert!(!points_back(c, &l), "{c}");
        }
    }
}
