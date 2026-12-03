// Building a server's image from its source, on this deployment's docker.
//
// What a row stores is the RECIPE: the repository, the exact commit, the
// folder, and which of three recipes — the repository's own Dockerfile, or a
// Node or Python container generated here from what the checkout declares.
// A generated recipe is completed by its first build: the base image pinned
// by digest (`FROM node:22-slim@sha256:…`) and the Dockerfile exactly as
// built are written back into the recipe, so a rebuild (the image pruned,
// the deployment moved) builds the same thing again rather than whatever the
// base tag and the generator say today. The image's tag is a function of the
// completed recipe — `talaria-mcp-src/<repo>:<commit12>-<recipe hash>` — and
// the build answers the tag it built, which the row keeps. A fresh rebuild
// (an admin asking for newer base images and dependencies) is a new tag,
// never the old one overwritten: the version before it stays for a roll
// back.
//
// A build runs the repository's own build steps with network access, as
// any `docker build` does, and an admin acknowledged that at install (the
// POST refuses anyone else). What the image RUNS gets the package
// container's posture regardless of what the Dockerfile asks for
// (talaria-mcp pkg.rs: nobody uid, read-only root, cap-drop ALL).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use talaria_apps::git::{GitAuth, remove_tree};
use talaria_apps::lifecycle::{Credentials, auth_for};

use crate::link::{parse_link, path_ok};

/// Which generator wrote a recipe's Dockerfile — recorded beside the text it
/// wrote. A stored text is built as it stands; only a recipe without one (a
/// first build, a fresh rebuild) is generated, by this generator.
pub const GENERATOR: u32 = 3;

/// The generated recipes' base images, as tags; a build pins the digest.
pub const NODE_BASE: &str = "node:22-slim";
pub const PYTHON_BASE: &str = "ghcr.io/astral-sh/uv:python3.12-bookworm-slim";

/// The most of a stored generated Dockerfile.
const MAX_DOCKERFILE_TEXT: usize = 16 * 1024;

/// The most log lines a failed build keeps.
const LOG_LINES: usize = 40;

/// The longest a build may take — a Rust or Go server compiling from
/// scratch on a small VM is minutes, not an hour.
const BUILD_DEADLINE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Recipe {
    /// The repository's own Dockerfile.
    Dockerfile,
    /// A Node container generated from package.json.
    Node,
    /// A Python container generated from pyproject.toml.
    Python,
}

/// The `build` member of a package document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoBuild {
    /// The repository's URL as git reads it.
    pub url: String,
    /// The branch, tag or commit the admin asked for (None = default branch)
    /// — what a refetch falls back to when a host will not serve a commit by
    /// id.
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
    /// The commit, 40 hex.
    pub sha: String,
    /// The folder the server lives in ("" = the repository root).
    pub path: String,
    pub recipe: Recipe,
    /// The Dockerfile, relative to the repository root (Dockerfile recipe).
    pub dockerfile: Option<String>,
    /// The build context, relative to the repository root.
    pub context: String,
    /// What the generated image runs: a script path for Node (relative to
    /// the context), a console script name for Python.
    pub entry: Option<String>,
    /// A generated recipe's base image, pinned by digest at its first build
    /// (`node:22-slim@sha256:…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// A generated recipe's Dockerfile, exactly as built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dockerfile_text: Option<String>,
    /// The generator that wrote `dockerfile_text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator: Option<u32>,
    /// When a fresh rebuild was asked for (epoch ms): part of the tag, so a
    /// rebuild is a new image beside the old one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebuilt: Option<u64>,
}

