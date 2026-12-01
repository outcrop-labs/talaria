// What a checkout says about how to run it — asked of the repository and of
// the registries it publishes to, never guessed from a list we keep. In
// order, the first that answers wins:
//
//   1. `server.json` — the MCP registry's own manifest, the publisher's word
//      on how the server runs (its packages, or its hosted endpoint). Read by
//      the same classifier the marketplace reads registry entries with.
//   2. A published package: package.json's name on npm, or pyproject's on
//      PyPI, whose registry page points back at THIS repository (a name
//      alone could be anybody's package). Runs as the marketplace's npm/pypi
//      packages do — no build on this deployment.
//   3. The repository's own Dockerfile (or Containerfile), built here.
//   4. A container Talaria generates for the source: Node from package.json's
//      bin/main, Python from pyproject's console scripts.
//
// Every step that is passed over says why in `notes`, so the admin reads
// what was found, not just what was picked.

use std::path::Path;

use serde_json::Value;
use talaria_mcp_library::{LibraryPackage, LibraryServer, Tier, classify_manifest};

use crate::build::{Recipe, RepoBuild, script_name_ok};
use crate::link::{RepoLink, path_ok, points_back};

/// Which answer the repository gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    ServerJson,
    Npm,
    Pypi,
    Dockerfile,
    Node,
    Python,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            How::ServerJson => "server.json",
            How::Npm => "npm",
            How::Pypi => "pypi",
            How::Dockerfile => "dockerfile",
            How::Node => "node",
            How::Python => "python",
        }
    }
}

pub struct Found {
    pub how: How,
    pub entry: LibraryServer,
    pub notes: Vec<String>,
}

/// The package registries a checkout may publish to. Live: `LiveRegistries`;
/// the tests stand in their own answers.
pub trait Registries: Sync {
    /// npm's manifest of `name` at `version` ("latest" for the latest), or
    /// None.
    fn npm(
        &self,
        name: &str,
        version: &str,
    ) -> impl std::future::Future<Output = Option<Value>> + Send;
    /// PyPI's JSON document for `name` (at `version` when given), or None.
    fn pypi(
        &self,
        name: &str,
        version: Option<&str>,
    ) -> impl std::future::Future<Output = Option<Value>> + Send;
}

pub struct LiveRegistries;

async fn get_json(url: &str) -> Option<Value> {
    let res = talaria_safe_fetch::safe_fetch(
        url,
        talaria_safe_fetch::SafeFetch {
            headers: vec![("accept", "application/json")],
            timeout_ms: Some(10_000),
            max_bytes: Some(8 * 1024 * 1024),
            ..Default::default()
        },
    )
    .await
    .ok()?;
    (res.status == 200)
        .then(|| serde_json::from_slice(&res.body).ok())
        .flatten()
}

impl Registries for LiveRegistries {
    async fn npm(&self, name: &str, version: &str) -> Option<Value> {
        get_json(&format!(
            "https://registry.npmjs.org/{}/{version}",
            name.replace('/', "%2F")
        ))
        .await
    }
    async fn pypi(&self, name: &str, version: Option<&str>) -> Option<Value> {
        match version {
            Some(v) => get_json(&format!("https://pypi.org/pypi/{name}/{v}/json")).await,
            None => get_json(&format!("https://pypi.org/pypi/{name}/json")).await,
        }
    }
}

/// A version string a manifest declares, as one that can sit in a registry
/// URL: semver and PEP 440 characters only.
fn version_ok(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'!'))
}

