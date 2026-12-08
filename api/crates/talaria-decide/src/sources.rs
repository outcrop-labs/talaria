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
//
// OBSERVED OR DOCUMENTED, AND EVERY ROW SAYS WHICH. `observed` is true only
// where the committed bytes are a reply a host actually served to a request
// (a catalog, an error body). Everything else — a vendor's OpenAPI document,
// an example out of a docs page, a whole docs page — is what the vendor SAYS
// its host sends, and the row is marked so (`observed: false`). A reader
// pinned only against documentation is docs-sourced, and the presets list
// says so beside its catalog (`config::presets_public`).
//
// A DOCS PAGE THAT IS NOT JSON is committed as `.txt` (a `.md` here would be
// walked by the repo's link check, and its relative links point into the
// vendor's site): the tests read the ids and routes a fallback-only preset
// names out of the page itself, so the page is the evidence.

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
    /// A reply a host served (true), or documentation of one (false).
    pub observed: bool,
}

/// The row a fixture is listed under.
pub fn source_of(fixture: &str) -> Option<&'static Source> {
    SOURCES.iter().find(|s| s.fixture == fixture)
}

pub const SOURCES: &[Source] = &[
    Source {
        fixture: "tests/fixtures/typesafe-openapi.json",
        url: "https://api.typesafe.ai/openapi.json",
        captured: "2026-12-03",
        taken: "verbatim — TypeSafe's own OpenAPI document. Its schema `examples` are the documented answers: ScoreAnswer's probabilities {\"0\":0.1,\"1\":0.1,\"2\":0.8} with score 1.7, and ModelMetadataList's catalog keyed by `name`",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/tei-openapi.json",
        url: "https://huggingface.github.io/text-embeddings-inference/openapi.json",
        captured: "2026-12-03",
        taken: "verbatim — Text Embeddings Inference's own OpenAPI document. GET /info answers its `Info` schema; each property carries its own `example` (model_id thenlper/gte-base) and `ClassifierModel` gives id2label {\"0\": \"LABEL\"}. The document has no whole-reply example, so the tests assemble one from those",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/typesafe-models-403.json",
        url: "https://api.typesafe.ai/v1/models",
        captured: "2026-12-03",
        taken: "verbatim — the body of a GET sent with no key, which TypeSafe answers 403 (application/json)",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/catalog/openrouter.json",
        url: "https://openrouter.ai/api/v1/models?output_modalities=decisions",
        captured: "2026-12-03",
        taken: "verbatim — the public decision catalog: 48 rows, each with an `id` (the request id, e.g. typesafe/jev-1.14) and a display `name` (TypeSafe: Jev 1.14). 47 of them list /api/alpha/decisions in `endpoints` (8 of those beside /api/alpha/extractions); cloudflare/clairic lists only /api/alpha/extractions, so the OpenRouter preset's reader keeps 47",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/requests/openrouter-decisions.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the request example of POST /api/alpha/decisions (requestBody.content.application/json.example), YAML converted to JSON",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-decisions-200.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the 200 response example of POST /api/alpha/decisions, YAML converted to JSON — a Score answer whose probabilities are keyed \"0\"..\"2\"",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-200-error.json",
        url: "https://openrouter.ai/docs/api/api-reference/alphadecisions/submit-a-decisions-request.md",
        captured: "2026-12-03",
        taken: "the 502 response example of POST /api/alpha/decisions, YAML converted to JSON. OpenRouter's errors page (https://openrouter.ai/docs/api_reference/errors-and-debugging.md, same day) documents this body arriving with status 200 once a provider has sent headers: \"a `200 OK` whose JSON body holds only an `error` object\"",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/openrouter-chat-choice-error-200.json",
        url: "https://openrouter.ai/docs/api_reference/errors-and-debugging.md",
        captured: "2026-12-03",
        taken: "the JSON block under \"Chat Completions\" in \"Skin-specific error formats\": a non-streaming 200 whose first choice carries the error beside partial content",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/requesty-luna-200.json",
        url: "https://docs.requesty.ai/api-reference/endpoint/systemone-create.md",
        captured: "2026-12-03",
        taken: "the \"Response 200\" JSON block — openai/gpt-6-luna answering a Score with probabilities as [{value, probability}]",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/requesty-refusal-200.json",
        url: "https://docs.requesty.ai/api-reference/endpoint/systemone-create.md",
        captured: "2026-12-03",
        taken: "the \"Refusal\" JSON block — a question answered {\"type\": \"refusal\"}",
        observed: false,
    },
    // ── The router presets' catalogs and documentation ──────────────────────
    Source {
        fixture: "tests/fixtures/catalog/requesty-decision.json",
        url: "https://router.requesty.ai/v1/models/decision",
        captured: "2026-12-04",
        taken: "verbatim — Requesty's public decision catalog, read with no key: {object, data:[{api:\"decision\", id, geolocation, data_retention, …}]}, 13 rows. Byte-identical to the 2026-12-03 capture",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/catalog/deepinfra-models-list.json",
        url: "https://api.deepinfra.com/models/list",
        captured: "2026-12-04",
        taken: "rows of the public model list, read with no key — a bare array of 413 rows (about 480 KB). Kept: every row whose `type` is \"decision\" (6) and the first row of each other `type` (9), in the order served, each row's members and values as served and only the indentation changed. nace-ai/drex-v1.5 is a decision row whose `reported_type` is \"custom\"",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/catalog/ollama-cloud-tags.json",
        url: "https://ollama.com/api/tags",
        captured: "2026-12-04",
        taken: "verbatim — Ollama's CLOUD tag list, read with no key: {models:[{name, model, …, capabilities}]}, 27 rows, one of them (clef:27b) with \"decision\" among its capabilities. This is the only /api/tags reply observed: a local Ollama's was not captured, so the Ollama preset — its URL prefilled with a local server — names the documented local tags below and reports its catalog docs-sourced",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/catalog/ollama-local-tags.json",
        url: "https://docs.ollama.com/openapi.yaml",
        captured: "2026-12-04",
        taken: "UNOBSERVED — the 200 example of GET /api/tags in Ollama's OpenAPI document (paths./api/tags.get.responses.200…example), YAML converted to JSON. Its `ModelSummary` schema documents no `capabilities` member, so a local server may list its tags with no decision marker at all; no local reply was captured to say otherwise",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/catalog/lmstudio-models.json",
        url: "https://lmstudio.ai/llms-full.txt",
        captured: "2026-12-04",
        taken: "the \"Response\" JSON block under `GET /api/v1/models`, verbatim. Two `llm` rows and one `embedding` row and no decision row; the field table beside it documents `type` as \"llm\" | \"embedding\" | \"decision\" and `key` as the model's unique identifier",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/catalog/vllm-models.json",
        url: "https://developers.openai.com/api/reference/resources/models/methods/list/index.md",
        captured: "2026-12-04",
        taken: "the \"Response example\" JSON block of OpenAI's list models, verbatim. vLLM shows no reply of its own: its quickstart (https://docs.vllm.ai/en/latest/getting_started/quickstart/, same day) says the server \"can be queried in the same format as OpenAI API. For example, to list the models: curl http://localhost:8000/v1/models\"",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/docs/baseten-decision-models.txt",
        url: "https://docs.baseten.co/inference/model-apis/decision-models.md",
        captured: "2026-12-04",
        taken: "verbatim — Baseten's decision-models page (markdown). Its \"Supported models\" table names the five `decision-models/` slugs, and its examples post to https://inference.baseten.co/v1/systemone. Baseten documents `GET https://inference.baseten.co/v1/models` with a key and shows no reply, so the catalog's shape is not observed (a request with no key was answered 401 \"No Authorization header provided\")",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/docs/fireworks-post-systemone.txt",
        url: "https://docs.fireworks.ai/api-reference/post-systemone.md",
        captured: "2026-12-04",
        taken: "verbatim — Fireworks' System One reference (markdown): `POST https://api.fireworks.ai/inference/v1/systemone`, and \"The public Serverless model is accounts/fireworks/models/rune\". Fireworks' /inference/v1/models needs a key and no field of it is documented to mark a decision model",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/docs/perplexity-decisions-post.txt",
        url: "https://docs.perplexity.ai/api-reference/decisions-post.md",
        captured: "2026-12-04",
        taken: "verbatim — Perplexity's decisions reference (markdown with its OpenAPI YAML): server https://api.perplexity.ai, `post /v1/decisions` taking the System One body, and the models `pplx-decider-v1.3`, `pplx-decider-flash-v1.3`, `pplx-decider-v1.2`, `pplx-decider-flash-v1.2` and two aliases",
        observed: false,
    },
    // ── The OpenAI Decisions wire: Vercel AI Gateway and OpenAI ─────────────
    //
    // NO DECISION REPLY OF THIS SHAPE WAS OBSERVED: neither host answers one
    // without a key. Its reader is pinned against the two vendors' own
    // documented examples, and says so. What was observed is Vercel's public
    // catalog and its refusal of a System One body on the same route.
    Source {
        fixture: "tests/fixtures/catalog/vercel-models.json",
        url: "https://ai-gateway.vercel.sh/v1/models",
        captured: "2026-12-03",
        taken: "rows of the public model list, read with no key — {object, data:[…]} of 529 rows (about 600 KB). Kept: every row whose `type` is \"evaluation\" (27, Vercel's word for a decision model) and the first row of each other `type` (9), in the order served, each row's members and values as served and only the indentation changed. A decision row states `regions`, `zdr`, `no_training` and `pricing`",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/answers/vercel-decisions-400.json",
        url: "https://ai-gateway.vercel.sh/v1/decisions",
        captured: "2026-12-03",
        taken: "verbatim — the body of a POST carrying the System One body ({state, questions:{…}}) with no key, which the gateway answers 400 (application/json): the route reads `input`, the OpenAI Decisions shape",
        observed: true,
    },
    Source {
        fixture: "tests/fixtures/docs/vercel-openai-decisions.txt",
        url: "https://vercel.com/docs/llms-full.txt",
        captured: "2026-12-03",
        taken: "the section \"OpenAI-Compatible Decisions API with AI Gateway\" (its own source: https://vercel.com/docs/ai-gateway/sdks-and-apis/openai-decisions), verbatim: base https://ai-gateway.vercel.sh/v1, `POST /decisions` in \"the same request and response shapes as the OpenAI Decisions API\", answers in question order, a refusal `{\"type\": \"refusal\", \"name\": ...}` in its question's position, and the error format",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/docs/vercel-decision.txt",
        url: "https://vercel.com/docs/llms-full.txt",
        captured: "2026-12-03",
        taken: "the section \"AI Gateway Decision\" (its own source: https://vercel.com/docs/ai-gateway/modalities/decision), verbatim. Its `/v1/evaluate` table says how a System One request becomes this shape: a text state is `input`, an object or array of objects is one user message's `input_json` part, any other value is its JSON text; a boolean's criteria are written into a predicate's instructions",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/requests/vercel-decisions.json",
        url: "https://vercel.com/docs/llms-full.txt",
        captured: "2026-12-03",
        taken: "the cURL example's `-d` body in \"OpenAI-Compatible Decisions API with AI Gateway\", verbatim: a predicate, a choice and a score, each named, in that order",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/vercel-decisions-200.json",
        url: "https://vercel.com/docs/llms-full.txt",
        captured: "2026-12-03",
        taken: "the \"Response format\" JSON block in \"OpenAI-Compatible Decisions API with AI Gateway\", verbatim — the answers to the cURL example in question order: a choice's probabilities as [{value, probability}], a score's as [{value, label, probability}] with value the level's index from 0, usage, and the gateway's cost",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/docs/openai-decisions-create.txt",
        url: "https://developers.openai.com/api/reference/resources/decisions/methods/create/index.md",
        captured: "2026-12-03",
        taken: "verbatim — OpenAI's \"Create a decision\" reference (markdown): `post /decisions`, `model` \"Only `gpt-6-luna` is supported\", 1–400 `questions` (predicate, choice, score) answered \"in the same order\", a `Refusal` answer per question, and `usage`",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/requests/openai-decisions.json",
        url: "https://developers.openai.com/api/reference/resources/decisions/methods/create/index.md",
        captured: "2026-12-03",
        taken: "the cURL example's `-d` body, verbatim: one named predicate over a text input",
        observed: false,
    },
    Source {
        fixture: "tests/fixtures/answers/openai-decisions-200.json",
        url: "https://developers.openai.com/api/reference/resources/decisions/methods/create/index.md",
        captured: "2026-12-03",
        taken: "the \"Response example\" JSON block, verbatim: the predicate's probability, the model, and usage with its details",
        observed: false,
    },
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fixture's bytes, by its row's path. Read at test time rather than
    /// compiled in, so the evidence costs the shipped binary nothing.
    pub(crate) fn fixture(path: &str) -> serde_json::Value {
        let text = fixture_text(path);
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path} does not parse: {e}"))
    }

    /// A fixture's text — a docs page (`.txt`), or a JSON one unparsed.
    pub(crate) fn fixture_text(path: &str) -> String {
        assert!(
            SOURCES.iter().any(|s| s.fixture == path),
            "{path} has no row in sources.rs — name where it was captured before a test reads it"
        );
        let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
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
            // And it parses: a JSON fixture that is not JSON tests nothing,
            // and a docs page is text with something in it. Only a reply can
            // be observed, and a docs page is never one.
            if s.fixture.ends_with(".txt") {
                assert!(!s.observed, "{}: a docs page is not a reply", s.fixture);
                assert!(!fixture_text(s.fixture).trim().is_empty(), "{}", s.fixture);
            } else {
                assert!(s.fixture.ends_with(".json"), "{}: .json or .txt", s.fixture);
                let _ = fixture(s.fixture);
            }
        }
        assert!(source_of("tests/fixtures/catalog/openrouter.json").is_some_and(|s| s.observed));
        assert!(
            source_of("tests/fixtures/catalog/ollama-local-tags.json").is_some_and(|s| !s.observed)
        );
        assert!(source_of("nowhere.json").is_none());
    }
}