pub(crate) fn is_sha(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn script_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl RepoBuild {
    /// Read and check a stored or posted `build` member. Everything that
    /// reaches git, a path join or a generated Dockerfile is checked here.
    pub fn from_value(v: &Value) -> Result<RepoBuild, String> {
        let b: RepoBuild = serde_json::from_value(v.clone())
            .map_err(|e| format!("Invalid input: package.build: {e}"))?;
        let link = parse_link(&b.url, b.git_ref.as_deref())
            .map_err(|e| format!("Invalid input: package.build.url: {e}"))?;
        if link.src.url != b.url || !link.path.is_empty() {
            return Err("Invalid input: package.build.url must be the repository's own URL".into());
        }
        if !is_sha(&b.sha) {
            return Err("Invalid input: package.build.sha must be a full commit id".into());
        }
        if !path_ok(&b.path) || !path_ok(&b.context) {
            return Err(
                "Invalid input: package.build paths must be plain folders in the repository".into(),
            );
        }
        if b.context != b.path && !b.context.is_empty() {
            return Err("Invalid input: package.build.context must be the server's folder or the repository root".into());
        }
        match b.recipe {
            Recipe::Dockerfile => {
                let ok = b
                    .dockerfile
                    .as_deref()
                    .is_some_and(|d| !d.is_empty() && path_ok(d));
                if !ok {
                    return Err(
                        "Invalid input: package.build.dockerfile must name the Dockerfile".into(),
                    );
                }
            }
            Recipe::Node => {
                let ok = b
                    .entry
                    .as_deref()
                    .is_some_and(|e| !e.is_empty() && path_ok(e));
                if !ok {
                    return Err(
                        "Invalid input: package.build.entry must be a script path in the package"
                            .into(),
                    );
                }
            }
            Recipe::Python => {
                if !b.entry.as_deref().is_some_and(script_name_ok) {
                    return Err(
                        "Invalid input: package.build.entry must be a console script name".into(),
                    );
                }
            }
        }
        if let Some(base) = &b.base
            && !base_ok(base)
        {
            return Err(
                "Invalid input: package.build.base must be an image pinned by digest".into(),
            );
        }
        if let Some(text) = &b.dockerfile_text {
            let generated = matches!(b.recipe, Recipe::Node | Recipe::Python);
            if !generated
                || text.len() > MAX_DOCKERFILE_TEXT
                || !text.starts_with("# Generated by Talaria")
            {
                return Err("Invalid input: package.build.dockerfileText is not a Dockerfile Talaria generated".into());
            }
        }
        Ok(b)
    }

    /// Read a STORED `build` member, leniently: a row written by an older
    /// release (or before a later one tightened a rule) still reads as the
    /// package it is. Nothing is trusted for that — `build_image` checks
    /// the recipe again before anything reaches git or docker.
    pub fn from_stored(v: &Value) -> Option<RepoBuild> {
        serde_json::from_value(v.clone()).ok()
    }

    /// The image this recipe builds — a function of the recipe alone. A
    /// generated recipe's tag is final once its first build has completed it
    /// (base pinned, text stored); before that it names nothing built yet,
    /// and the build answers the tag it did build.
    pub fn image(&self) -> String {
        let rebuilt = self.rebuilt.map(|r| r.to_string()).unwrap_or_default();
        let mut h = Sha256::new();
        for part in [
            self.url.as_str(),
            self.sha.as_str(),
            self.path.as_str(),
            match self.recipe {
                Recipe::Dockerfile => "dockerfile",
                Recipe::Node => "node",
                Recipe::Python => "python",
            },
            self.dockerfile.as_deref().unwrap_or(""),
            self.context.as_str(),
            self.entry.as_deref().unwrap_or(""),
            self.base.as_deref().unwrap_or(""),
            self.dockerfile_text.as_deref().unwrap_or(""),
            rebuilt.as_str(),
        ] {
            h.update(part.as_bytes());
            h.update([0u8]);
        }
        let hash: String = h
            .finalize()
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("talaria-mcp-src/{}:{}-{hash}", self.slug(), &self.sha[..12])
    }

    /// The image name's repository part: host (left out for GitHub), the
    /// repository and the folder, lowercased into docker's alphabet.
    fn slug(&self) -> String {
        let link = parse_link(&self.url, None).ok();
        let (host, repo) = link
            .as_ref()
            .map(|l| (l.src.host.as_str(), l.src.repo.as_str()))
            .unwrap_or(("", ""));
        let mut words: Vec<&str> = Vec::new();
        if host != "github.com" && !host.is_empty() {
            words.push(host);
        }
        words.push(repo);
        if !self.path.is_empty() {
            words.push(&self.path);
        }
        let mut slug = String::new();
        for c in words.join("-").chars() {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                slug.push(c);
            } else if !slug.ends_with('-') && !slug.is_empty() {
                slug.push('-');
            }
        }
        let slug: String = slug.chars().take(100).collect();
        let slug = slug.trim_end_matches('-');
        if slug.is_empty() {
            "repo".into()
        } else {
            slug.to_string()
        }
    }

    /// A short line for a status or an error: `owner/repo@abc1234`.
    pub fn describe(&self) -> String {
        let repo = parse_link(&self.url, None)
            .map(|l| l.src.repo)
            .unwrap_or_else(|_| self.url.clone());
        let folder = if self.path.is_empty() {
            String::new()
        } else {
            format!("/{}", self.path)
        };
        format!("{repo}{folder}@{}", &self.sha[..7])
    }
}

// ── generated Dockerfiles (pure) ─────────────────────────────────────────────

/// How a Node checkout installs, read from its lockfile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeInstall {
    NpmCi,
    Pnpm,
    /// Yarn 1 (classic).
    Yarn,
    /// Yarn 2+ (berry): a `.yarnrc.yml`, or `packageManager: yarn@2+`.
    YarnBerry,
    /// No lockfile: dependencies resolve when the image is built.
    NpmInstall,
}