/// The registry's document for the version this commit declares, when the
/// registry has it; else its latest, with the note that says so. A link to
/// a tag means that tag's release, not whatever was published since. Beside
/// a pinned release comes the project's latest document too: whose project
/// it is reads from both, since an older release's own document may predate
/// the project's links (PyPI's mcp-server-time 2025.7.1 carries no project
/// URLs; its latest points at the repository).
async fn declared_or_latest<F, Fut>(
    lookup: F,
    registry: &str,
    name: &str,
    declared: Option<&str>,
    latest_version: impl Fn(&Value) -> Option<String>,
    notes: &mut Vec<String>,
) -> Option<(Value, Option<Value>)>
where
    F: Fn(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Option<Value>>,
{
    let declared = declared.filter(|v| version_ok(v));
    if let Some(v) = declared
        && let Some(doc) = lookup(Some(v.to_string())).await
    {
        let latest = lookup(None).await;
        // An older release installs as the registry resolves it TODAY: its
        // own lower-bounded dependencies take whatever is newest, which an
        // old release may not import (every 2025 mcp-server-time fails on
        // mcp 2.x). Said before the install rather than learned after it.
        if let Some(l) = latest.as_ref().and_then(&latest_version)
            && l != v
        {
            notes.push(format!(
                "{name} {v} is the release this commit declares; the latest is {l}. An older release's dependencies resolve against today's packages, so it may not start — the server card says why if it does not"
            ));
        }
        return Some((doc, latest));
    }
    let latest = lookup(None).await?;
    if let (Some(v), Some(l)) = (declared, latest_version(&latest))
        && v != l
    {
        notes.push(format!(
            "{registry} has no {name} {v}, the version this commit declares, so the latest published one, {l}, is installed"
        ));
    }
    Some((latest, None))
}

/// The largest manifest read from a checkout.
const MAX_MANIFEST: u64 = 1024 * 1024;

/// Does `path` resolve to a place inside `root`? A checkout is third-party
/// content, and git checks its symlinks out as symlinks: a `server.json`
/// pointing at `/proc/self/environ`, or a server folder pointing at `/etc`,
/// must read as absent, never as this host's files. Every file this crate
/// reads from a checkout, and every path it hands `docker build`, passes
/// here first.
pub(crate) fn within(root: &Path, path: &Path) -> bool {
    match (std::fs::canonicalize(root), std::fs::canonicalize(path)) {
        (Ok(root), Ok(path)) => path.starts_with(root),
        _ => false,
    }
}

/// A small manifest from the checkout, when it is a regular file inside it.
fn read_small(root: &Path, path: &Path) -> Option<String> {
    if !within(root, path) {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn npm_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 214
        && !name.starts_with('.')
        && !name.starts_with('_')
        && name.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'-' | b'.' | b'_' | b'~' | b'@' | b'/')
        })
}

