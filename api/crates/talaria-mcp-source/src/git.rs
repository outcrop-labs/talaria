// This crate's own git calls: the app installer's hardened command
// (`talaria_apps::git::git_command` — no credential helper, no prompt, a
// token only through askpass) with `http.followRedirects=false` on top. A
// link to a public host is read where the link says or not at all: a host
// that answers with a redirect never bounces the fetch onto an address on
// this deployment's own network.

use std::path::{Path, PathBuf};

use talaria_apps::git::{GIT_DEADLINE, GitAuth, git_command, remove_tree};
use talaria_apps::source::GitSource;

/// The askpass script — the app installer's: it holds no secret, and
/// answers only when git asks about the host the fetch was pointed at.
const ASKPASS: &str = r#"#!/bin/sh
case "$1" in
  *"://$TALARIA_GIT_HOST'"*|*"://$TALARIA_GIT_HOST:"*|*"@$TALARIA_GIT_HOST'"*|*"@$TALARIA_GIT_HOST:"*) ;;
  *) exit 1 ;;
esac
case "$1" in
  [Uu]sername*) printf '%s\n' "$TALARIA_GIT_USERNAME" ;;
  *) printf '%s\n' "$TALARIA_GIT_PASSWORD" ;;
esac
"#;

/// One askpass script on disk for the life of one git process: a fresh
/// directory under a random name, 0700, removed when dropped.
struct Askpass {
    dir: PathBuf,
}

impl Askpass {
    fn create() -> std::io::Result<Askpass> {
        let dir =
            std::env::temp_dir().join(format!("talaria-askpass-{}", uuid::Uuid::new_v4().simple()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&dir)?;
        let script = dir.join("askpass");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o700);
        }
        let written = opts.open(&script).and_then(|mut f| {
            use std::io::Write;
            f.write_all(ASKPASS.as_bytes())
        });
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(Askpass { dir })
    }

    fn script(&self) -> PathBuf {
        self.dir.join("askpass")
    }
}

impl Drop for Askpass {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Run git with `args` under the deadline: stdout on success, git's own
/// stderr (any password scrubbed out) on failure.
async fn run(auth: &GitAuth, cwd: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let askpass = match auth {
        GitAuth::Login { .. } => Some(Askpass::create().map_err(|e| format!("git askpass: {e}"))?),
        GitAuth::Anonymous => None,
    };
    let mut cmd = git_command(auth, askpass.as_ref().map(Askpass::script).as_deref());
    cmd.args(["-c", "http.followRedirects=false"]);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(args);
    let what = args.first().copied().unwrap_or("git");
    let out = tokio::time::timeout(GIT_DEADLINE, cmd.output())
        .await
        .map_err(|_| format!("git {what}: timed out after {}s", GIT_DEADLINE.as_secs()))?
        .map_err(|e| format!("git {what}: {e}"))?;
    drop(askpass);
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let mut err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if let GitAuth::Login { password, .. } = auth
        && !password.is_empty()
    {
        err = err.replace(password.as_str(), "<redacted>");
    }
    Err(err)
}

/// Fetch `src` at `git_ref` (its default branch when None) into `dir`, which
/// must not exist yet, and check that commit out. Answers the commit id. On
/// failure `dir` is removed. The app installer's `fetch_into`, without
/// redirects.
pub(crate) async fn fetch_at(
    dir: &Path,
    src: &GitSource,
    git_ref: Option<&str>,
    auth: &GitAuth,
) -> Result<String, String> {
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let result = async {
        let dir_s = dir.to_string_lossy().into_owned();
        run(&GitAuth::Anonymous, None, &["init", "--quiet", &dir_s])
            .await
            .map_err(|e| format!("git init failed: {e}"))?;
        let want = git_ref.unwrap_or("HEAD");
        run(
            auth,
            Some(dir),
            &[
                "fetch",
                "--quiet",
                "--depth",
                "1",
                "--no-tags",
                "--",
                &src.url,
                want,
            ],
        )
        .await
        .map_err(|e| format!("git fetch failed: {e}"))?;
        run(
            &GitAuth::Anonymous,
            Some(dir),
            &[
                "-c",
                "advice.detachedHead=false",
                "checkout",
                "--quiet",
                "--detach",
                "FETCH_HEAD",
            ],
        )
        .await
        .map_err(|e| format!("git checkout failed: {e}"))?;
        let sha = run(&GitAuth::Anonymous, Some(dir), &["rev-parse", "HEAD"])
            .await
            .map_err(|e| format!("git rev-parse failed: {e}"))?;
        Ok::<String, String>(sha.trim().to_string())
    }
    .await;
    if result.is_err() {
        let _ = remove_tree(dir).await;
    }
    result
}

/// `git ls-remote --symref` of `src` for `patterns`: the raw lines
/// (`<sha>\t<ref>`, and `ref: <target>\tHEAD` when HEAD is asked for).
pub(crate) async fn ls_remote(
    src: &GitSource,
    patterns: &[&str],
    auth: &GitAuth,
) -> Result<String, String> {
    let mut args: Vec<&str> = vec!["ls-remote", "--symref", "--", src.url.as_str()];
    args.extend_from_slice(patterns);
    run(auth, None, &args)
        .await
        .map_err(|e| format!("git ls-remote failed: {e}"))
}