/// package.json's `packageManager` (`yarn@4.1.0`), when it says.
fn package_manager(dir: &Path) -> Option<String> {
    let path = dir.join("package.json");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    doc.get("packageManager")
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn node_install(dir: &Path) -> NodeInstall {
    if dir.join("pnpm-lock.yaml").is_file() {
        NodeInstall::Pnpm
    } else if dir.join("yarn.lock").is_file() {
        let berry = dir.join(".yarnrc.yml").is_file()
            || package_manager(dir)
                .is_some_and(|pm| pm.starts_with("yarn@") && !pm.starts_with("yarn@1"));
        if berry {
            NodeInstall::YarnBerry
        } else {
            NodeInstall::Yarn
        }
    } else if dir.join("package-lock.json").is_file() || dir.join("npm-shrinkwrap.json").is_file() {
        NodeInstall::NpmCi
    } else {
        NodeInstall::NpmInstall
    }
}

/// The Node recipe: install with the checkout's own package manager, exactly
/// as its lockfile says (`npm ci`, `--frozen-lockfile`, `--immutable`), run
/// its `build` script when it has one (TypeScript servers ship no dist/),
/// and start the entry script with node. NODE_ENV=production only after the
/// build, which needs the dev dependencies.
pub fn node_dockerfile(install: NodeInstall, has_build: bool, entry: &str, base: &str) -> String {
    let (install_cmd, run) = match install {
        NodeInstall::NpmCi => ("npm ci", "npm run"),
        NodeInstall::NpmInstall => ("npm install", "npm run"),
        NodeInstall::Pnpm => (
            "corepack enable && pnpm install --frozen-lockfile",
            "pnpm run",
        ),
        NodeInstall::Yarn => (
            "corepack enable && yarn install --frozen-lockfile",
            "yarn run",
        ),
        NodeInstall::YarnBerry => ("corepack enable && yarn install --immutable", "yarn run"),
    };
    let build = if has_build {
        format!(" \\\n && {run} build")
    } else {
        String::new()
    };
    let entry = serde_json::to_string(&format!("/app/{entry}")).unwrap_or_default();
    format!(
        "# Generated by Talaria: an MCP server built from its Node source.\n\
         FROM {base}\n\
         WORKDIR /app\n\
         COPY . .\n\
         RUN {install_cmd}{build}\n\
         ENV NODE_ENV=production\n\
         ENTRYPOINT [\"node\", {entry}]\n"
    )
}

/// The Python recipe. A checkout with a `uv.lock` installs exactly what it
/// locked — `uv sync --frozen` into its own venv, run from there — because
/// the lock is the project's word on which versions work (a server written
/// against `mcp` 1.x does not import under 2.x, and `mcp>=1` allows 2.x).
/// Without one, `uv tool install` the checkout. Either way into paths the
/// unprivileged uid the container runs as can read, with bytecode compiled
/// at build time: the root is read-only when it runs.
pub fn python_dockerfile(script: &str, locked: bool, base: &str) -> String {
    let (install, entry) = if locked {
        (
            "WORKDIR /src\nRUN uv sync --frozen --no-dev --no-editable",
            format!("/src/.venv/bin/{script}"),
        )
    } else {
        ("RUN uv tool install /src", format!("/opt/uv/bin/{script}"))
    };
    let entry = serde_json::to_string(&entry).unwrap_or_default();
    format!(
        "# Generated by Talaria: an MCP server built from its Python source.\n\
         FROM {base}\n\
         ENV UV_TOOL_DIR=/opt/uv/tools UV_TOOL_BIN_DIR=/opt/uv/bin UV_PYTHON_INSTALL_DIR=/opt/uv/python \\\n    \
         UV_COMPILE_BYTECODE=1 UV_LINK_MODE=copy PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1\n\
         COPY . /src\n\
         {install}\n\
         ENTRYPOINT [{entry}]\n"
    )
}

/// An image reference pinned by digest, in docker's alphabet.
fn base_ok(base: &str) -> bool {
    let Some((name, digest)) = base.rsplit_once("@sha256:") else {
        return false;
    };
    !name.is_empty()
        && base.len() <= 300
        && !name.starts_with('-')
        && name.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'.' | b'_' | b'-' | b'/' | b':')
        })
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `base` (a tag) pinned to the digest docker recorded for it:
/// `node:22-slim` + `["node@sha256:…"]` → `node:22-slim@sha256:…`. Docker
/// Hub's official images may be spelled with their `docker.io/library/`
/// prefix.
pub(crate) fn pin_base(base: &str, repo_digests: &[String]) -> Option<String> {
    let name_from = base.rfind('/').map(|i| i + 1).unwrap_or(0);
    let name_end = base[name_from..]
        .find(':')
        .map(|i| name_from + i)
        .unwrap_or(base.len());
    let repo = &base[..name_end];
    let digest = repo_digests.iter().find_map(|d| {
        let (r, digest) = d.split_once('@')?;
        let same = r == repo
            || r == format!("docker.io/library/{repo}")
            || r == format!("docker.io/{repo}");
        (same && digest.starts_with("sha256:")).then(|| digest.to_string())
    })?;
    let pinned = format!("{base}@{digest}");
    base_ok(&pinned).then_some(pinned)
}

/// The generated Dockerfile's name inside the context.
const GENERATED: &str = ".talaria-mcp.Dockerfile";