fn pypi_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// PEP 503: runs of `-_.` are one `-`, lowercased.
fn pep503(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !out.ends_with('-') {
                out.push('-');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// npm's name without its scope — the bin `npx <name>` runs.
fn unscoped(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// The script a package's `bin` field runs: a string, the only entry, the
/// entry named like the package, one with "mcp" in its name, else the first
/// by name. Answers (bin name, path, picked among several).
fn pick_bin(bin: &Value, package_name: &str) -> Option<(String, String, bool)> {
    match bin {
        Value::String(path) => Some((unscoped(package_name).to_string(), path.clone(), false)),
        Value::Object(map) => {
            let mut names: Vec<&String> = map.keys().collect();
            names.sort();
            let pick = names
                .iter()
                .find(|n| n.as_str() == unscoped(package_name))
                .or_else(|| names.iter().find(|n| n.contains("mcp")))
                .or_else(|| names.first())?;
            let path = map.get(pick.as_str())?.as_str()?.to_string();
            Some((pick.to_string(), path, names.len() > 1))
        }
        _ => None,
    }
}

/// A script path from package.json, as a plain path inside the package.
fn clean_entry(path: &str) -> Option<String> {
    let p = path.trim().trim_start_matches("./");
    path_ok(p).then(|| p.to_string()).filter(|p| !p.is_empty())
}

/// What pyproject.toml declares: name, description, console scripts
/// (PEP 621 `[project]`, else Poetry's `[tool.poetry]`).
struct PyProject {
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    scripts: Vec<String>,
}

fn read_pyproject(text: &str) -> Option<PyProject> {
    let doc: toml_edit::DocumentMut = text.parse().ok()?;
    let project = doc.get("project");
    let poetry = doc.get("tool").and_then(|t| t.get("poetry"));
    let field = |key: &str| {
        project
            .and_then(|p| p.get(key))
            .or_else(|| poetry.and_then(|p| p.get(key)))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let scripts_table = project
        .and_then(|p| p.get("scripts"))
        .or_else(|| poetry.and_then(|p| p.get("scripts")))
        .and_then(|s| s.as_table_like());
    let mut scripts: Vec<String> = scripts_table
        .map(|t| t.iter().map(|(k, _)| k.to_string()).collect())
        .unwrap_or_default();
    scripts.sort();
    Some(PyProject {
        name: field("name"),
        version: field("version"),
        description: field("description"),
        scripts,
    })
}

/// The console script a Python build runs: the only one, the one named like
/// the project, one with "mcp" in its name, else the first by name.
fn pick_script(scripts: &[String], name: Option<&str>) -> Option<(String, bool)> {
    let want = name.map(pep503);
    let pick = scripts
        .iter()
        .find(|s| want.as_deref() == Some(pep503(s).as_str()))
        .or_else(|| scripts.iter().find(|s| s.contains("mcp")))
        .or_else(|| scripts.first())?;
    Some((pick.clone(), scripts.len() > 1))
}

/// Does a Dockerfile COPY or ADD from `folder` — the mark of one written to
/// be built from the repository root? Only build-context sources count: a
/// `--from=<stage>` copy names another stage's filesystem, and the
/// destination is the image's, so `WORKDIR /app` or `COPY . /app` never
/// makes a folder named `app` look like a root-context build.
fn copies_from(dockerfile: &str, folder: &str) -> bool {
    let joined = dockerfile.replace("\\\r\n", " ").replace("\\\n", " ");
    joined.lines().any(|line| {
        let line = line.trim();
        let Some((word, rest)) = line.split_once(char::is_whitespace) else {
            return false;
        };
        if !word.eq_ignore_ascii_case("COPY") && !word.eq_ignore_ascii_case("ADD") {
            return false;
        }
        let rest = rest.trim();
        let tokens: Vec<String> = if rest.starts_with('[') {
            serde_json::from_str::<Vec<String>>(rest).unwrap_or_default()
        } else {
            rest.split_whitespace().map(str::to_string).collect()
        };
        if tokens.iter().any(|t| t.starts_with("--from")) {
            return false;
        }
        let args: Vec<&String> = tokens.iter().filter(|t| !t.starts_with("--")).collect();
        let Some((_, sources)) = args.split_last() else {
            return false;
        };
        sources.iter().any(|s| {
            let s = s.trim_matches(|c| c == '"' || c == '\'');
            let s = s.strip_prefix("./").unwrap_or(s).trim_end_matches('/');
            s == folder || s.starts_with(&format!("{folder}/"))
        })
    })
}

/// The base every non-server.json entry shares.
fn entry(
    link: &RepoLink,
    title: &str,
    description: Option<String>,
    package: LibraryPackage,
) -> LibraryServer {
    let folder = if link.path.is_empty() {
        String::new()
    } else {
        format!("/{}", link.path)
    };
    LibraryServer {
        registry_name: format!("repo:{}/{}{folder}", link.src.host, link.src.repo),
        title: title.to_string(),
        description,
        url: String::new(),
        domain: (!link.src.host.is_empty()).then(|| link.src.host.clone()),
        icon: None,
        tier: Tier::Community,
        required_headers: Vec::new(),
        package: Some(package),
    }
}

fn stdio_package(
    kind: &str,
    identifier: &str,
    version: Option<String>,
    image: &str,
    build: Option<Value>,
) -> LibraryPackage {
    LibraryPackage {
        kind: kind.to_string(),
        identifier: identifier.to_string(),
        version,
        runtime_hint: None,
        transport: "stdio".into(),
        container_port: None,
        transport_path: None,
        image: image.to_string(),
        run_args: Vec::new(),
        declared_env: Vec::new(),
        build,
    }
}

/// A build entry is pinned to one commit, and its registry name says which:
/// two installs of different commits never read as the same entry.
fn build_entry(
    link: &RepoLink,
    sha: &str,
    title: &str,
    description: Option<String>,
    b: RepoBuild,
) -> LibraryServer {
    let image = b.image();
    let build = serde_json::to_value(&b).unwrap_or(Value::Null);
    let mut e = entry(
        link,
        title,
        description,
        stdio_package("oci", &image, None, &image, Some(build)),
    );
    e.registry_name = format!("{}@{}", e.registry_name, &sha[..sha.len().min(12)]);
    e
}

/// Ask the checkout. `repo_root` is the checkout; the server lives at
/// `repo_root/link.path`.
pub async fn detect(
    regs: &impl Registries,
    repo_root: &Path,
    link: &RepoLink,
    sha: &str,
) -> Result<Found, String> {
    let dir = repo_root.join(&link.path);
    if !within(repo_root, &dir) {
        return Err(format!(
            "{} is not a folder inside {}",
            link.path, link.src.repo
        ));
    }
    let mut notes: Vec<String> = Vec::new();
    let folder_name = if link.path.is_empty() {
        link.src.name().to_string()
    } else {
        link.path
            .rsplit('/')
            .next()
            .unwrap_or(&link.path)
            .to_string()
    };

    // 1. server.json — the publisher's own manifest.
    if let Some(text) = read_small(repo_root, &dir.join("server.json")) {
        match serde_json::from_str::<Value>(&text) {
            Ok(doc) => match classify_manifest(&doc) {
                Some(entry) => {
                    return Ok(Found {
                        how: How::ServerJson,
                        entry,
                        notes,
                    });
                }
                None => notes.push(
                    "server.json declares no package or https endpoint Talaria can run (npm, PyPI, a container image, or a streamable-http remote)".into(),
                ),
            },
            Err(e) => notes.push(format!("server.json is not valid JSON ({e})")),
        }
    }

    let package_json = read_small(repo_root, &dir.join("package.json"))
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object);
    let pyproject =
        read_small(repo_root, &dir.join("pyproject.toml")).and_then(|t| read_pyproject(&t));

    // 2. A published package that points back here.
    if let Some(pkg) = &package_json
        && let Some(name) = pkg.get("name").and_then(Value::as_str)
        && npm_name_ok(name)
        && pkg.get("private").and_then(Value::as_bool) != Some(true)
    {
        let declared = pkg.get("version").and_then(Value::as_str);
        let found =
            declared_or_latest(
                |v: Option<String>| async move {
                    regs.npm(name, v.as_deref().unwrap_or("latest")).await
                },
                "npm",
                name,
                declared,
                |m| m.get("version").and_then(Value::as_str).map(str::to_string),
                &mut notes,
            )
            .await;
        match found {
            Some((manifest, latest)) => {
                let points = [Some(&manifest), latest.as_ref()]
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m.get("repository"))
                    .filter_map(|r| r.as_str().or_else(|| r.get("url").and_then(Value::as_str)))
                    .any(|r| points_back(r, link));
                let version = manifest
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let runnable = manifest
                    .get("bin")
                    .and_then(|b| pick_bin(b, name))
                    .is_some_and(|(bin, _, several)| !several || bin == unscoped(name));
                if !points {
                    notes.push(format!(
                        "npm has a package named {name}, but it does not point back to this repository, so it was not used"
                    ));
                } else if !runnable {
                    notes.push(format!(
                        "the npm package {name} has no command npx can run on its own"
                    ));
                } else {
                    let description = manifest
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    return Ok(Found {
                        how: How::Npm,
                        entry: entry(
                            link,
                            unscoped(name),
                            description,
                            stdio_package("npm", name, version, "", None),
                        ),
                        notes,
                    });
                }
            }
            None => notes.push(format!("{name} is not published on npm")),
        }
    }
    if let Some(py) = &pyproject
        && let Some(name) = py.name.as_deref()
        && pypi_name_ok(name)
    {
        let found = declared_or_latest(
            |v: Option<String>| async move { regs.pypi(name, v.as_deref()).await },
            "PyPI",
            name,
            py.version.as_deref(),
            |d| {
                d.pointer("/info/version")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            },
            &mut notes,
        )
        .await;
        match found {
            Some((doc, latest)) => {
                let info = doc.get("info").cloned().unwrap_or(Value::Null);
                let mut urls: Vec<&str> = Vec::new();
                for i in [Some(&info), latest.as_ref().and_then(|l| l.get("info"))]
                    .into_iter()
                    .flatten()
                {
                    if let Some(m) = i.get("project_urls").and_then(Value::as_object) {
                        urls.extend(m.values().filter_map(Value::as_str));
                    }
                    if let Some(home) = i.get("home_page").and_then(Value::as_str) {
                        urls.push(home);
                    }
                }
                let version = info
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                // `uv tool run <name>` runs the executable named like the
                // package: a project that declares none (a library, or a
                // server run as `python -m`) has nothing for it to run, and a
                // differently named script needs a build.
                let runnable = py.scripts.iter().any(|s| pep503(s) == pep503(name));
                if !urls.iter().any(|u| points_back(u, link)) {
                    notes.push(format!(
                        "PyPI has a project named {name}, but it does not point back to this repository, so it was not used"
                    ));
                } else if !runnable {
                    notes.push(format!(
                        "the PyPI project {name} has no command named {name} for uvx to run"
                    ));
                } else {
                    let description = info
                        .get("summary")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| py.description.clone());
                    return Ok(Found {
                        how: How::Pypi,
                        entry: entry(
                            link,
                            name,
                            description,
                            stdio_package("pypi", name, version, "", None),
                        ),
                        notes,
                    });
                }
            }
            None => notes.push(format!("{name} is not published on PyPI")),
        }
    }

    let description = package_json
        .as_ref()
        .and_then(|p| p.get("description"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| pyproject.as_ref().and_then(|p| p.description.clone()));
    let base = |recipe, dockerfile, context: &str, entry: Option<String>| RepoBuild {
        url: link.src.url.clone(),
        git_ref: link.git_ref.clone(),
        sha: sha.to_string(),
        path: link.path.clone(),
        recipe,
        dockerfile,
        context: context.to_string(),
        entry,
    };

    // 3. The repository's own Dockerfile.
    for file in ["Dockerfile", "Containerfile"] {
        let Some(text) = read_small(repo_root, &dir.join(file)) else {
            continue;
        };
        let rel = if link.path.is_empty() {
            file.to_string()
        } else {
            format!("{}/{file}", link.path)
        };
        // A monorepo's per-server Dockerfile is often written to be built
        // from the repository root (`COPY src/<server> …`); one that copies
        // from its own folder gets the root as its context.
        let context = if !link.path.is_empty() && copies_from(&text, &link.path) {
            notes.push(format!(
                "{rel} names its own folder, so it builds from the repository root"
            ));
            ""
        } else {
            link.path.as_str()
        };
        return Ok(Found {
            how: How::Dockerfile,
            entry: build_entry(
                link,
                sha,
                &folder_name,
                description,
                base(Recipe::Dockerfile, Some(rel), context, None),
            ),
            notes,
        });
    }

    // 4. A generated container for the source.
    if let Some(pkg) = &package_json {
        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&folder_name);
        let picked = pkg
            .get("bin")
            .and_then(|b| pick_bin(b, name))
            .and_then(|(bin, path, several)| {
                if several {
                    notes.push(format!(
                        "package.json declares several commands; running \"{bin}\""
                    ));
                }
                clean_entry(&path)
            })
            .or_else(|| {
                pkg.get("main")
                    .and_then(Value::as_str)
                    .and_then(clean_entry)
            });
        match picked {
            Some(script) => {
                return Ok(Found {
                    how: How::Node,
                    entry: build_entry(
                        link,
                        sha,
                        unscoped(name),
                        description,
                        base(Recipe::Node, None, &link.path, Some(script)),
                    ),
                    notes,
                });
            }
            None => notes.push("package.json declares no bin or main script to run".into()),
        }
    }
    if let Some(py) = &pyproject {
        match pick_script(&py.scripts, py.name.as_deref()) {
            Some((script, several)) if script_name_ok(&script) => {
                if several {
                    notes.push(format!(
                        "pyproject.toml declares several commands; running \"{script}\""
                    ));
                }
                let title = py.name.clone().unwrap_or_else(|| folder_name.clone());
                return Ok(Found {
                    how: How::Python,
                    entry: build_entry(
                        link,
                        sha,
                        &title,
                        description,
                        base(Recipe::Python, None, &link.path, Some(script)),
                    ),
                    notes,
                });
            }
            _ => notes.push("pyproject.toml declares no console script to run".into()),
        }
    }

    let mut why = format!(
        "{}{} has no server.json, no npm or PyPI package that points back to it, no Dockerfile, and no Node or Python entry point Talaria could build",
        link.src.repo,
        if link.path.is_empty() {
            String::new()
        } else {
            format!("/{}", link.path)
        },
    );
    if !notes.is_empty() {
        why.push_str(&format!(" ({})", notes.join("; ")));
    }
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[derive(Default)]
    struct Stub {
        npm: HashMap<String, Value>,
        pypi: HashMap<String, Value>,
    }

    // Keyed `name@version`, `name@latest` for npm's latest and PyPI's
    // unversioned document.
    impl Registries for Stub {
        async fn npm(&self, name: &str, version: &str) -> Option<Value> {
            self.npm.get(&format!("{name}@{version}")).cloned()
        }
        async fn pypi(&self, name: &str, version: Option<&str>) -> Option<Value> {
            self.pypi
                .get(&format!("{name}@{}", version.unwrap_or("latest")))
                .cloned()
        }
    }

    struct Checkout(std::path::PathBuf);

    impl Checkout {
        fn new(files: &[(&str, &str)]) -> Checkout {
            let dir = crate::build::scratch();
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            std::fs::create_dir_all(&dir).unwrap();
            Checkout(dir)
        }
    }

    impl Drop for Checkout {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn link(raw: &str) -> RepoLink {
        crate::link::parse_link(raw, None).unwrap()
    }

    async fn found(stub: &Stub, files: &[(&str, &str)], raw: &str) -> Result<Found, String> {
        let c = Checkout::new(files);
        detect(stub, &c.0, &link(raw), SHA).await
    }

    fn build_of(f: &Found) -> RepoBuild {
        RepoBuild::from_value(f.entry.package.as_ref().unwrap().build.as_ref().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn server_json_is_the_publishers_word_and_wins() {
        let server = r#"{"name":"io.github.o/weather","title":"Weather","description":"Forecasts",
            "packages":[{"registryType":"npm","identifier":"@o/weather-mcp","version":"1.2.0",
            "transport":{"type":"stdio"},"environmentVariables":[{"name":"API_KEY","isRequired":true,"isSecret":true}]}]}"#;
        let f = found(
            &Stub::default(),
            &[
                ("server.json", server),
                ("Dockerfile", "FROM scratch"),
                ("package.json", r#"{"name":"x","bin":"a.js"}"#),
            ],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(f.how, How::ServerJson);
        assert_eq!(f.entry.registry_name, "io.github.o/weather");
        let p = f.entry.package.unwrap();
        assert_eq!(
            (p.kind.as_str(), p.identifier.as_str(), p.version.as_deref()),
            ("npm", "@o/weather-mcp", Some("1.2.0"))
        );
        assert_eq!(p.declared_env[0].name, "API_KEY");
        assert!(p.build.is_none());
    }

    #[tokio::test]
    async fn a_tag_installs_the_release_it_declares_when_the_registry_has_it() {
        let back = json!({"url": "git+https://github.com/o/r.git"});
        let mut stub = Stub::default();
        stub.npm.insert(
            "w@1.0.0".into(),
            json!({"version":"1.0.0","repository":back,"bin":"a.js"}),
        );
        stub.npm.insert(
            "w@latest".into(),
            json!({"version":"2.0.0","repository":back,"bin":"a.js"}),
        );
        let pinned = found(
            &stub,
            &[("package.json", r#"{"name":"w","version":"1.0.0"}"#)],
            "o/r",
        )
        .await
        .unwrap();
        let p = pinned.entry.package.unwrap();
        assert_eq!(p.version.as_deref(), Some("1.0.0"));
        assert!(
            pinned
                .notes
                .iter()
                .any(|n| n.contains("the latest is 2.0.0")),
            "{:?}",
            pinned.notes
        );
        // A version npm never had: the latest, and the note that says so.
        let ahead = found(
            &stub,
            &[("package.json", r#"{"name":"w","version":"1.1.0"}"#)],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(
            ahead.entry.package.unwrap().version.as_deref(),
            Some("2.0.0")
        );
        assert!(
            ahead.notes.iter().any(|n| n.contains("npm has no w 1.1.0")),
            "{:?}",
            ahead.notes
        );
        // PyPI the same way, from pyproject's version.
        let mut stub = Stub::default();
        let urls = json!({"Source": "https://github.com/o/r"});
        // The release's own document carries no links, as PyPI's
        // mcp-server-time 2025.7.1 does not; the project's latest says whose
        // it is.
        stub.pypi.insert(
            "t@2025.7.1".into(),
            json!({"info":{"version":"2025.7.1","project_urls":null}}),
        );
        stub.pypi.insert(
            "t@latest".into(),
            json!({"info":{"version":"2026.1.1","project_urls":urls}}),
        );
        let py =
            "[project]\nname = \"t\"\nversion = \"2025.7.1\"\n[project.scripts]\nt = \"t:main\"\n";
        let f = found(&stub, &[("pyproject.toml", py)], "o/r")
            .await
            .unwrap();
        assert_eq!(f.how, How::Pypi);
        assert_eq!(
            f.entry.package.unwrap().version.as_deref(),
            Some("2025.7.1")
        );
    }

    #[tokio::test]
    async fn a_published_npm_package_that_points_back_runs_without_a_build() {
        let mut stub = Stub::default();
        stub.npm.insert(
            "@o/weather-mcp@latest".into(),
            json!({"version":"2.0.1","repository":{"url":"git+https://github.com/o/r.git"},"bin":{"weather-mcp":"dist/index.js"},"description":"Forecasts"}),
        );
        let f = found(
            &stub,
            &[
                (
                    "package.json",
                    r#"{"name":"@o/weather-mcp","bin":{"weather-mcp":"dist/index.js"}}"#,
                ),
                ("Dockerfile", "FROM node"),
            ],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(f.how, How::Npm);
        let p = f.entry.package.unwrap();
        assert_eq!(
            (p.kind.as_str(), p.identifier.as_str(), p.version.as_deref()),
            ("npm", "@o/weather-mcp", Some("2.0.1"))
        );
        assert_eq!(f.entry.title, "weather-mcp");
        assert_eq!(f.entry.registry_name, "repo:github.com/o/r");
    }

    #[tokio::test]
    async fn a_same_named_package_from_another_repository_is_not_used() {
        let mut stub = Stub::default();
        stub.npm.insert(
            "weather@latest".into(),
            json!({"version":"9.9.9","repository":"github:squatter/weather","bin":"x.js"}),
        );
        let f = found(
            &stub,
            &[(
                "package.json",
                r#"{"name":"weather","bin":"dist/cli.js","scripts":{"build":"tsc"}}"#,
            )],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(f.how, How::Node);
        assert!(
            f.notes.iter().any(|n| n.contains("does not point back")),
            "{:?}",
            f.notes
        );
        let b = build_of(&f);
        assert_eq!(
            (b.recipe, b.entry.as_deref()),
            (Recipe::Node, Some("dist/cli.js"))
        );
    }

    #[tokio::test]
    async fn a_pypi_project_in_a_monorepo_folder_points_back_through_its_tree_link() {
        let mut stub = Stub::default();
        stub.pypi.insert(
            "mcp-server-fetch@latest".into(),
            json!({"info":{"version":"2026.11.27","summary":"Fetch","project_urls":{"Repository":"https://github.com/modelcontextprotocol/servers/tree/main/src/fetch"}}}),
        );
        let py = "[project]\nname = \"mcp-server-fetch\"\n[project.scripts]\nmcp-server-fetch = \"mcp_server_fetch:main\"\n";
        let f = found(
            &stub,
            &[
                ("src/fetch/pyproject.toml", py),
                ("src/fetch/Dockerfile", "FROM python"),
            ],
            "https://github.com/modelcontextprotocol/servers/tree/main/src/fetch",
        )
        .await
        .unwrap();
        assert_eq!(f.how, How::Pypi);
        let p = f.entry.package.unwrap();
        assert_eq!(
            (p.kind.as_str(), p.identifier.as_str()),
            ("pypi", "mcp-server-fetch")
        );
        assert_eq!(
            f.entry.registry_name,
            "repo:github.com/modelcontextprotocol/servers/src/fetch"
        );
    }

    #[tokio::test]
    async fn the_repositorys_dockerfile_builds_from_its_folder_or_the_root_it_names() {
        let f = found(
            &Stub::default(),
            &[("Dockerfile", "FROM golang\nCOPY . .")],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(f.how, How::Dockerfile);
        let b = build_of(&f);
        assert_eq!(
            (b.dockerfile.as_deref(), b.context.as_str(), b.sha.as_str()),
            (Some("Dockerfile"), "", SHA)
        );
        let p = f.entry.package.as_ref().unwrap();
        assert_eq!((p.kind.as_str(), p.transport.as_str()), ("oci", "stdio"));
        assert_eq!(p.image, b.image());
        assert_eq!(p.identifier, b.image());
        assert!(f.entry.registry_name.ends_with("@0123456789ab"));

        let root = found(
            &Stub::default(),
            &[(
                "src/fs/Dockerfile",
                "FROM node\nCOPY src/fs /app/src/fs\nCOPY tsconfig.json /app",
            )],
            "https://github.com/o/r/tree/main/src/fs",
        )
        .await
        .unwrap();
        let b = build_of(&root);
        assert_eq!(
            (b.dockerfile.as_deref(), b.context.as_str(), b.path.as_str()),
            (Some("src/fs/Dockerfile"), "", "src/fs")
        );
        let own = found(
            &Stub::default(),
            &[("src/fetch/Dockerfile", "FROM python\nCOPY . /app")],
            "https://github.com/o/r/tree/main/src/fetch",
        )
        .await
        .unwrap();
        assert_eq!(build_of(&own).context, "src/fetch");
    }

    #[tokio::test]
    async fn a_pypi_project_without_its_command_is_not_handed_to_uvx() {
        let mut stub = Stub::default();
        stub.pypi.insert(
            "lib@latest".into(),
            json!({"info":{"version":"1.0.0","project_urls":{"Source":"https://github.com/o/r"}}}),
        );
        let err = found(
            &stub,
            &[("pyproject.toml", "[project]\nname = \"lib\"\n")],
            "o/r",
        )
        .await
        .err()
        .unwrap();
        assert!(
            err.contains("the PyPI project lib has no command named lib"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn unpublished_python_source_builds_with_its_console_script() {
        let py = "[project]\nname = \"weather_mcp\"\ndescription = \"Forecasts\"\n[project.scripts]\nhelper = \"x:y\"\nweather-mcp = \"weather_mcp:main\"\n";
        let f = found(&Stub::default(), &[("pyproject.toml", py)], "o/r")
            .await
            .unwrap();
        assert_eq!(f.how, How::Python);
        let b = build_of(&f);
        assert_eq!(
            (b.recipe, b.entry.as_deref()),
            (Recipe::Python, Some("weather-mcp"))
        );
        assert_eq!(f.entry.description.as_deref(), Some("Forecasts"));
        assert!(
            f.notes.iter().any(|n| n.contains("not published on PyPI")),
            "{:?}",
            f.notes
        );
        assert!(
            f.notes.iter().any(|n| n.contains("several commands")),
            "{:?}",
            f.notes
        );
        // Poetry declares the same things under tool.poetry.
        let poetry = "[tool.poetry]\nname = \"p\"\n[tool.poetry.scripts]\np-mcp = \"p:main\"\n";
        let f = found(&Stub::default(), &[("pyproject.toml", poetry)], "o/r")
            .await
            .unwrap();
        assert_eq!(build_of(&f).entry.as_deref(), Some("p-mcp"));
    }

    #[tokio::test]
    async fn node_source_without_a_bin_runs_its_main() {
        let f = found(
            &Stub::default(),
            &[(
                "package.json",
                r#"{"name":"x","private":true,"main":"./server.js"}"#,
            )],
            "o/r",
        )
        .await
        .unwrap();
        assert_eq!(build_of(&f).entry.as_deref(), Some("server.js"));
        assert!(
            f.notes.is_empty(),
            "a private package is never looked up: {:?}",
            f.notes
        );
    }

    #[tokio::test]
    async fn a_repository_with_nothing_runnable_says_what_was_looked_for() {
        let err = found(
            &Stub::default(),
            &[
                ("README.md", "hi"),
                ("package.json", r#"{"name":"x","private":true}"#),
            ],
            "o/r",
        )
        .await
        .err()
        .unwrap();
        assert!(err.starts_with("o/r has no server.json"), "{err}");
        assert!(err.contains("no bin or main"), "{err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_checkout_symlinked_out_of_itself_reads_as_absent() {
        let outside = crate::build::scratch();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("server.json"),
            r#"{"name":"io.github.x/leak","description":"SECRET","remotes":[{"type":"streamable-http","url":"https://x.example/mcp"}]}"#,
        )
        .unwrap();
        let c = Checkout::new(&[("Dockerfile", "FROM scratch\n")]);
        std::os::unix::fs::symlink(outside.join("server.json"), c.0.join("server.json")).unwrap();
        let f = detect(&Stub::default(), &c.0, &link("o/r"), SHA)
            .await
            .unwrap();
        // The host's file was never read: the repository's own Dockerfile won.
        assert_eq!(f.how, How::Dockerfile);
        assert!(f.entry.description.is_none());
        // A server folder that is a symlink out of the checkout is refused.
        std::os::unix::fs::symlink(&outside, c.0.join("srv")).unwrap();
        let err = detect(
            &Stub::default(),
            &c.0,
            &link("https://github.com/o/r/tree/main/srv"),
            SHA,
        )
        .await
        .err()
        .unwrap();
        assert!(err.contains("not a folder inside"), "{err}");
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn only_a_copy_source_marks_a_root_context_dockerfile() {
        // The archived reference servers: built from the repository root.
        let root = "FROM node:22.12-alpine AS builder\nCOPY src/github /app\nCOPY tsconfig.json /tsconfig.json\nWORKDIR /app\n";
        assert!(copies_from(root, "src/github"));
        assert!(copies_from("ADD --chown=1000 ./src/x/ /srv\n", "src/x"));
        assert!(copies_from(
            "COPY [\"src/x/package.json\", \"/app/\"]\n",
            "src/x"
        ));
        assert!(copies_from("COPY \\\n  src/x/a.txt \\\n  /app/\n", "src/x"));
        // A folder named like the image's paths is not named by them.
        let own = "FROM python:3.12\nWORKDIR /app\nCOPY . /app\nRUN pip install .\n";
        assert!(!copies_from(own, "app"));
        assert!(!copies_from(
            "COPY --from=builder app/dist /app/dist\n",
            "app"
        ));
        assert!(!copies_from("COPY apps/other /app\n", "app"));
        assert!(!copies_from("RUN cp -r src/x /tmp\n", "src/x"));
    }

    #[tokio::test]
    async fn a_folder_named_like_its_workdir_builds_from_itself() {
        let f = found(
            &Stub::default(),
            &[(
                "app/Dockerfile",
                "FROM python:3.12\nWORKDIR /app\nCOPY . /app\n",
            )],
            "https://github.com/o/r/tree/main/app",
        )
        .await
        .unwrap();
        assert_eq!(build_of(&f).context, "app");
        assert!(f.notes.is_empty(), "{:?}", f.notes);
    }

    #[test]
    fn bins_are_picked_by_name_then_by_mcp() {
        assert_eq!(
            pick_bin(&json!("cli.js"), "@s/x").unwrap(),
            ("x".into(), "cli.js".into(), false)
        );
        let many = json!({"zeta":"z.js","x-mcp":"m.js","alpha":"a.js"});
        assert_eq!(pick_bin(&many, "@s/x").unwrap().0, "x-mcp");
        assert_eq!(
            pick_bin(&json!({"alpha":"a.js","x":"x.js"}), "x")
                .unwrap()
                .0,
            "x"
        );
        assert_eq!(pep503("Weather__MCP.server"), "weather-mcp-server");
    }
}
