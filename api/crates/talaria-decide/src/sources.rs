// WHERE EVERY SHAPE THIS CRATE READS WAS SEEN — one row per fixture under
// `tests/fixtures/`, naming the public URL it was captured from, the day, and
// exactly which part of that page the committed bytes are.
//
// WHY A TABLE AND NOT A COMMENT BESIDE EACH TEST. A reader written against a
// shape nobody was seen sending is the failure this crate has already had
// once: the Score reader expected a bare array of numbers, no host sends one,
// and every Jev Score answer came back uncalibrated for as long as that stood.
// A fixture that names its source can be re-captured and compared; one that
// does not is somebody's memory of a reply. So the rule is mechanical and
// tested below: every file under `tests/fixtures/` has a row here, and every
// row's file exists and parses.
//
// "VERBATIM" MEANS THE BYTES THE URL SERVED. A documentation page is not a
// reply, so where the fixture is one example out of a page the row says which
// block, and where that block is YAML (OpenRouter's reference embeds its
// OpenAPI document) it was converted to JSON and nothing else — same keys,
// same values.

/// One captured fixture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// The file, relative to this crate's root.
    pub fixture: &'static str,
    /// The public URL it came from. No key was sent to any of them.
    pub url: &'static str,
    /// The day it was captured, YYYY-MM-DD.
    pub captured: &'static str,
    /// Which part of what the URL served the committed bytes are.
    pub taken: &'static str,
}

pub const SOURCES: &[Source] = &[
    Source {
        fixture: "tests/fixtures/typesafe-openapi.json",
        url: "https://api.typesafe.ai/openapi.json",
        captured: "2026-12-03",
        taken: "verbatim — TypeSafe's own OpenAPI document. Its schema `examples` are the documented answers: ScoreAnswer's probabilities {\"0\":0.1,\"1\":0.1,\"2\":0.8} with score 1.7, and ModelMetadataList's catalog keyed by `name`",
    },
    Source {
        fixture: "tests/fixtures/tei-openapi.json",
        url: "https://huggingface.github.io/text-embeddings-inference/openapi.json",
        captured: "2026-12-03",
        taken: "verbatim — Text Embeddings Inference's own OpenAPI document. GET /info answers its `Info` schema; each property carries its own `example` (model_id thenlper/gte-base) and `ClassifierModel` gives id2label {\"0\": \"LABEL\"}. The document has no whole-reply example, so the tests assemble one from those",
    },
    Source {
        fixture: "tests/fixtures/answers/typesafe-models-403.json",
        url: "https://api.typesafe.ai/v1/models",
        captured: "2026-12-03",
        taken: "verbatim — the body of a GET sent with no key, which TypeSafe answers 403 (application/json)",
    },
    Source {
        fixture: "tests/fixtures/catalog/openrouter.json",
        url: "https://openrouter.ai/api/v1/models?output_modalities=decisions",
        captured: "2026-12-03",
        taken: "verbatim — the public decision catalog, 48 rows, each with an `id` (the request id, e.g. typesafe/jev-1.14) and a display `name` (TypeSafe: Jev 1.14)",
    },
    Source {
        fixture: "tests/fixtures/requests/openrouter-decisions.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the request example of POST /api/alpha/decisions (requestBody.content.application/json.example), YAML converted to JSON",
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-decisions-200.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the 200 response example of POST /api/alpha/decisions, YAML converted to JSON — a Score answer whose probabilities are keyed \"0\"..\"2\"",
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-200-error.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the 502 response example of POST /api/alpha/decisions, YAML converted to JSON. OpenRouter's errors page (https://openrouter.ai/docs/api_reference/errors-and-debugging.md, same day) documents this body arriving with status 200 once a provider has sent headers: \"a `200 OK` whose JSON body holds only an `error` object\"",
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-chat-choice-error-200.json",
        url: "https://openrouter.ai/docs/api_reference/errors-and-debugging.md",
        captured: "2026-12-03",
        taken: "the JSON block under \"Chat Completions\" in \"Skin-specific error formats\": a non-streaming 200 whose first choice carries the error beside partial content",
    },
    Source {
        fixture: "tests/fixtures/answers/requesty-luna-200.json",
        url: "https://docs.requesty.ai/api-reference/endpoint/systemone-create.md",
        captured: "2026-12-03",
        taken: "the \"Response 200\" JSON block — openai/gpt-6-luna answering a Score with probabilities as [{value, probability}]",
    },
    Source {
        fixture: "tests/fixtures/answers/requesty-refusal-200.json",
        url: "https://docs.requesty.ai/api-reference/endpoint/systemone-create.md",
        captured: "2026-12-03",
        taken: "the \"Refusal\" JSON block — a question answered {\"type\": \"refusal\"}",
    },
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fixture's bytes, by its row's path. Read at test time rather than
    /// compiled in, so the evidence costs the shipped binary nothing.
    pub(crate) fn fixture(path: &str) -> serde_json::Value {
        assert!(
            SOURCES.iter().any(|s| s.fixture == path),
            "{path} has no row in sources.rs — name where it was captured before a test reads it"
        );
        let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{full} does not parse: {e}"))
    }

    fn files_under(dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("the fixtures directory reads") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                files_under(&path, out);
            } else {
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
                out.push(
                    path.strip_prefix(root)
                        .expect("under the crate")
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }

    #[test]
    fn every_fixture_names_where_it_was_captured_and_every_row_names_a_real_fixture() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut on_disk = Vec::new();
        files_under(&root, &mut on_disk);
        on_disk.sort();
        let mut listed: Vec<String> = SOURCES.iter().map(|s| s.fixture.to_string()).collect();
        listed.sort();
        assert_eq!(
            on_disk, listed,
            "a fixture with no source, or a source with no fixture"
        );
        for s in SOURCES {
            assert!(s.url.starts_with("https://"), "{}: a public URL", s.fixture);
            assert_eq!(s.captured.len(), 10, "{}: YYYY-MM-DD", s.fixture);
            assert!(!s.taken.trim().is_empty(), "{}: say which part", s.fixture);
            // And it parses: a fixture that is not JSON tests nothing.
            let _ = fixture(s.fixture);
        }
    }
}