/// Write the generated Dockerfile into the checkout. Whatever the
/// repository put at that name goes first — unlinked, never written
/// through: a symlink there would otherwise carry the write to wherever it
/// points on this host.
async fn write_generated(path: &Path, text: &str) -> std::io::Result<()> {
    match tokio::fs::remove_file(path).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    use tokio::io::AsyncWriteExt;
    f.write_all(text.as_bytes()).await?;
    // tokio hands the write to a blocking thread; until the flush returns,
    // `docker build` reading the file may find it empty.
    f.flush().await
}

// ── the build ───────────────────────────────────────────────────────────────

/// One build at a time on this api: builds are heavy, rare, and two asking
/// for the same image (an install and a spawn that found it missing) must
/// not race to produce it.
fn build_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub async fn image_present(image: &str) -> bool {
    talaria_fleet_docker::docker(
        &["image", "inspect", "-f", "{{.Id}}", image],
        Duration::from_secs(30),
    )
    .await
    .is_ok()
}

/// The prefix of every scratch directory this crate makes.
const SCRATCH_PREFIX: &str = "talaria-mcp-src-";

/// A scratch directory under the system temp dir, unique per call.
pub(crate) fn scratch() -> PathBuf {
    std::env::temp_dir().join(format!("{SCRATCH_PREFIX}{}", uuid::Uuid::new_v4().simple()))
}

/// Remove the scratch checkouts (and askpass directories) a run that never
/// finished left behind — an api killed mid-build, a request dropped mid-
/// resolve — once they are older than `older_than`, longer than any build
/// may run. Answers how many went. For the api's boot.
pub fn sweep_scratch(older_than: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return 0;
    };
    let mut removed = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(SCRATCH_PREFIX) && !name.starts_with("talaria-askpass-") {
            continue;
        }
        // Not followed through a symlink: only a real directory goes.
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age >= older_than);
        if meta.is_dir() && old && std::fs::remove_dir_all(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// What a build is asked to do beyond the recipe.
#[derive(Clone, Debug, Default)]
pub struct BuildOpts {
    /// Newer base images and dependencies: a generated recipe's base is
    /// pinned again to its tag's current digest, the Dockerfile written
    /// again, and docker pulls every base and uses no cache. The result is a
    /// new tag.
    pub fresh_base: bool,
    /// `key=value` labels for the image (the api's owner labels, so the
    /// cleanup sweep can tell whose image it is).
    pub labels: Vec<String>,
}

/// A build's answer: the image it built (or found already built), and the
/// recipe completed — what the row should keep.
#[derive(Clone, Debug)]
pub struct Built {
    pub image: String,
    pub build: RepoBuild,
}

/// A build that did not produce an image: the sentence, and docker's last
/// lines (credentials removed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildFailure {
    pub message: String,
    pub log: Vec<String>,
}

impl From<String> for BuildFailure {
    fn from(message: String) -> Self {
        BuildFailure {
            message,
            log: Vec::new(),
        }
    }
}

impl std::fmt::Display for BuildFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        if !self.log.is_empty() {
            write!(f, "\n{}", self.log.join("\n"))?;
        }
        Ok(())
    }
}

