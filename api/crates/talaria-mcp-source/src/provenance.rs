// Where a published package says it was built — read from what the registry
// itself verified at publish time, never from fields the publisher writes.
//
// A package's `repository` (npm) or `project_urls` (PyPI) is whatever its
// publisher typed: anyone can publish `billing-mcp` naming a private
// repository's URL, and a resolver that believed it would run a stranger's
// package with the org's credentials (dependency confusion). Provenance is
// different: npm accepts a provenance attestation only from the CI run that
// built the package, and PyPI records a Trusted Publisher's repository only
// for an upload its OIDC token vouched for. Both registries checked the
// signature on publish; this module reads the record they keep.
//
//   npm:  GET registry.npmjs.org/-/npm/v1/attestations/<name>@<version> →
//         the SLSA v1 statement's buildDefinition names the workflow's
//         repository and the source commit it resolved.
//   PyPI: the simple API (application/vnd.pypi.simple.v1+json) lists each
//         file's `provenance` URL → its `attestation_bundles[].publisher`
//         names the Trusted Publisher's repository.

use base64::Engine as _;
use serde_json::Value;

const SLSA_V1: &str = "https://slsa.dev/provenance/v1";

/// The repositories npm's SLSA provenance for one version names: the
/// building workflow's repository, and each resolved source dependency
/// (`git+https://github.com/o/r@refs/tags/v1` read as its repository).
pub(crate) fn npm_attested_repos(doc: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let attestations = doc
        .get("attestations")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for a in attestations {
        if a.get("predicateType").and_then(Value::as_str) != Some(SLSA_V1) {
            continue;
        }
        let Some(payload) = a
            .pointer("/bundle/dsseEnvelope/payload")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload) else {
            continue;
        };
        let Ok(statement) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let Some(def) = statement.pointer("/predicate/buildDefinition") else {
            continue;
        };
        if let Some(repo) = def
            .pointer("/externalParameters/workflow/repository")
            .and_then(Value::as_str)
        {
            out.push(repo.to_string());
        }
        let deps = def
            .get("resolvedDependencies")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for dep in deps {
            if let Some(uri) = dep.get("uri").and_then(Value::as_str) {
                out.push(without_revision(uri).to_string());
            }
        }
    }
    out
}

