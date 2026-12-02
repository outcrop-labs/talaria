// What a checkout says about how to run it — asked of the repository and of
// the registries it publishes to, never guessed from a list we keep. In
// order, the first that answers wins:
//
//   1. `server.json` — the MCP registry's own manifest, the publisher's word
//      on how the server runs (its packages, or its hosted endpoint). Read by
//      the same classifier the marketplace reads registry entries with.
//   2. A published package: package.json's name on npm, or pyproject's on
//      PyPI, whose registry page points back at THIS repository AND whose
//      provenance says it was built from it (provenance.rs). Runs as the
//      marketplace's npm/pypi packages do — no build on this deployment.
//      A package that only CLAIMS the repository (its publisher-written
//      `repository` / project URLs) is not taken on that word: anyone can
//      publish one. The source is built instead, and the package is offered
//      beside it as an alternative with that warning — never for a
//      repository read with the registered git host's login, whose private
//      name is exactly what a squatter would publish under. Only when the
//      checkout has nothing to build is the unverified package the answer,
//      marked `verified: false` for the dialog to make the admin say so.
//   3. The repository's own Dockerfile (or Containerfile), built here.
//   4. A container Talaria generates for the source: Node from package.json's
//      bin/main, Python from pyproject's console scripts.
//
// Every step that is passed over says why in `notes`, so the admin reads
// what was found, not just what was picked. Every package answer carries
// its `source` (source.rs) — where it came from, for updates to read again.

use std::path::Path;

use serde::{Serialize, Serializer};
use serde_json::Value;
use talaria_mcp_library::{LibraryPackage, LibraryServer, Tier, classify_manifest};

use crate::build::{NodeInstall, Recipe, RepoBuild, node_install, script_name_ok};
use crate::link::{RepoLink, path_ok, points_back};
use crate::provenance;
use crate::source::Source;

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

impl Serialize for How {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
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
    /// False only when `entry` is a registry package whose provenance does
    /// not show it was built from this repository (nothing else ran).
    pub verified: bool,
    /// Registry packages that name this repository without provenance,
    /// offered beside a built answer (public repositories only).
    pub alternatives: Vec<Alternative>,
    /// The repository Dockerfile's EXPOSE port, when it has one.
    pub exposes: Option<u16>,
}

/// A package the admin may choose instead of the answer, with why it was
/// not the answer.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alternative {
    pub how: How,
    /// `the npm package @o/x 1.2.0`.
    pub label: String,
    pub warning: String,
    pub entry: LibraryServer,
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
    /// npm's attestations for `name` at `version`
    /// (`/-/npm/v1/attestations/<name>@<version>`), or None.
    fn npm_attestations(
        &self,
        name: &str,
        version: &str,
    ) -> impl std::future::Future<Output = Option<Value>> + Send;
    /// PyPI's simple-API JSON for `name`: its files, each with its
    /// provenance link. None when PyPI has no such project.
    fn pypi_files(&self, name: &str) -> impl std::future::Future<Output = Option<Value>> + Send;
    /// A JSON document at an https URL a registry handed out (a PyPI
    /// provenance file), or None.
    fn fetch_json(&self, url: &str) -> impl std::future::Future<Output = Option<Value>> + Send;
}

pub struct LiveRegistries;

