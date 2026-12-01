// Building a server's image from its source, on this deployment's docker.
//
// What a row stores is the RECIPE, never a Dockerfile Talaria wrote: the
// repository, the exact commit, the folder, and which of three recipes —
// the repository's own Dockerfile, or a Node or Python container generated
// here from what the checkout declares. The image is built from a fresh
// fetch of that commit, so a rebuild (the image pruned, the deployment
// moved) produces the same server, and the tag is a function of the recipe
// alone: `talaria-mcp-src/<repo>:<commit12>-<recipe hash>`. Two rows, or two
// worktree stacks on one daemon, asking for the same recipe share one
// image.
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
use talaria_apps::git::{fetch_into, remove_tree};
use talaria_apps::lifecycle::{Credentials, auth_for};

use crate::link::{parse_link, path_ok};

/// Bumped whenever the generated Dockerfiles change, so a recipe built by an
/// older generator gets a new tag rather than reusing a stale image.
const GENERATOR: &str = "2";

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
}

fn is_sha(s: &str) -> bool {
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
        Ok(b)
    }

    /// The image this recipe builds — a function of the recipe alone.
    pub fn image(&self) -> String {
        let mut h = Sha256::new();
        for part in [
            GENERATOR,
            &self.url,
            &self.sha,
            &self.path,
            match self.recipe {
                Recipe::Dockerfile => "dockerfile",
                Recipe::Node => "node",
                Recipe::Python => "python",
            },
            self.dockerfile.as_deref().unwrap_or(""),
            &self.context,
            self.entry.as_deref().unwrap_or(""),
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
    Yarn,
    NpmInstall,
}

pub fn node_install(dir: &Path) -> NodeInstall {
    if dir.join("pnpm-lock.yaml").is_file() {
        NodeInstall::Pnpm
    } else if dir.join("yarn.lock").is_file() {
        NodeInstall::Yarn
    } else if dir.join("package-lock.json").is_file() || dir.join("npm-shrinkwrap.json").is_file() {
        NodeInstall::NpmCi
    } else {
        NodeInstall::NpmInstall
    }
}

/// The Node recipe: install with the checkout's own package manager, run its
/// `build` script when it has one (TypeScript servers ship no dist/), and
/// start the entry script with node. NODE_ENV=production only after the
/// build, which needs the dev dependencies.
pub fn node_dockerfile(install: NodeInstall, has_build: bool, entry: &str) -> String {
    let (install_cmd, run) = match install {
        NodeInstall::NpmCi => ("npm ci", "npm run"),
        NodeInstall::NpmInstall => ("npm install", "npm run"),
        NodeInstall::Pnpm => (
            "corepack enable && pnpm install --frozen-lockfile",
            "pnpm run",
        ),
        NodeInstall::Yarn => ("corepack enable && yarn install", "yarn run"),
    };
    let build = if has_build {
        format!(" \\\n && {run} build")
    } else {
        String::new()
    };
    let entry = serde_json::to_string(&format!("/app/{entry}")).unwrap_or_default();
    format!(
        "# Generated by Talaria: an MCP server built from its Node source.\n\
         FROM node:22-slim\n\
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
pub fn python_dockerfile(script: &str, locked: bool) -> String {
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
         FROM ghcr.io/astral-sh/uv:python3.12-bookworm-slim\n\
         ENV UV_TOOL_DIR=/opt/uv/tools UV_TOOL_BIN_DIR=/opt/uv/bin UV_PYTHON_INSTALL_DIR=/opt/uv/python \\\n    \
         UV_COMPILE_BYTECODE=1 UV_LINK_MODE=copy PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1\n\
         COPY . /src\n\
         {install}\n\
         ENTRYPOINT [{entry}]\n"
    )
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

/// A scratch directory under the system temp dir, unique per call.
pub(crate) fn scratch() -> PathBuf {
    std::env::temp_dir().join(format!("talaria-mcp-src-{}", uuid::Uuid::new_v4().simple()))
}

/// The last lines of a failed build — where docker says what broke.
fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Build `b`'s image unless this daemon already has it. Answers the image.
pub async fn build_image(creds: &impl Credentials, b: &RepoBuild) -> Result<String, String> {
    let _one = build_lock().lock().await;
    let image = b.image();
    if image_present(&image).await {
        return Ok(image);
    }
    let link = parse_link(&b.url, b.git_ref.as_deref())?;
    let (auth, note) = auth_for(creds, &link.src, None).await?;
    let dir = scratch();
    let result = async {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("scratch directory: {e}"))?;
        let src = dir.join("src");
        // The commit by id; a host that will not serve one by id gets the
        // ref, which must still point at it.
        let got = match fetch_into(&src, &link.src, Some(&b.sha), &auth).await {
            Ok(sha) => sha,
            Err(by_id) => fetch_into(&src, &link.src, b.git_ref.as_deref(), &auth)
                .await
                .map_err(|_| by_id)?,
        };
        if got != b.sha {
            return Err(format!(
                "{} could not be fetched at {} (the ref now points at {}); reinstall to build the current commit",
                link.src.repo,
                &b.sha[..7],
                &got[..got.len().min(7)]
            ));
        }
        // No .git in the context: a `COPY . .` has no business with it.
        let _ = remove_tree(&src.join(".git")).await;
        let context = src.join(&b.context);
        if !crate::detect::within(&src, &context) {
            return Err(format!("{} is not a folder inside {}", b.context, link.src.repo));
        }
        let dockerfile = match b.recipe {
            Recipe::Dockerfile => src.join(b.dockerfile.as_deref().unwrap_or("Dockerfile")),
            Recipe::Node | Recipe::Python => {
                let entry = b.entry.as_deref().unwrap_or_default();
                let text = match b.recipe {
                    Recipe::Node => {
                        let manifest = context.join("package.json");
                        let has_build = crate::detect::within(&src, &manifest)
                            .then_some(manifest)
                            .and_then(|m| std::fs::read_to_string(m).ok())
                            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                            .is_some_and(|p| p.pointer("/scripts/build").is_some());
                        node_dockerfile(node_install(&context), has_build, entry)
                    }
                    _ => python_dockerfile(entry, {
                        let lock = context.join("uv.lock");
                        crate::detect::within(&src, &lock) && lock.is_file()
                    }),
                };
                let path = context.join(GENERATED);
                write_generated(&path, &text)
                    .await
                    .map_err(|e| format!("writing the generated Dockerfile: {e}"))?;
                path
            }
        };
        if !crate::detect::within(&src, &dockerfile) || !dockerfile.is_file() {
            return Err(format!(
                "{} has no {} at {}",
                link.src.repo,
                b.dockerfile.as_deref().unwrap_or("Dockerfile"),
                &b.sha[..7]
            ));
        }
        let label = format!("talaria.mcp.source={}@{}", b.url, b.sha);
        let dockerfile_s = dockerfile.to_string_lossy().into_owned();
        let context_s = context.to_string_lossy().into_owned();
        tracing::info!("[mcp/source] building {image} from {}", b.describe());
        talaria_fleet_docker::docker(
            &["build", "-t", &image, "-f", &dockerfile_s, "--label", &label, &context_s],
            BUILD_DEADLINE,
        )
        .await
        .map_err(|e| format!("the image build failed:\n{}", tail(&e, 25)))?;
        Ok(image.clone())
    }
    .await;
    let _ = remove_tree(&dir).await;
    result.map_err(|e| match note {
        Some(n) => format!("{e} — {n}"),
        None => e,
    })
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
        let text = node_dockerfile(NodeInstall::NpmCi, true, "dist/index.js");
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
        let pnpm = node_dockerfile(NodeInstall::Pnpm, false, "index.js");
        assert!(
            pnpm.contains("RUN corepack enable && pnpm install --frozen-lockfile\n"),
            "{pnpm}"
        );
        assert!(!pnpm.contains("run build"));
    }

    #[test]
    fn the_python_recipe_installs_the_tool_where_nobody_can_run_it() {
        let text = python_dockerfile("mcp-server-fetch", false);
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
        let text = python_dockerfile("open-meteo-mcp", true);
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
        let t = tail(&log, 3);
        assert_eq!(t, "line 38\nline 39\nline 40");
    }
}
