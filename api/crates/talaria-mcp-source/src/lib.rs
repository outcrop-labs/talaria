// MCP servers installed from a repository link.
//
// An admin pastes a link to a git repository (or a folder in one) and gets
// back the same shelf entry the marketplace hands its install dialog: the
// repository is fetched at one commit, asked how it runs (detect.rs), and
// answered as a `LibraryServer` — an npm, PyPI or image package, a hosted
// endpoint, or an image Talaria builds here from that commit (build.rs).
// Installing goes through the registry's ordinary POST; nothing about a
// repository-installed server is special after that, except that its image
// is built rather than pulled.
//
// The fetch is the app installer's (talaria-apps): the same URL rules, the
// registered git host's read-only, repo-scoped login for a private
// repository, the credential never in argv or a URL.

pub mod build;
pub mod detect;
pub mod link;

use talaria_apps::git::{fetch_into, remove_tree};
use talaria_apps::lifecycle::{Credentials, auth_for};
use talaria_mcp_library::LibraryServer;

pub use build::{Recipe, RepoBuild, build_image, image_present};
pub use detect::{How, LiveRegistries, Registries};
pub use link::{RepoLink, parse_link};
/// The credentials a fetch spends — the app installer's, re-exported so a
/// route reaches them through this crate.
pub use talaria_apps::lifecycle::PlatformCredentials;

/// What a link resolved to.
pub struct Resolved {
    pub link: RepoLink,
    pub sha: String,
    pub how: How,
    pub notes: Vec<String>,
    pub entry: LibraryServer,
}

/// git's own refusal, with what it means when the words alone do not say:
/// GitHub answers a repository that does not exist exactly as it answers a
/// private one, by asking for a login no one is there to type.
fn explain_fetch(err: &str, link: &RepoLink) -> String {
    if err.contains("could not read Username")
        || err.contains("Repository not found")
        || err.contains("Authentication failed")
    {
        format!(
            "{err} — {} does not exist, or it is private and no git host registered under Admin → Git hosts can read it",
            link.src.repo
        )
    } else if err.contains("couldn't find remote ref") {
        format!(
            "{err} — {} has no branch, tag or commit named {}",
            link.src.repo,
            link.git_ref.as_deref().unwrap_or("HEAD")
        )
    } else {
        err.to_string()
    }
}

/// Fetch the linked repository at its ref and ask it how it runs. Errors are
/// the sentence to show: git's own when the fetch fails, the list of what was
/// looked for when nothing runnable was found.
pub async fn resolve(
    creds: &impl Credentials,
    regs: &impl Registries,
    raw_url: &str,
    git_ref: Option<&str>,
) -> Result<Resolved, String> {
    let link = parse_link(raw_url, git_ref)?;
    let (auth, note) = auth_for(creds, &link.src, None).await?;
    let dir = build::scratch();
    let result = async {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("scratch directory: {e}"))?;
        let src = dir.join("src");
        let sha = fetch_into(&src, &link.src, link.git_ref.as_deref(), &auth)
            .await
            .map_err(|e| explain_fetch(&e, &link))?;
        let root = src.join(&link.path);
        if !root.is_dir() {
            return Err(format!(
                "{} has no folder {} at {}",
                link.src.repo,
                link.path,
                link.git_ref.as_deref().unwrap_or("its default branch")
            ));
        }
        let found = detect::detect(regs, &src, &link, &sha).await?;
        Ok((sha, found))
    }
    .await;
    let _ = remove_tree(&dir).await;
    let (sha, found) = result.map_err(|e| match &note {
        Some(n) => format!("{e} — {n}"),
        None => e,
    })?;
    let mut notes = found.notes;
    if let Some(n) = note {
        notes.push(n);
    }
    Ok(Resolved {
        link,
        sha,
        how: found.how,
        notes,
        entry: found.entry,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_refusals_keep_gits_words_and_say_what_they_mean() {
        let link = parse_link("https://github.com/o/gone/tree/nope", None).unwrap();
        let missing = explain_fetch(
            "git fetch failed: fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            &link,
        );
        assert!(
            missing.starts_with("git fetch failed: fatal: could not read Username"),
            "{missing}"
        );
        assert!(
            missing.contains("o/gone does not exist, or it is private"),
            "{missing}"
        );
        let no_ref = explain_fetch(
            "git fetch failed: fatal: couldn't find remote ref nope",
            &link,
        );
        assert!(
            no_ref.ends_with("o/gone has no branch, tag or commit named nope"),
            "{no_ref}"
        );
        assert_eq!(
            explain_fetch("git fetch failed: timed out", &link),
            "git fetch failed: timed out"
        );
    }
}