/// `git+https://host/o/r@refs/tags/v1` → `git+https://host/o/r`. Only a
/// trailing revision is cut — an `@` in a user part (`git@host`) is kept.
fn without_revision(uri: &str) -> &str {
    uri.rsplit_once('@')
        .filter(|(_, rev)| {
            rev.starts_with("refs/")
                || (!rev.is_empty() && rev.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .map(|(repo, _)| repo)
        .unwrap_or(uri)
}

/// The provenance URLs PyPI's simple API lists for `version`'s files.
pub(crate) fn pypi_provenance_urls(simple: &Value, version: &str) -> Vec<String> {
    let files = simple
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let wheel = format!("-{version}-");
    let sdists = [format!("-{version}.tar.gz"), format!("-{version}.zip")];
    files
        .iter()
        .filter(|f| {
            f.get("filename")
                .and_then(Value::as_str)
                .is_some_and(|name| {
                    name.contains(&wheel) || sdists.iter().any(|s| name.ends_with(s.as_str()))
                })
        })
        .filter_map(|f| f.get("provenance").and_then(Value::as_str))
        .filter(|u| u.starts_with("https://pypi.org/integrity/"))
        .map(str::to_string)
        .collect()
}

/// The repositories a PyPI provenance document's Trusted Publishers name,
/// as URLs `points_back` reads.
pub(crate) fn pypi_publisher_repos(doc: &Value) -> Vec<String> {
    let bundles = doc
        .get("attestation_bundles")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    bundles
        .iter()
        .filter_map(|b| {
            let publisher = b.get("publisher")?;
            let kind = publisher.get("kind").and_then(Value::as_str)?;
            let repo = publisher.get("repository").and_then(Value::as_str)?;
            let host = match kind.to_ascii_lowercase().as_str() {
                "github" => "github.com",
                "gitlab" => "gitlab.com",
                _ => return None,
            };
            Some(format!("https://{host}/{}", repo.trim_matches('/')))
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine as _;
    use serde_json::json;

    /// npm's attestations document for one version, shaped as the registry
    /// answers it (two attestations: npm's publish one, then SLSA v1).
    pub(crate) fn npm_doc(repository: &str, commit: &str) -> Value {
        let statement = json!({
            "_type": "https://in-toto.io/Statement/v1",
            "subject": [{"name": "pkg:npm/%40o/x@1.0.0"}],
            "predicateType": SLSA_V1,
            "predicate": {
                "buildDefinition": {
                    "buildType": "https://slsa-framework.github.io/github-actions-buildtypes/workflow/v1",
                    "externalParameters": {"workflow": {
                        "ref": "refs/tags/v1.0.0",
                        "repository": repository,
                        "path": ".github/workflows/release.yml"
                    }},
                    "resolvedDependencies": [{
                        "uri": format!("git+{repository}@refs/tags/v1.0.0"),
                        "digest": {"gitCommit": commit}
                    }]
                }
            }
        });
        let payload =
            base64::engine::general_purpose::STANDARD.encode(statement.to_string().as_bytes());
        json!({"attestations": [
            {"predicateType": "https://github.com/npm/attestation/tree/main/specs/publish/v0.1",
             "bundle": {"dsseEnvelope": {"payload": "bm90IGpzb24="}}},
            {"predicateType": SLSA_V1,
             "bundle": {"dsseEnvelope": {"payload": payload, "payloadType": "application/vnd.in-toto+json"}}}
        ]})
    }

    /// PyPI's provenance document, shaped as its integrity API answers it.
    pub(crate) fn pypi_doc(kind: &str, repository: &str) -> Value {
        json!({"attestation_bundles": [{
            "attestations": [{"envelope": {"signature": "MEUC", "statement": "eyJ9"}}],
            "publisher": {"environment": "release", "kind": kind, "repository": repository, "workflow": "release.yml"}
        }], "version": 1})
    }

    #[test]
    fn npm_provenance_names_the_workflows_repository_and_its_source() {
        let doc = npm_doc(
            "https://github.com/modelcontextprotocol/servers",
            "b502fd9f",
        );
        let repos = npm_attested_repos(&doc);
        assert_eq!(
            repos,
            vec![
                "https://github.com/modelcontextprotocol/servers".to_string(),
                "git+https://github.com/modelcontextprotocol/servers".to_string(),
            ]
        );
        // No SLSA statement, or one that does not decode: nothing attested.
        assert!(npm_attested_repos(&json!({"attestations": []})).is_empty());
        assert!(
            npm_attested_repos(&json!({"attestations": [{"predicateType": SLSA_V1,
                "bundle": {"dsseEnvelope": {"payload": "%%%"}}}]}))
            .is_empty()
        );
        assert!(npm_attested_repos(&json!({"error": "Not found"})).is_empty());
    }

    #[test]
    fn only_a_trailing_revision_is_cut_from_a_dependency_uri() {
        assert_eq!(
            without_revision("git+https://github.com/o/r@refs/heads/main"),
            "git+https://github.com/o/r"
        );
        assert_eq!(
            without_revision("git+https://github.com/o/r@0123abcd"),
            "git+https://github.com/o/r"
        );
        assert_eq!(
            without_revision("git+ssh://git@github.com/o/r"),
            "git+ssh://git@github.com/o/r"
        );
    }

    #[test]
    fn pypi_provenance_is_read_for_the_installed_versions_files_only() {
        let simple = json!({"files": [
            {"filename": "mcp_server_time-2026.11.27-py3-none-any.whl",
             "provenance": "https://pypi.org/integrity/mcp-server-time/2026.11.27/mcp_server_time-2026.11.27-py3-none-any.whl/provenance"},
            {"filename": "mcp_server_time-2026.11.27.tar.gz", "provenance": null},
            {"filename": "mcp_server_time-2025.7.1-py3-none-any.whl",
             "provenance": "https://pypi.org/integrity/mcp-server-time/2025.7.1/x/provenance"},
            {"filename": "mcp_server_time-2026.11.27-py3-none-any.whl",
             "provenance": "https://elsewhere.example/provenance"}
        ]});
        assert_eq!(
            pypi_provenance_urls(&simple, "2026.11.27"),
            vec!["https://pypi.org/integrity/mcp-server-time/2026.11.27/mcp_server_time-2026.11.27-py3-none-any.whl/provenance".to_string()]
        );
        assert_eq!(pypi_provenance_urls(&simple, "2025.7.1").len(), 1);
        assert!(pypi_provenance_urls(&simple, "1.0.0").is_empty());
    }

    #[test]
    fn pypi_trusted_publishers_name_their_repository() {
        assert_eq!(
            pypi_publisher_repos(&pypi_doc("GitHub", "modelcontextprotocol/servers")),
            vec!["https://github.com/modelcontextprotocol/servers".to_string()]
        );
        assert_eq!(
            pypi_publisher_repos(&pypi_doc("GitLab", "group/sub/project")),
            vec!["https://gitlab.com/group/sub/project".to_string()]
        );
        assert!(pypi_publisher_repos(&pypi_doc("Google", "x")).is_empty());
        assert!(pypi_publisher_repos(&json!({})).is_empty());
    }
}