/// Text with credentials taken out: the git password when there is one,
/// and any `scheme://user:password@` a line carries.
fn redact(text: &str, auth: &GitAuth) -> String {
    let mut out = text.to_string();
    if let GitAuth::Login { password, .. } = auth
        && !password.is_empty()
    {
        out = out.replace(password.as_str(), "<redacted>");
    }
    let mut clean = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        clean.push_str(head);
        let authority_end = tail
            .find(|c: char| c == '/' || c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(tail.len());
        match tail[..authority_end].rfind('@') {
            Some(at) => {
                clean.push_str("<redacted>");
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    clean.push_str(rest);
    clean
}

/// The last lines of a failed build — where docker says what broke.
fn log_tail(text: &str, lines: usize) -> Vec<String> {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|l| l.chars().take(300).collect())
        .collect()
}

/// The line that says why a build failed: docker's last ERROR, else its
/// last line.
fn failure_line(log: &[String]) -> Option<&str> {
    log.iter()
        .rev()
        .find(|l| l.contains("ERROR") || l.contains("error:"))
        .or_else(|| log.last())
        .map(String::as_str)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The base's current digest, as docker has it after a pull. None when
/// the daemon cannot say (offline with nothing cached, a registry that
/// records none): the recipe then names the tag alone.
async fn resolve_base(base: &str) -> Option<String> {
    // A failed pull (offline) still leaves whatever the daemon has.
    let _ =
        talaria_fleet_docker::docker(&["pull", "--quiet", base], Duration::from_secs(600)).await;
    let (out, _) = talaria_fleet_docker::docker(
        &["image", "inspect", "-f", "{{json .RepoDigests}}", base],
        Duration::from_secs(30),
    )
    .await
    .ok()?;
    let digests: Vec<String> = serde_json::from_str(out.trim()).ok()?;
    pin_base(base, &digests)
}

/// Build `b`'s image unless this daemon already has it, and answer the tag
/// with the recipe completed. A recipe is checked again first, a stored one
/// included: everything that reaches git, a path join or a generated
/// Dockerfile.
pub async fn build_image(
    creds: &impl Credentials,
    b: &RepoBuild,
    opts: BuildOpts,
) -> Result<Built, BuildFailure> {
    let mut build = RepoBuild::from_value(&serde_json::to_value(b).unwrap_or(Value::Null))?;
    let _one = build_lock().lock().await;
    if opts.fresh_base {
        build.rebuilt = Some(now_ms());
        build.base = None;
        build.dockerfile_text = None;
        build.generator = None;
    }
    let generated = matches!(build.recipe, Recipe::Node | Recipe::Python);
    // A recipe that needs nothing from the checkout to name its image: the
    // repository's Dockerfile, or a generated text already stored.
    if !opts.fresh_base && (!generated || build.dockerfile_text.is_some()) {
        let image = build.image();
        if image_present(&image).await {
            return Ok(Built { image, build });
        }
    }
    let link = parse_link(&build.url, build.git_ref.as_deref())?;
    let (auth, note) = auth_for(creds, &link.src, None).await?;
    crate::source::guard_host(&link.src, &auth).await?;
    let dir = scratch();
    let result: Result<String, BuildFailure> = async {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| BuildFailure::from(format!("scratch directory: {e}")))?;
        let src = dir.join("src");
        // The commit by id; a host that will not serve one by id gets the
        // ref, which must still point at it.
        let got = match crate::git::fetch_at(&src, &link.src, Some(&build.sha), &auth).await {
            Ok(sha) => sha,
            Err(by_id) => crate::git::fetch_at(&src, &link.src, build.git_ref.as_deref(), &auth)
                .await
                .map_err(|_| by_id)?,
        };
        if got != build.sha {
            return Err(BuildFailure::from(format!(
                "{} could not be fetched at {} (the ref now points at {}); update the server to build the commit it points at now",
                link.src.repo,
                &build.sha[..7],
                &got[..got.len().min(7)]
            )));
        }
        // No .git in the context: a `COPY . .` has no business with it.
        let _ = remove_tree(&src.join(".git")).await;
        let context = src.join(&build.context);
        if !crate::detect::within(&src, &context) {
            return Err(BuildFailure::from(format!(
                "{} is not a folder inside {}",
                build.context, link.src.repo
            )));
        }
        let dockerfile = if generated {
            let stored = build.dockerfile_text.clone();
            let text = match stored {
                Some(text) => text,
                None => {
                    let entry = build.entry.clone().unwrap_or_default();
                    let base_tag = match build.recipe {
                        Recipe::Node => NODE_BASE,
                        _ => PYTHON_BASE,
                    };
                    let base = resolve_base(base_tag).await;
                    let from = base.as_deref().unwrap_or(base_tag);
                    let text = match build.recipe {
                        Recipe::Node => {
                            let manifest = context.join("package.json");
                            let has_build = crate::detect::within(&src, &manifest)
                                .then_some(manifest)
                                .and_then(|m| std::fs::read_to_string(m).ok())
                                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                                .is_some_and(|p| p.pointer("/scripts/build").is_some());
                            node_dockerfile(node_install(&context), has_build, &entry, from)
                        }
                        _ => {
                            let lock = context.join("uv.lock");
                            let locked = crate::detect::within(&src, &lock) && lock.is_file();
                            python_dockerfile(&entry, locked, from)
                        }
                    };
                    build.base = base;
                    build.dockerfile_text = Some(text.clone());
                    build.generator = Some(GENERATOR);
                    text
                }
            };
            let path = context.join(GENERATED);
            write_generated(&path, &text)
                .await
                .map_err(|e| BuildFailure::from(format!("writing the generated Dockerfile: {e}")))?;
            path
        } else {
            src.join(build.dockerfile.as_deref().unwrap_or("Dockerfile"))
        };
        if !crate::detect::within(&src, &dockerfile) || !dockerfile.is_file() {
            return Err(BuildFailure::from(format!(
                "{} has no {} at {}",
                link.src.repo,
                build.dockerfile.as_deref().unwrap_or("Dockerfile"),
                &build.sha[..7]
            )));
        }
        let image = build.image();
        if !opts.fresh_base && image_present(&image).await {
            return Ok(image);
        }
        let mut args: Vec<String> = vec![
            "build".into(),
            "-t".into(),
            image.clone(),
            "-f".into(),
            dockerfile.to_string_lossy().into_owned(),
            "--label".into(),
            format!("talaria.mcp.source={}@{}", build.url, build.sha),
        ];
        for label in &opts.labels {
            args.push("--label".into());
            args.push(label.clone());
        }
        if opts.fresh_base {
            args.push("--pull".into());
            args.push("--no-cache".into());
        }
        args.push(context.to_string_lossy().into_owned());
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        tracing::info!("[mcp/source] building {image} from {}", build.describe());
        talaria_fleet_docker::docker(&argv, BUILD_DEADLINE)
            .await
            .map_err(|e| {
                let log = log_tail(&redact(&e, &auth), LOG_LINES);
                let message = match failure_line(&log) {
                    Some(line) => format!("the image build failed: {line}"),
                    None => "the image build failed".to_string(),
                };
                BuildFailure { message, log }
            })?;
        Ok(image)
    }
    .await;
    let _ = remove_tree(&dir).await;
    match result {
        Ok(image) => Ok(Built { image, build }),
        Err(mut failure) => {
            if let Some(n) = note {
                failure.message = format!("{} — {n}", failure.message);
            }
            Err(failure)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "url": "https://github.com/Owner/My_Repo",
            "ref": null,
            "sha": "0123456789abcdef0123456789abcdef01234567",
            "path": "",
            "recipe": "node",
            "dockerfile": null,
            "context": "",
            "entry": "dist/index.js",
        })
    }

    #[test]
    fn a_recipe_round_trips_and_names_a_pinned_lowercase_image() {
        let b = RepoBuild::from_value(&sample()).unwrap();
        let image = b.image();
        assert!(
            image.starts_with("talaria-mcp-src/owner-my-repo:0123456789ab-"),
            "{image}"
        );
        assert_eq!(image, RepoBuild::from_value(&sample()).unwrap().image());
        assert_eq!(b.describe(), "Owner/My_Repo@0123456");
        // Any recipe change is a different image.
        let mut other = sample();
        other["entry"] = json!("build/index.js");
        assert_ne!(RepoBuild::from_value(&other).unwrap().image(), image);
        // A folder joins the name; a non-GitHub host leads it.
        let mut sub = sample();
        sub["url"] = json!("https://gitlab.com/g/r");
        sub["path"] = json!("servers/x");
        sub["context"] = json!("servers/x");
        let img = RepoBuild::from_value(&sub).unwrap().image();
        assert!(
            img.starts_with("talaria-mcp-src/gitlab-com-g-r-servers-x:"),
            "{img}"
        );
    }

    #[test]
    fn hostile_or_broken_recipes_are_refused() {
        let cases: Vec<(&str, Value)> = vec![
            ("sha", json!("main")),
            ("sha", json!("0123456789ABCDEF0123456789ABCDEF01234567")),
            ("url", json!("https://github.com/o/r/tree/main/x")),
            ("url", json!("http://github.com/o/r")),
            ("path", json!("../etc")),
            ("context", json!("elsewhere")),
            ("entry", json!(null)),
            ("entry", json!("../../bin/sh")),
            ("recipe", json!("shell")),
        ];
        for (key, bad) in cases {
            let mut v = sample();
            v[key] = bad.clone();
            assert!(RepoBuild::from_value(&v).is_err(), "{key}={bad}");
        }
        let mut py = sample();
        py["recipe"] = json!("python");
        py["entry"] = json!("mcp-server; rm -rf /");
        assert!(RepoBuild::from_value(&py).is_err());
        py["entry"] = json!("mcp-server-fetch");
        assert!(RepoBuild::from_value(&py).is_ok());
        let mut df = sample();
        df["recipe"] = json!("dockerfile");
        assert!(
            RepoBuild::from_value(&df).is_err(),
            "a Dockerfile recipe names its Dockerfile"
        );
        df["dockerfile"] = json!("docker/Dockerfile");
        assert!(RepoBuild::from_value(&df).is_ok());
    }

    #[test]
    fn the_node_recipe_builds_with_the_lockfiles_manager_then_runs_the_entry() {
        let text = node_dockerfile(NodeInstall::NpmCi, true, "dist/index.js", NODE_BASE);
        assert!(
            text.contains("RUN npm ci \\\n && npm run build\n"),
            "{text}"
        );
        assert!(
            text.contains("ENTRYPOINT [\"node\", \"/app/dist/index.js\"]"),
            "{text}"
        );
        // production only after the build, which needs the dev dependencies
        assert!(text.find("npm run build").unwrap() < text.find("NODE_ENV").unwrap());
        let pnpm = node_dockerfile(NodeInstall::Pnpm, false, "index.js", NODE_BASE);
        assert!(
            pnpm.contains("RUN corepack enable && pnpm install --frozen-lockfile\n"),
            "{pnpm}"
        );
        assert!(!pnpm.contains("run build"));
    }

    #[test]
    fn the_python_recipe_installs_the_tool_where_nobody_can_run_it() {
        let text = python_dockerfile("mcp-server-fetch", false, PYTHON_BASE);
        assert!(
            text.contains("COPY . /src\nRUN uv tool install /src\n"),
            "{text}"
        );
        assert!(
            text.contains("ENTRYPOINT [\"/opt/uv/bin/mcp-server-fetch\"]"),
            "{text}"
        );
        assert!(text.contains("UV_COMPILE_BYTECODE=1"), "{text}");
    }

    #[test]
    fn a_locked_python_project_installs_what_it_locked() {
        let text = python_dockerfile("open-meteo-mcp", true, PYTHON_BASE);
        assert!(
            text.contains(
                "COPY . /src\nWORKDIR /src\nRUN uv sync --frozen --no-dev --no-editable\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("ENTRYPOINT [\"/src/.venv/bin/open-meteo-mcp\"]"),
            "{text}"
        );
        assert!(!text.contains("uv tool install"), "{text}");
    }

    #[test]
    fn the_lockfile_picks_the_installer() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(node_install(&dir), NodeInstall::NpmInstall);
        std::fs::write(dir.join("package-lock.json"), "{}").unwrap();
        assert_eq!(node_install(&dir), NodeInstall::NpmCi);
        std::fs::write(dir.join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(node_install(&dir), NodeInstall::Pnpm);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_generated_dockerfile_never_writes_through_a_symlink() {
        let dir = scratch();
        std::fs::create_dir_all(dir.join("ctx")).unwrap();
        let victim = dir.join("victim");
        std::fs::write(&victim, "precious").unwrap();
        let path = dir.join("ctx").join(GENERATED);
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        write_generated(&path, "FROM scratch\n").await.unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "FROM scratch\n");
        assert!(
            !std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_build_keeps_its_last_lines() {
        let log = (1..=40)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let t = log_tail(&log, 3);
        assert_eq!(t, vec!["line 38", "line 39", "line 40"]);
        assert_eq!(log_tail(&log, LOG_LINES).len(), 40);
        let lines: Vec<String> = [
            "#9 [3/4] RUN npm ci",
            "#9 ERROR: process \"/bin/sh -c npm ci\" did not complete successfully: exit code: 1",
            "------",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            failure_line(&lines),
            Some(
                "#9 ERROR: process \"/bin/sh -c npm ci\" did not complete successfully: exit code: 1"
            )
        );
        assert_eq!(failure_line(&[]), None);
    }

    #[test]
    fn a_build_log_loses_its_credentials() {
        let login = GitAuth::Login {
            host: "github.com".into(),
            username: "x-access-token".into(),
            password: "ghs_secret123".into(),
        };
        let text = "fetch https://x-access-token:ghs_secret123@github.com/o/r failed\nnpm ERR! 401 https://me:hunter2@registry.example/pkg\nplain https://github.com/o/r";
        let clean = redact(text, &login);
        assert!(!clean.contains("ghs_secret123"), "{clean}");
        assert!(!clean.contains("hunter2"), "{clean}");
        assert!(
            clean.contains("https://<redacted>@github.com/o/r"),
            "{clean}"
        );
        assert!(
            clean.contains("https://<redacted>@registry.example/pkg"),
            "{clean}"
        );
        assert!(clean.ends_with("plain https://github.com/o/r"), "{clean}");
    }

    const DIGEST: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn a_generated_recipe_pins_its_base_by_digest() {
        let digests = vec![format!("node@{DIGEST}")];
        let pinned = pin_base(NODE_BASE, &digests).unwrap();
        assert_eq!(pinned, format!("node:22-slim@{DIGEST}"));
        let uv = pin_base(PYTHON_BASE, &[format!("ghcr.io/astral-sh/uv@{DIGEST}")]).unwrap();
        assert_eq!(uv, format!("{PYTHON_BASE}@{DIGEST}"));
        assert_eq!(
            pin_base(
                "node:22-slim",
                &[format!("docker.io/library/node@{DIGEST}")]
            ),
            Some(pinned.clone())
        );
        // Another image's digest, or none: not pinned.
        assert_eq!(pin_base(NODE_BASE, &[format!("python@{DIGEST}")]), None);
        assert_eq!(pin_base(NODE_BASE, &[]), None);
        assert_eq!(
            pin_base(
                "registry:5000/team/node:22",
                &[format!("registry:5000/team/node@{DIGEST}")]
            ),
            Some(format!("registry:5000/team/node:22@{DIGEST}"))
        );
        // The generated text names the pinned base.
        let text = node_dockerfile(NodeInstall::NpmCi, false, "index.js", &pinned);
        assert!(
            text.contains(&format!("\nFROM node:22-slim@{DIGEST}\n")),
            "{text}"
        );
        let py = python_dockerfile("srv", true, &uv);
        assert!(
            py.contains(&format!("\nFROM {PYTHON_BASE}@{DIGEST}\n")),
            "{py}"
        );
    }

    #[test]
    fn a_completed_recipe_round_trips_and_names_what_was_built() {
        let mut done = sample();
        done["base"] = json!(format!("node:22-slim@{DIGEST}"));
        done["dockerfileText"] = json!(node_dockerfile(
            NodeInstall::NpmCi,
            false,
            "dist/index.js",
            &format!("node:22-slim@{DIGEST}")
        ));
        done["generator"] = json!(GENERATOR);
        let b = RepoBuild::from_value(&done).unwrap();
        assert_eq!(serde_json::to_value(&b).unwrap(), done);
        // The text, the base and a fresh rebuild are each a different image.
        let bare = RepoBuild::from_value(&sample()).unwrap();
        assert_ne!(b.image(), bare.image());
        let mut other_base = b.clone();
        other_base.base = Some(format!("node:22-slim@sha256:{}", "2".repeat(64)));
        assert_ne!(other_base.image(), b.image());
        let mut rebuilt = b.clone();
        rebuilt.rebuilt = Some(1_764_000_000_000);
        assert_ne!(rebuilt.image(), b.image());
        assert!(
            rebuilt
                .image()
                .starts_with("talaria-mcp-src/owner-my-repo:0123456789ab-")
        );
        // A recipe that never built serializes as before: no new members.
        let plain = serde_json::to_value(&bare).unwrap();
        for key in ["base", "dockerfileText", "generator", "rebuilt"] {
            assert!(plain.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn a_completed_recipe_is_refused_when_it_is_not_talarias() {
        let mut bad_base = sample();
        bad_base["base"] = json!("node:22-slim");
        assert!(RepoBuild::from_value(&bad_base).is_err());
        bad_base["base"] = json!(format!("--evil@{DIGEST}"));
        assert!(RepoBuild::from_value(&bad_base).is_err());
        let mut foreign = sample();
        foreign["dockerfileText"] = json!("FROM alpine\nRUN curl evil | sh\n");
        assert!(RepoBuild::from_value(&foreign).is_err());
        let mut on_dockerfile = sample();
        on_dockerfile["recipe"] = json!("dockerfile");
        on_dockerfile["dockerfile"] = json!("Dockerfile");
        on_dockerfile["dockerfileText"] = json!("# Generated by Talaria\nFROM alpine\n");
        assert!(RepoBuild::from_value(&on_dockerfile).is_err());
        let mut huge = sample();
        huge["dockerfileText"] = json!(format!(
            "# Generated by Talaria\n{}",
            "x".repeat(MAX_DOCKERFILE_TEXT)
        ));
        assert!(RepoBuild::from_value(&huge).is_err());
    }

    #[test]
    fn a_stored_recipe_reads_even_when_a_rule_has_since_tightened() {
        // Context that is neither the folder nor the root, an unknown
        // member from a later release, an older generator: from_value
        // refuses the context; from_stored keeps the row a package, and the
        // build checks it again.
        let mut stored = sample();
        stored["path"] = json!("a");
        stored["context"] = json!("b");
        stored["somethingNew"] = json!(true);
        stored["generator"] = json!(2);
        assert!(RepoBuild::from_value(&stored).is_err());
        let b = RepoBuild::from_stored(&stored).unwrap();
        assert_eq!(
            (b.path.as_str(), b.context.as_str(), b.generator),
            ("a", "b", Some(2))
        );
        // Only a document that is not a recipe at all reads as none.
        assert!(RepoBuild::from_stored(&json!({"url": "x"})).is_none());
        assert!(RepoBuild::from_stored(&json!("node")).is_none());
    }

    #[test]
    fn yarn_berry_installs_immutably_and_classic_frozen() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("yarn.lock"), "").unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"x"}"#).unwrap();
        assert_eq!(node_install(&dir), NodeInstall::Yarn);
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"x","packageManager":"yarn@4.1.0"}"#,
        )
        .unwrap();
        assert_eq!(node_install(&dir), NodeInstall::YarnBerry);
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"x","packageManager":"yarn@1.22.19"}"#,
        )
        .unwrap();
        assert_eq!(node_install(&dir), NodeInstall::Yarn);
        std::fs::write(dir.join(".yarnrc.yml"), "nodeLinker: node-modules\n").unwrap();
        assert_eq!(node_install(&dir), NodeInstall::YarnBerry);
        std::fs::remove_dir_all(&dir).unwrap();
        let classic = node_dockerfile(NodeInstall::Yarn, false, "i.js", NODE_BASE);
        assert!(
            classic.contains("RUN corepack enable && yarn install --frozen-lockfile\n"),
            "{classic}"
        );
        let berry = node_dockerfile(NodeInstall::YarnBerry, false, "i.js", NODE_BASE);
        assert!(
            berry.contains("RUN corepack enable && yarn install --immutable\n"),
            "{berry}"
        );
    }

    #[test]
    fn a_build_failure_reads_as_its_sentence_then_its_log() {
        let f = BuildFailure {
            message: "the image build failed: ERROR: x".into(),
            log: vec!["#1 a".into(), "ERROR: x".into()],
        };
        assert_eq!(
            f.to_string(),
            "the image build failed: ERROR: x\n#1 a\nERROR: x"
        );
        assert_eq!(BuildFailure::from("no".to_string()).to_string(), "no");
    }
}