async fn get_json(url: &str, accept: &str) -> Option<Value> {
    if !url.starts_with("https://") {
        return None;
    }
    let res = talaria_safe_fetch::safe_fetch(
        url,
        talaria_safe_fetch::SafeFetch {
            headers: vec![("accept", accept)],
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

const JSON: &str = "application/json";

impl Registries for LiveRegistries {
    async fn npm(&self, name: &str, version: &str) -> Option<Value> {
        get_json(
            &format!(
                "https://registry.npmjs.org/{}/{version}",
                name.replace('/', "%2F")
            ),
            JSON,
        )
        .await
    }
    async fn pypi(&self, name: &str, version: Option<&str>) -> Option<Value> {
        match version {
            Some(v) => get_json(&format!("https://pypi.org/pypi/{name}/{v}/json"), JSON).await,
            None => get_json(&format!("https://pypi.org/pypi/{name}/json"), JSON).await,
        }
    }
    async fn npm_attestations(&self, name: &str, version: &str) -> Option<Value> {
        get_json(
            &format!(
                "https://registry.npmjs.org/-/npm/v1/attestations/{}@{version}",
                name.replace('/', "%2f")
            ),
            JSON,
        )
        .await
    }
    async fn pypi_files(&self, name: &str) -> Option<Value> {
        get_json(
            &format!("https://pypi.org/simple/{name}/"),
            "application/vnd.pypi.simple.v1+json",
        )
        .await
    }
    async fn fetch_json(&self, url: &str) -> Option<Value> {
        get_json(
            url,
            "application/vnd.pypi.integrity.v1+json, application/json",
        )
        .await
    }
}

/// Does npm's provenance for `name@version` say it was built from `link`'s
/// repository? Only asked when the manifest says it has an attestation.
async fn npm_verified(
    regs: &impl Registries,
    name: &str,
    version: &str,
    manifest: &Value,
    link: &RepoLink,
) -> bool {
    if manifest.pointer("/dist/attestations").is_none() || !version_ok(version) {
        return false;
    }
    let Some(doc) = regs.npm_attestations(name, version).await else {
        return false;
    };
    provenance::npm_attested_repos(&doc)
        .iter()
        .any(|r| points_back(r, link))
}

/// Does PyPI's provenance for one of `version`'s files name `link`'s
/// repository as its Trusted Publisher?
async fn pypi_verified(regs: &impl Registries, name: &str, version: &str, link: &RepoLink) -> bool {
    if !version_ok(version) {
        return false;
    }
    let Some(simple) = regs.pypi_files(name).await else {
        return false;
    };
    for url in provenance::pypi_provenance_urls(&simple, version) {
        if let Some(doc) = regs.fetch_json(&url).await
            && provenance::pypi_publisher_repos(&doc)
                .iter()
                .any(|r| points_back(r, link))
        {
            return true;
        }
    }
    false
}

/// The `source` member of every package this commit resolves to.
fn source_of(link: &RepoLink, sha: &str, how: How) -> Value {
    serde_json::to_value(Source {
        url: link.src.url.clone(),
        git_ref: link.git_ref.clone(),
        path: link.path.clone(),
        sha: sha.to_string(),
        how: how.as_str().to_string(),
    })
    .unwrap_or(Value::Null)
}

fn with_source(mut entry: LibraryServer, link: &RepoLink, sha: &str, how: How) -> LibraryServer {
    if let Some(p) = entry.package.as_mut() {
        p.source = Some(source_of(link, sha, how));
    }
    entry
}

/// The port a Dockerfile's final stage EXPOSEs first (tcp), when it names
/// one by number.
pub(crate) fn exposed_port(dockerfile: &str) -> Option<u16> {
    let joined = dockerfile.replace("\\\r\n", " ").replace("\\\n", " ");
    let lines: Vec<&str> = joined.lines().map(str::trim).collect();
    let last_stage = lines
        .iter()
        .rposition(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case("FROM"))
        })
        .unwrap_or(0);
    lines[last_stage..].iter().find_map(|line| {
        let mut words = line.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("EXPOSE") {
            return None;
        }
        words.find_map(|w| {
            let (port, proto) = w.split_once('/').unwrap_or((w, "tcp"));
            if !proto.eq_ignore_ascii_case("tcp") {
                return None;
            }
            port.parse::<u16>().ok().filter(|p| *p > 0)
        })
    })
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
        source: None,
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
/// `repo_root/link.path`. `credentialed`: the checkout was read with a
/// registered git host's login (a private repository, or one the host can
/// see) — its packages are never swapped for an unproven public one.
pub async fn detect(
    regs: &impl Registries,
    repo_root: &Path,
    link: &RepoLink,
    sha: &str,
    credentialed: bool,
) -> Result<Found, String> {
    let dir = repo_root.join(&link.path);
    if !within(repo_root, &dir) {
        return Err(format!(
            "{} is not a folder inside {}",
            link.path, link.src.repo
        ));
    }
    let mut notes: Vec<String> = Vec::new();
    let mut unverified: Vec<Alternative> = Vec::new();
    let folder_name = if link.path.is_empty() {
        link.src.name().to_string()
    } else {
        link.path
            .rsplit('/')
            .next()
            .unwrap_or(&link.path)
            .to_string()
    };
    let repo_label = if link.path.is_empty() {
        link.src.repo.clone()
    } else {
        format!("{}/{}", link.src.repo, link.path)
    };
    // One answer, with its source, and what was passed over beside it.
    let answer = |how: How,
                  entry: LibraryServer,
                  notes: Vec<String>,
                  unverified: Vec<Alternative>,
                  exposes: Option<u16>| Found {
        how,
        entry: with_source(entry, link, sha, how),
        notes,
        verified: true,
        alternatives: unverified,
        exposes,
    };

    // 1. server.json — the publisher's own manifest.
    if let Some(text) = read_small(repo_root, &dir.join("server.json")) {
        match serde_json::from_str::<Value>(&text) {
            Ok(doc) => match classify_manifest(&doc) {
                Some(entry) => {
                    return Ok(answer(How::ServerJson, entry, notes, unverified, None));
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

    // 2. A published package built from here — or one that only says so.
    let unproven = |registry: &str, name: &str| {
        if credentialed {
            format!(
                "{registry} has a package named {name} that names this repository, but nothing proves it was published from it (it carries no provenance), and a repository read with the registered git host's login is never swapped for a public package on its word — the source is built instead"
            )
        } else {
            format!(
                "{registry} has a package named {name} that names this repository, but nothing proves it was published from it (it carries no provenance): the source is built when it can be, and the package is offered beside it"
            )
        }
    };
    let warning = |registry: &str, name: &str| {
        format!(
            "Anyone can publish a package that names a repository. {registry} cannot show that {name} was published from {repo_label}: it carries no provenance. Use it only if you know who publishes it."
        )
    };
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
                    let e = entry(
                        link,
                        unscoped(name),
                        description,
                        stdio_package("npm", name, version.clone(), "", None),
                    );
                    let proven = match version.as_deref() {
                        Some(v) => npm_verified(regs, name, v, &manifest, link).await,
                        None => false,
                    };
                    if proven {
                        notes.push(format!(
                            "npm's provenance for {name} {} says it was built from this repository",
                            version.as_deref().unwrap_or_default()
                        ));
                        return Ok(answer(How::Npm, e, notes, unverified, None));
                    }
                    notes.push(unproven("npm", name));
                    if !credentialed {
                        unverified.push(Alternative {
                            how: How::Npm,
                            label: format!(
                                "the npm package {name}{}",
                                version.map(|v| format!(" {v}")).unwrap_or_default()
                            ),
                            warning: warning("npm", name),
                            entry: with_source(e, link, sha, How::Npm),
                        });
                    }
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
                    let e = entry(
                        link,
                        name,
                        description,
                        stdio_package("pypi", name, version.clone(), "", None),
                    );
                    let proven = match version.as_deref() {
                        Some(v) => pypi_verified(regs, name, v, link).await,
                        None => false,
                    };
                    if proven {
                        notes.push(format!(
                            "PyPI's provenance for {name} {} names this repository as its trusted publisher",
                            version.as_deref().unwrap_or_default()
                        ));
                        return Ok(answer(How::Pypi, e, notes, unverified, None));
                    }
                    notes.push(unproven("PyPI", name));
                    if !credentialed {
                        unverified.push(Alternative {
                            how: How::Pypi,
                            label: format!(
                                "the PyPI project {name}{}",
                                version.map(|v| format!(" {v}")).unwrap_or_default()
                            ),
                            warning: warning("PyPI", name),
                            entry: with_source(e, link, sha, How::Pypi),
                        });
                    }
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
        base: None,
        dockerfile_text: None,
        generator: None,
        rebuilt: None,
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
        let exposes = exposed_port(&text);
        if let Some(port) = exposes {
            notes.push(format!(
                "{rel} exposes port {port}: if the server speaks HTTP there rather than stdio, choose HTTP when installing"
            ));
        }
        return Ok(answer(
            How::Dockerfile,
            build_entry(
                link,
                sha,
                &folder_name,
                description,
                base(Recipe::Dockerfile, Some(rel), context, None),
            ),
            notes,
            unverified,
            exposes,
        ));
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
                if node_install(&dir) == NodeInstall::NpmInstall {
                    notes.push(
                        "there is no lockfile (package-lock.json, pnpm-lock.yaml or yarn.lock), so the dependencies resolve when the image is built — a later rebuild can pick up newer ones".into(),
                    );
                }
                return Ok(answer(
                    How::Node,
                    build_entry(
                        link,
                        sha,
                        unscoped(name),
                        description,
                        base(Recipe::Node, None, &link.path, Some(script)),
                    ),
                    notes,
                    unverified,
                    None,
                ));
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
                let lock = dir.join("uv.lock");
                if !(within(repo_root, &lock) && lock.is_file()) {
                    notes.push(
                        "there is no uv.lock, so the dependencies resolve when the image is built — a later rebuild can pick up newer ones".into(),
                    );
                }
                let title = py.name.clone().unwrap_or_else(|| folder_name.clone());
                return Ok(answer(
                    How::Python,
                    build_entry(
                        link,
                        sha,
                        &title,
                        description,
                        base(Recipe::Python, None, &link.path, Some(script)),
                    ),
                    notes,
                    unverified,
                    None,
                ));
            }
            _ => notes.push("pyproject.toml declares no console script to run".into()),
        }
    }

    // Nothing to build: a package that only names this repository is the
    // one answer left, and the admin is told so before anything installs.
    if !unverified.is_empty() {
        let first = unverified.remove(0);
        notes.insert(0, first.warning.clone());
        return Ok(Found {
            how: first.how,
            entry: first.entry,
            notes,
            verified: false,
            alternatives: unverified,
            exposes: None,
        });
    }

    let mut why = format!(
        "{repo_label} has no server.json, no npm or PyPI package built from it, no Dockerfile, and no Node or Python entry point Talaria could build",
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
        attestations: HashMap<String, Value>,
        simple: HashMap<String, Value>,
        docs: HashMap<String, Value>,
    }

    // Keyed `name@version`, `name@latest` for npm's latest and PyPI's
    // unversioned document; npm attestations by `name@version`, PyPI's
    // simple API by name, provenance documents by URL.
    impl Registries for Stub {
        async fn npm(&self, name: &str, version: &str) -> Option<Value> {
            self.npm.get(&format!("{name}@{version}")).cloned()
        }
        async fn pypi(&self, name: &str, version: Option<&str>) -> Option<Value> {
            self.pypi
                .get(&format!("{name}@{}", version.unwrap_or("latest")))
                .cloned()
        }
        async fn npm_attestations(&self, name: &str, version: &str) -> Option<Value> {
            self.attestations.get(&format!("{name}@{version}")).cloned()
        }
        async fn pypi_files(&self, name: &str) -> Option<Value> {
            self.simple.get(name).cloned()
        }
        async fn fetch_json(&self, url: &str) -> Option<Value> {
            self.docs.get(url).cloned()
        }
    }

    impl Stub {
        /// npm's manifest for `name@version` naming `repo`, with npm's
        /// provenance naming `built_from` when given.
        fn npm_release(
            &mut self,
            name: &str,
            version: &str,
            repo: &str,
            built_from: Option<&str>,
            latest: bool,
        ) {
            let mut manifest = json!({"version": version, "repository": {"url": format!("git+{repo}.git")}, "bin": "dist/index.js"});
            if let Some(from) = built_from {
                manifest["dist"] = json!({"attestations": {"url": "x", "provenance": {"predicateType": "https://slsa.dev/provenance/v1"}}});
                self.attestations.insert(
                    format!("{name}@{version}"),
                    crate::provenance::tests::npm_doc(from, SHA),
                );
            }
            self.npm
                .insert(format!("{name}@{version}"), manifest.clone());
            if latest {
                self.npm.insert(format!("{name}@latest"), manifest);
            }
        }

        /// PyPI's provenance for `name`'s `version` wheel, naming `repo`
        /// (`owner/repo` on GitHub) as its trusted publisher.
        fn pypi_provenance(&mut self, name: &str, version: &str, repo: &str) {
            let file = format!("{}-{version}-py3-none-any.whl", name.replace('-', "_"));
            let url = format!("https://pypi.org/integrity/{name}/{version}/{file}/provenance");
            let files = self
                .simple
                .entry(name.to_string())
                .or_insert_with(|| json!({"files": []}));
            files["files"]
                .as_array_mut()
                .unwrap()
                .push(json!({"filename": file, "provenance": url}));
            self.docs
                .insert(url, crate::provenance::tests::pypi_doc("GitHub", repo));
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
        detect(stub, &c.0, &link(raw), SHA, false).await
    }

    async fn found_private(
        stub: &Stub,
        files: &[(&str, &str)],
        raw: &str,
    ) -> Result<Found, String> {
        let c = Checkout::new(files);
        detect(stub, &c.0, &link(raw), SHA, true).await
    }

    fn source_of_entry(e: &LibraryServer) -> Source {
        Source::from_value(e.package.as_ref().unwrap().source.as_ref().unwrap()).unwrap()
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
        let src = Source::from_value(p.source.as_ref().unwrap()).unwrap();
        assert_eq!(
            (
                src.url.as_str(),
                src.sha.as_str(),
                src.how.as_str(),
                src.git_ref
            ),
            ("https://github.com/o/r", SHA, "server.json", None)
        );
        assert!(f.verified && f.alternatives.is_empty());
    }

    #[tokio::test]
    async fn a_tag_installs_the_release_it_declares_when_the_registry_has_it() {
        let mut stub = Stub::default();
        stub.npm_release(
            "w",
            "1.0.0",
            "https://github.com/o/r",
            Some("https://github.com/o/r"),
            false,
        );
        stub.npm_release(
            "w",
            "2.0.0",
            "https://github.com/o/r",
            Some("https://github.com/o/r"),
            true,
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
        stub.pypi_provenance("t", "2025.7.1", "o/r");
        let py =
            "[project]\nname = \"t\"\nversion = \"2025.7.1\"\n[project.scripts]\nt = \"t:main\"\n";
        let f = found(&stub, &[("pyproject.toml", py)], "o/r")
            .await
            .unwrap();
        assert_eq!(f.how, How::Pypi);
        assert!(f.verified);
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
            json!({"version":"2.0.1","repository":{"url":"git+https://github.com/o/r.git"},"bin":{"weather-mcp":"dist/index.js"},"description":"Forecasts",
                   "dist":{"attestations":{"url":"x","provenance":{"predicateType":"https://slsa.dev/provenance/v1"}}}}),
        );
        stub.attestations.insert(
            "@o/weather-mcp@2.0.1".into(),
            crate::provenance::tests::npm_doc("https://github.com/o/r", SHA),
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
        let p = f.entry.package.as_ref().unwrap();
        assert_eq!(
            (p.kind.as_str(), p.identifier.as_str(), p.version.as_deref()),
            ("npm", "@o/weather-mcp", Some("2.0.1"))
        );
        assert_eq!(f.entry.title, "weather-mcp");
        assert_eq!(f.entry.registry_name, "repo:github.com/o/r");
        assert!(f.verified && f.alternatives.is_empty());
        assert_eq!(source_of_entry(&f.entry).how, "npm");
        assert!(
            f.notes.iter().any(|n| n.contains(
                "provenance for @o/weather-mcp 2.0.1 says it was built from this repository"
            )),
            "{:?}",
            f.notes
        );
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
        stub.pypi_provenance(
            "mcp-server-fetch",
            "2026.11.27",
            "modelcontextprotocol/servers",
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
        let p = f.entry.package.as_ref().unwrap();
        assert_eq!(
            (p.kind.as_str(), p.identifier.as_str()),
            ("pypi", "mcp-server-fetch")
        );
        assert_eq!(
            f.entry.registry_name,
            "repo:github.com/modelcontextprotocol/servers/src/fetch"
        );
        let src = source_of_entry(&f.entry);
        assert_eq!(
            (src.path.as_str(), src.git_ref.as_deref(), src.how.as_str()),
            ("src/fetch", Some("main"), "pypi")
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
        // A private package is never looked up: the only note is the
        // missing lockfile's.
        assert_eq!(f.notes.len(), 1, "{:?}", f.notes);
        assert!(
            f.notes[0].starts_with("there is no lockfile"),
            "{:?}",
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
        let f = detect(&Stub::default(), &c.0, &link("o/r"), SHA, false)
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
            false,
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

    #[tokio::test]
    async fn a_package_that_only_names_this_repository_is_offered_not_installed() {
        // Points back, runnable, no provenance: the Dockerfile is built, and
        // the package rides beside it with the warning.
        let mut stub = Stub::default();
        stub.npm_release("weather", "1.0.0", "https://github.com/o/r", None, true);
        let files = [
            (
                "package.json",
                r#"{"name":"weather","version":"1.0.0","bin":"dist/index.js"}"#,
            ),
            ("Dockerfile", "FROM node\nCOPY . .\nEXPOSE 8080/tcp\n"),
        ];
        let f = found(&stub, &files, "o/r").await.unwrap();
        assert_eq!(f.how, How::Dockerfile);
        assert!(f.verified);
        assert_eq!(f.exposes, Some(8080));
        assert_eq!(f.alternatives.len(), 1);
        let alt = &f.alternatives[0];
        assert_eq!(
            (alt.how, alt.label.as_str()),
            (How::Npm, "the npm package weather 1.0.0")
        );
        assert!(alt.warning.starts_with("Anyone can publish a package that names a repository. npm cannot show that weather was published from o/r"), "{}", alt.warning);
        assert_eq!(source_of_entry(&alt.entry).how, "npm");
        assert_eq!(source_of_entry(&f.entry).how, "dockerfile");
        assert!(
            f.notes
                .iter()
                .any(|n| n.contains("nothing proves it was published from it")),
            "{:?}",
            f.notes
        );
        // Serialized as the route answers it.
        let v = serde_json::to_value(&f.alternatives).unwrap();
        assert_eq!(v[0]["how"], "npm");
        assert_eq!(v[0]["entry"]["package"]["source"]["how"], "npm");

        // Provenance from ANOTHER repository proves nothing either.
        let mut stub = Stub::default();
        stub.npm_release(
            "weather",
            "1.0.0",
            "https://github.com/o/r",
            Some("https://github.com/squatter/r"),
            true,
        );
        let f = found(&stub, &files, "o/r").await.unwrap();
        assert_eq!((f.how, f.alternatives.len()), (How::Dockerfile, 1));

        // Read with the git host's login: never offered at all.
        let mut stub = Stub::default();
        stub.npm_release("weather", "1.0.0", "https://github.com/o/r", None, true);
        let f = found_private(&stub, &files, "o/r").await.unwrap();
        assert_eq!(f.how, How::Dockerfile);
        assert!(f.alternatives.is_empty());
        assert!(
            f.notes
                .iter()
                .any(|n| n.contains("never swapped for a public package")),
            "{:?}",
            f.notes
        );
    }

    #[tokio::test]
    async fn with_nothing_to_build_an_unproven_package_is_the_answer_marked_so() {
        let mut stub = Stub::default();
        stub.pypi.insert(
            "lone@latest".into(),
            json!({"info":{"version":"1.0.0","project_urls":{"Source":"https://github.com/o/r"}}}),
        );
        // Its provenance names another repository.
        stub.pypi_provenance("lone", "1.0.0", "squatter/r");
        let py = "[project]\nname = \"lone\"\n[project.scripts]\nlone = \"lone:main\"\n";
        // A console script exists, so this builds: the package is the alternative.
        let built = found(&stub, &[("pyproject.toml", py)], "o/r")
            .await
            .unwrap();
        assert_eq!(
            (built.how, built.verified, built.alternatives.len()),
            (How::Python, true, 1)
        );
        assert!(
            built
                .notes
                .iter()
                .any(|n| n.contains("there is no uv.lock")),
            "{:?}",
            built.notes
        );
        // A package.json naming an npm package with nothing to run locally:
        // the unverified package is the answer, and says so first.
        let mut stub = Stub::default();
        stub.npm_release("lone-npm", "2.0.0", "https://github.com/o/r", None, true);
        let f = found(&stub, &[("package.json", r#"{"name":"lone-npm"}"#)], "o/r")
            .await
            .unwrap();
        assert_eq!(f.how, How::Npm);
        assert!(!f.verified);
        assert!(
            f.notes[0].starts_with("Anyone can publish"),
            "{:?}",
            f.notes
        );
        assert_eq!(source_of_entry(&f.entry).how, "npm");
        // Private: the same checkout has no answer at all.
        let err = found_private(&stub, &[("package.json", r#"{"name":"lone-npm"}"#)], "o/r")
            .await
            .err()
            .unwrap();
        assert!(err.starts_with("o/r has no server.json"), "{err}");
    }

    #[tokio::test]
    async fn a_lockfile_less_node_build_says_its_dependencies_float() {
        let f = found(
            &Stub::default(),
            &[(
                "package.json",
                r#"{"name":"x","private":true,"main":"index.js"}"#,
            )],
            "o/r",
        )
        .await
        .unwrap();
        assert!(
            f.notes.iter().any(|n| n.contains("there is no lockfile")),
            "{:?}",
            f.notes
        );
        let locked = found(
            &Stub::default(),
            &[
                (
                    "package.json",
                    r#"{"name":"x","private":true,"main":"index.js"}"#,
                ),
                ("package-lock.json", "{}"),
            ],
            "o/r",
        )
        .await
        .unwrap();
        assert!(locked.notes.is_empty(), "{:?}", locked.notes);
        let src = source_of_entry(&locked.entry);
        assert_eq!((src.how.as_str(), src.sha.as_str()), ("node", SHA));
    }

    #[test]
    fn the_final_stage_says_which_port_it_exposes() {
        assert_eq!(exposed_port("FROM node\nEXPOSE 3000\n"), Some(3000));
        assert_eq!(
            exposed_port("FROM node\nexpose 53/udp 8080/tcp\n"),
            Some(8080)
        );
        assert_eq!(exposed_port("FROM node\nEXPOSE ${PORT}\n"), None);
        assert_eq!(exposed_port("FROM node\nEXPOSE \\\n  9000\n"), Some(9000));
        // A builder stage's port is not the server's.
        assert_eq!(
            exposed_port("FROM golang AS build\nEXPOSE 6060\nFROM alpine\nCMD [\"srv\"]\n"),
            None
        );
        assert_eq!(exposed_port("FROM alpine\nCMD [\"srv\"]\n"), None);
    }
}
