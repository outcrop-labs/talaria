// THE HOST REGISTRY AND THE ONE CONFIG ROW.
//
// NO BLESSED DEFAULT AND NO RECOMMENDED MODEL, and this is a position rather
// than an omission. Talaria's job is to make the choice real and to state
// honestly what each option can and cannot do; it is not to have an opinion
// about which decision model an operator should run. So every WIRE carries a
// CAPABILITY SHEET — which primitives it serves, whether it answers several
// questions in one request, and where its probability actually comes from —
// and `decide` refuses a question the configured wire cannot answer instead of
// letting it guess. Where a host publishes a catalog we read it live; where it
// does not we carry its documented ids, with the page that documents them.
//
// THE SHEET BELONGS TO THE WIRE, NOT TO THE PRESET. What a request can ask
// and what a reply can carry are facts about the bytes: a classifier's
// `/predict` answers one question per forward pass and has no Score whoever
// runs it. `sheet(wire)` is the one answer.
//
// AN OPERATOR FILLS THE REGISTRY. The row holds HOSTS, each made from a
// preset in `DECIDE_PROVIDERS` and each with its own key (sealed here, or
// borrowed by uuid from an endpoint on Language models), plus ONE PICK —
// `{host, model}` — and the time budget. `custom` is what makes the list open
// rather than a menu: a URL, an optional key and a declaration of which wire
// it speaks, so a host nobody has heard of needs no code from us. The
// built-in host `providers` ("Your language models") is every endpoint on
// Language models, asked through the chat wire.
//
// OFF IS THE DEFAULT, and it is a pick of nothing (`use: null`). Adding a host
// never turns decisions on; on every existing install and every fresh one the
// port is off and every call site runs the code it ran before this crate
// existed.
//
// THE ROW, VERSION 2:
//
//   { "v": 2,
//     "hosts":     { "<id>": {preset, label, url?, wire?, path?, keyFrom?, legacyKey?} },
//     "keySealed": { "<id>": "<ciphertext>" },
//     "use":       {host, endpoint?, model?} | null,
//     "timeoutMs": 4000 }
//
// HOSTS ARE KEYED BY ID, NOT LISTED, so `talaria-secret-health`'s leaf clear —
// which walks the row by key — can clear one host's key at
// `keySealed.<id>`. And EVERY CIPHERTEXT LIVES UNDER THE ONE TOP-LEVEL NAME
// EVERY BUILD STRIPS: an older release's redacted view drops `keySealed` and
// nothing else, so after a rollback it still serves no ciphertext, wherever a
// host's key is.
//
// A V1 ROW IS UPGRADED IN MEMORY ON EVERY READ (`upgrade_v1`) and written back
// only by an operator's next save — a host, pick or timeout write. Its
// ciphertext is copied byte for byte. A rollback before that save reads the
// untouched v1 row; after it, an older release reads a row with no `provider`
// and its `port_off` answers Off.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use talaria_gateway::settings::{UpdateError, get_setting, get_setting_hot, update_setting_locked};

// ── The wire shapes ──────────────────────────────────────────────────────────

/// Which protocol an endpoint speaks. A preset id names a SERVICE; a wire
/// names the bytes. They are separate because `custom` is one service nobody
/// has built yet speaking one of three shapes we already know.
pub const WIRE_SYSTEMONE: &str = "systemone";
pub const WIRE_PREDICT: &str = "predict";
pub const WIRE_CHAT: &str = "chat";

pub const ALL_WIRES: [&str; 3] = [WIRE_SYSTEMONE, WIRE_PREDICT, WIRE_CHAT];

/// The route each wire posts to when nothing more specific names one.
pub fn wire_path(wire: &str) -> &'static str {
    match wire {
        WIRE_PREDICT => "/predict",
        WIRE_CHAT => "/chat/completions",
        _ => "/v1/systemone",
    }
}

// ── The capability sheet ─────────────────────────────────────────────────────

/// What one wire can answer, and how much a number on its answer is worth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sheet {
    /// Which primitives a request on this wire can carry at all.
    pub primitives: &'static [&'static str],
    /// Can it answer several questions over one state in ONE request? A
    /// hosted decision model can; a classifier is one forward pass per
    /// question, so asking it five is five calls — a cost the caller must
    /// have chosen, which is why `decide` refuses instead of spending it.
    pub fans_out: bool,
    /// WHERE THE PROBABILITY COMES FROM, which is not a detail:
    ///   `native`     the model is trained to emit calibrated probabilities
    ///   `classifier` a softmax over labels from a classification head
    ///   `logprobs`   derived from a text model's token logprobs, and absent
    ///                entirely on an endpoint that does not serve them
    pub calibration: &'static str,
}

impl Sheet {
    /// Serves nothing: `off`, and a wire this build does not speak.
    pub const NONE: Sheet = Sheet {
        primitives: &[],
        fans_out: false,
        calibration: "none",
    };
}

/// THE SHEET OF A WIRE. A wire this build does not speak serves nothing, so a
/// config naming one refuses every question rather than falling through to a
/// different protocol's answer.
///
/// `chat` fans out by making one call per question — the first content token
/// is the whole answer, and two answers cannot both be the first token — so it
/// is "several questions per ask", honest about costing several requests.
pub fn sheet(wire: &str) -> Sheet {
    match wire {
        WIRE_SYSTEMONE => Sheet {
            primitives: &["noul", "choice", "score"],
            fans_out: true,
            calibration: "native",
        },
        WIRE_PREDICT => Sheet {
            // `score` is out because a classification head over ordered
            // levels is a different model, not a different request.
            primitives: &["noul", "choice"],
            fans_out: false,
            calibration: "classifier",
        },
        WIRE_CHAT => Sheet {
            primitives: &["noul", "choice", "score"],
            fans_out: true,
            calibration: "logprobs",
        },
        _ => Sheet::NONE,
    }
}

// ── The presets ──────────────────────────────────────────────────────────────

/// Where a preset's host runs. A configurable URL is not known until the
/// operator types it, so its class is inferred from the URL the way Language
/// models infers an endpoint's (private address → self-hosted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Hosting {
    Cloud,
    SelfHosted,
    Inferred,
}

/// Whether a host needs a key to answer at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyNeed {
    Required,
    Optional,
    None,
}

/// Where a catalog request goes: relative to the host's own base, or a fixed
/// public URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogUrl {
    Relative(&'static str),
    Absolute(&'static str),
}

/// Whether the catalog answers without a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CatalogAuth {
    Public,
    WithKey,
}

/// Which member of a catalog reply holds the rows — observed per fixture,
/// never assumed. `Any` is the custom endpoint's reader: `models`, then
/// `data`, then a bare array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Models,
    Data,
    BareArray,
    Any,
}

/// A rule a catalog row must pass to be a decision model — for a host whose
/// catalog lists other kinds too.
///
/// A MARKER THE CATALOG DOES NOT CARRY AT ALL SAYS NOTHING. Where no row has
/// the member an `ArrayContains` or `FieldEq` reads, the catalog has not said
/// "no" to any model — it has said nothing — so every row is listed and the
/// reply says why (`catalog::read`'s caveat) rather than filtering a server
/// to an empty list. Ollama's own OpenAPI documents no `capabilities` on a
/// local server's tags; only ollama.com's were observed carrying them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogFilter {
    /// The array member `.0` contains the string `.1`.
    ArrayContains(&'static str, &'static str),
    /// The string member `.0` equals `.1`.
    FieldEq(&'static str, &'static str),
    /// The row's id starts with `.0`.
    IdPrefix(&'static str),
    /// The row's route member (`CatalogRead::List::route_field`) names a
    /// decisions route. OpenRouter lists a model under
    /// `output_modalities=decisions` whose `endpoints` name only
    /// `/api/alpha/extractions` (cloudflare/clairic, observed): that row has
    /// no route a decision request can be sent to, so it is not offered.
    RouteStated,
}

/// How a catalog reply is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogRead {
    /// A list of models. `id_field` None is the shared rule: `id`, else
    /// `name` (a display name never stands in for an id where both exist).
    List {
        container: Container,
        id_field: Option<&'static str>,
        filter: Option<CatalogFilter>,
        /// The member that names a per-model route, where the catalog states
        /// one.
        route_field: Option<&'static str>,
        /// Members carried into each row's `facts` where the host states them
        /// — the region a model runs in, whether it keeps data.
        facts: &'static [&'static str],
    },
    /// TEI's `/info`: the one model the server was started with, and its
    /// classification head's labels.
    TeiInfo,
}

/// How a host's live catalog is asked and read, with the fixture its reader
/// is pinned against (listed in `sources.rs`).
///
/// `fixture` IS THE SHAPE OF THE SERVER THE PRESET POINTS AT — its fixed base,
/// or the server its URL is prefilled with — and `presets_public` reports
/// `observed` from that row alone. A reply captured from some other server
/// the same preset can reach proves nothing about the one an operator gets by
/// default: Ollama's reader is pinned against ollama.com's observed tags too,
/// but its URL is prefilled with a local server whose tags only Ollama's
/// documentation shows, so its catalog is docs-sourced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogSpec {
    pub url: CatalogUrl,
    pub auth: CatalogAuth,
    pub read: CatalogRead,
    pub fixture: &'static str,
}

/// One preset a host is made from.
pub struct DecideProviderMeta {
    pub id: &'static str,
    pub label: &'static str,
    /// The line under the label in the add-host list.
    pub sub: &'static str,
    /// Where the judgment is made. State here is real ticket and message
    /// text, and an operator choosing a host is choosing where that text goes.
    pub country: &'static str,
    pub hosting: Hosting,
    /// The fixed base every request goes to; None = the operator's URL.
    pub base: Option<&'static str>,
    /// A prefill for a configurable URL.
    pub default_url: Option<&'static str>,
    pub key: KeyNeed,
    /// Which Language-models endpoints may lend this host their key. By
    /// provider slug — and then only an endpoint with no base URL of its own,
    /// whose calls go to that provider's native base (`lends_under`)…
    pub borrow_slugs: &'static [&'static str],
    /// …or by ORIGIN: an endpoint whose base URL is at this host's own origin
    /// (scheme, host and effective port) — the preset's fixed base, or the
    /// operator's URL. Never by hostname alone: another port on the same
    /// machine, or plain http beside https, lends nothing. This is how a
    /// provider added on Language models as a custom endpoint (DeepInfra at
    /// `/v1/openai`, Fireworks at `/inference/v1`, Perplexity) lends its key
    /// to the decision host at the same origin.
    pub borrow_by_origin: bool,
    /// The wire this preset speaks; `custom` declares its own.
    pub wire: &'static str,
    pub needs_wire: bool,
    /// Must the pick name a model? The wires that carry a model id do; a
    /// classifier serves whatever it was started with, and a custom endpoint
    /// decides for itself.
    pub needs_model: bool,
    /// The decide route appended to the base; empty = the wire's own.
    pub path: &'static str,
    pub catalog: Option<CatalogSpec>,
    /// Documented model ids — what the picker offers when the live catalog
    /// cannot be read (no key yet, or it refused).
    pub fallback_models: &'static [&'static str],
    /// The page that documents `fallback_models`.
    pub fallback_source: Option<&'static str>,
    /// A key into the UI's logo table, or None for the monogram.
    pub logo: Option<&'static str>,
    /// The page the preset's facts come from.
    pub docs: &'static str,
    /// Always present and never added: the built-in host.
    pub builtin: bool,
}

impl DecideProviderMeta {
    /// Does a host made from this preset take the operator's URL?
    pub fn needs_url(&self) -> bool {
        self.base.is_none() && !self.builtin
    }

    /// The sheet this preset shows before anything is configured: its own
    /// wire's. `off` serves nothing.
    pub fn sheet(&self) -> Sheet {
        if self.id == "off" {
            Sheet::NONE
        } else {
            sheet(self.wire)
        }
    }

    /// Can this preset borrow a key at all?
    pub fn borrows(&self) -> bool {
        self.borrow_by_origin || !self.borrow_slugs.is_empty()
    }
}

/// The built-in host's id. Reserved: no added host can take it.
pub const BUILTIN_HOST: &str = "providers";

/// TypeSafe's base.
pub const TYPESAFE_BASE: &str = "https://api.typesafe.ai";

/// THE PRESETS, IN THE ADD-HOST LIST'S ORDER: Off first, then Cloud A–Z, then
/// Self-hosted (and URL-inferred) A–Z, then Custom, then the built-in host.
/// Nothing here is ordered or flagged as recommended, and a test pins that.
pub const DECIDE_PROVIDERS: &[DecideProviderMeta] = &[
    // The off switch is a preset so "which decision model" has one
    // vocabulary; a pick of nothing is how it is stored.
    DecideProviderMeta {
        id: "off",
        label: "Off",
        sub: "Every site runs its own path",
        country: "—",
        hosting: Hosting::Inferred,
        base: None,
        default_url: None,
        key: KeyNeed::None,
        borrow_slugs: &[],
        borrow_by_origin: false,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: false,
        path: "",
        catalog: None,
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "",
        builtin: false,
    },
    // Baseten's Model APIs. Its decision models are the `decision-models/`
    // slugs, documented on its decision-models page; `/v1/models` is its
    // catalog, read with a key and documented with no reply, so the reader
    // takes whichever list member it carries and keeps the `decision-models/`
    // ids. Before a key, the documented slugs. DOCS-SOURCED: no Baseten reply
    // was observed (`sources.rs`).
    DecideProviderMeta {
        id: "baseten",
        label: "Baseten",
        sub: "System One · catalog with a key",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some("https://inference.baseten.co"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/v1/models"),
            auth: CatalogAuth::WithKey,
            read: CatalogRead::List {
                container: Container::Any,
                id_field: None,
                filter: Some(CatalogFilter::IdPrefix("decision-models/")),
                route_field: None,
                facts: &[],
            },
            fixture: "tests/fixtures/docs/baseten-decision-models.txt",
        }),
        fallback_models: &[
            "decision-models/baseten-bison-latest",
            "decision-models/baseten-groundhog-latest",
            "decision-models/baseten-elephant-9b-latest",
            "decision-models/baseten-mammoth-27b-latest",
            "decision-models/baseten-joey-2b-latest",
        ],
        fallback_source: Some("https://docs.baseten.co/inference/model-apis/decision-models"),
        logo: None,
        docs: "https://docs.baseten.co/reference/inference-api/system-one",
        builtin: false,
    },
    // DeepInfra. Its decision routes take the System One body (`/v1/systemone`
    // and `/v1/decisions` answer the same), and its PUBLIC model list marks a
    // decision model by `type` — not `reported_type`, which one decision row
    // gives as "custom" — with `zdr` (zero data retention) per model. Its
    // Language-models row is a custom endpoint at `/v1/openai`, which lends
    // its key here by origin.
    DecideProviderMeta {
        id: "deepinfra",
        label: "DeepInfra",
        sub: "System One · public decision catalog",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some("https://api.deepinfra.com"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/models/list"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::BareArray,
                id_field: Some("model_name"),
                filter: Some(CatalogFilter::FieldEq("type", "decision")),
                route_field: None,
                facts: &["zdr"],
            },
            fixture: "tests/fixtures/catalog/deepinfra-models-list.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "https://docs.deepinfra.com/integrations/clef",
        builtin: false,
    },
    // Fireworks AI. System One under its `/inference` base. No catalog field
    // marks a decision model (its `/inference/v1/models` needs a key and
    // documents none), so the one public model its reference names is
    // offered, and any other is typed. Its Language-models row is a custom
    // endpoint at `/inference/v1`, which lends its key here by origin.
    DecideProviderMeta {
        id: "fireworks",
        label: "Fireworks AI",
        sub: "System One · documented model",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some("https://api.fireworks.ai/inference"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: None,
        fallback_models: &["accounts/fireworks/models/rune"],
        fallback_source: Some("https://docs.fireworks.ai/api-reference/post-systemone"),
        logo: None,
        docs: "https://docs.fireworks.ai/api-reference/post-systemone",
        builtin: false,
    },
    // OpenRouter's decision API. Its PUBLIC catalog lists the decision models
    // (`output_modalities=decisions`), and each row names the routes that
    // serve it in `endpoints`. The route is the entry that names decisions —
    // never simply the first — and a row that names none (cloudflare/clairic
    // lists only `/api/alpha/extractions`) is not offered. A model the cached
    // catalog does not route goes to `/api/v1/systemone`, which OpenRouter
    // documents for System One models such as Jev. A key is borrowed from an
    // OpenRouter endpoint on Language models, and with it that endpoint's
    // no-train preferences (`hosts::lender_rules`).
    DecideProviderMeta {
        id: "openrouter",
        label: "OpenRouter",
        sub: "System One · public decision catalog",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some("https://openrouter.ai"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &["openrouter"],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/api/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/api/v1/models?output_modalities=decisions"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::Data,
                id_field: Some("id"),
                filter: Some(CatalogFilter::RouteStated),
                route_field: Some("endpoints"),
                facts: &[],
            },
            fixture: "tests/fixtures/catalog/openrouter.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: Some("openrouter"),
        docs: "https://openrouter.ai/docs/guides/community/jev.md",
        builtin: false,
    },
    // Perplexity's decision models. The System One body, at `/v1/decisions`
    // rather than `/v1/systemone`. Its reference names the models and no
    // catalog marks them, so the versioned ids it names are offered. Its
    // Language-models row is a custom endpoint at the same origin, which
    // lends its key here.
    DecideProviderMeta {
        id: "perplexity",
        label: "Perplexity",
        sub: "System One body on /v1/decisions · documented models",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some("https://api.perplexity.ai"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/decisions",
        catalog: None,
        fallback_models: &["pplx-decider-v1.3", "pplx-decider-flash-v1.3"],
        fallback_source: Some("https://docs.perplexity.ai/api-reference/decisions-post"),
        logo: Some("perplexity"),
        docs: "https://docs.perplexity.ai/api-reference/decisions-post",
        builtin: false,
    },
    // Requesty's router. A PUBLIC decision catalog of its own
    // (`/v1/models/decision`, which lists only decision models), each row
    // with the region it runs in (`geolocation`) and whether the host keeps
    // the data (`data_retention`), carried as facts — the judgment's
    // jurisdiction is per model here, not per host.
    DecideProviderMeta {
        id: "requesty",
        label: "Requesty",
        sub: "System One · public decision catalog",
        country: "per model (its geolocation)",
        hosting: Hosting::Cloud,
        base: Some("https://router.requesty.ai"),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/v1/models/decision"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::Data,
                id_field: Some("id"),
                filter: None,
                route_field: None,
                facts: &["geolocation", "data_retention"],
            },
            fixture: "tests/fixtures/catalog/requesty-decision.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "https://docs.requesty.ai/api-reference/endpoint/systemone-create.md",
        builtin: false,
    },
    // TypeSafe's own API. Its catalog wants a key, and is read by TypeSafe's
    // field names (`models[].name`), not OpenAI's.
    DecideProviderMeta {
        id: "typesafe",
        label: "TypeSafe",
        sub: "System One · catalog with a key",
        country: "US",
        hosting: Hosting::Cloud,
        base: Some(TYPESAFE_BASE),
        default_url: None,
        key: KeyNeed::Required,
        borrow_slugs: &[],
        borrow_by_origin: false,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/v1/models"),
            auth: CatalogAuth::WithKey,
            read: CatalogRead::List {
                container: Container::Models,
                id_field: Some("name"),
                filter: None,
                route_field: None,
                facts: &[],
            },
            fixture: "tests/fixtures/typesafe-openapi.json",
        }),
        fallback_models: &["jev-latest", "jev-preview"],
        fallback_source: Some("https://api.typesafe.ai/openapi.json"),
        logo: None,
        docs: "https://api.typesafe.ai/openapi.json",
        builtin: false,
    },
    // LM Studio's local server (0.4 and later). Its `/api/v1/models` lists
    // every model with a `type` of "llm", "embedding" or "decision", keyed by
    // `key`. DOCS-SOURCED: its documented example lists no decision model, and
    // no reply was observed.
    DecideProviderMeta {
        id: "lmstudio",
        label: "LM Studio",
        sub: "System One · local server",
        country: "your hardware",
        hosting: Hosting::SelfHosted,
        base: None,
        default_url: Some("http://localhost:1234"),
        key: KeyNeed::Optional,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/api/v1/models"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::Models,
                id_field: Some("key"),
                filter: Some(CatalogFilter::FieldEq("type", "decision")),
                route_field: None,
                facts: &[],
            },
            fixture: "tests/fixtures/catalog/lmstudio-models.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "https://lmstudio.ai/docs/developer/jev-compat/systemone",
        builtin: false,
    },
    // Ollama, on your hardware or at ollama.com (0.35 and later locally).
    // `/api/tags` lists the server's models; ollama.com's — the only reply
    // observed — marks a decision model with "decision" in `capabilities`.
    // Ollama's OpenAPI documents no `capabilities` on a local server's tags,
    // and no local reply was captured: a list carrying no marker at all is
    // listed whole, with a caveat saying so, rather than filtered to nothing.
    // DOCS-SOURCED for the server the URL is prefilled with: the spec names
    // the documented local tags, not the cloud capture (`CatalogSpec`), and
    // the cloud capture pins the filter in `catalog.rs`'s tests.
    DecideProviderMeta {
        id: "ollama",
        label: "Ollama",
        sub: "System One · your hardware or ollama.com",
        country: "your hardware, or Ollama's cloud",
        hosting: Hosting::Inferred,
        base: None,
        default_url: Some("http://localhost:11434"),
        key: KeyNeed::Optional,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/api/tags"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::Models,
                id_field: Some("name"),
                filter: Some(CatalogFilter::ArrayContains("capabilities", "decision")),
                route_field: None,
                facts: &[],
            },
            fixture: "tests/fixtures/catalog/ollama-local-tags.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: Some("ollama"),
        docs: "https://docs.ollama.com/capabilities/decision",
        builtin: false,
    },
    // A classifier behind Hugging Face's Text Embeddings Inference — the
    // sidecar this repo already runs for reranking. One question per forward
    // pass and no Score: the `predict` wire's sheet. Its `/info` names the
    // one model it serves and the labels its head answers with.
    DecideProviderMeta {
        id: "tei",
        label: "Self-hosted classifier (TEI)",
        sub: "Classifier (TEI)",
        country: "your hardware",
        hosting: Hosting::Inferred,
        base: None,
        default_url: None,
        key: KeyNeed::Optional,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_PREDICT,
        needs_wire: false,
        needs_model: false,
        path: "/predict",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/info"),
            auth: CatalogAuth::Public,
            read: CatalogRead::TeiInfo,
            fixture: "tests/fixtures/tei-openapi.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "https://huggingface.github.io/text-embeddings-inference/openapi.json",
        builtin: false,
    },
    // vLLM's OpenAI-compatible server, whose `/v1/systemone` answers on a
    // generation model. `/v1/models` lists what the server was started with,
    // in OpenAI's list format, and nothing marks a decision model — any
    // model it serves can be asked. DOCS-SOURCED: vLLM documents the format
    // as OpenAI's and shows no reply of its own.
    DecideProviderMeta {
        id: "vllm",
        label: "vLLM",
        sub: "System One · your server",
        country: "wherever you run it",
        hosting: Hosting::Inferred,
        base: None,
        default_url: Some("http://localhost:8000"),
        key: KeyNeed::Optional,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: false,
        needs_model: true,
        path: "/v1/systemone",
        catalog: Some(CatalogSpec {
            url: CatalogUrl::Relative("/v1/models"),
            auth: CatalogAuth::Public,
            read: CatalogRead::List {
                container: Container::Data,
                id_field: Some("id"),
                filter: None,
                route_field: None,
                facts: &[],
            },
            fixture: "tests/fixtures/catalog/vllm-models.json",
        }),
        fallback_models: &[],
        fallback_source: None,
        logo: Some("vllm"),
        docs: "https://docs.vllm.ai/en/latest/models/structured_decisions_models/",
        builtin: false,
    },
    // The entry that makes the registry open. What it can answer is the sheet
    // of the wire it is declared to speak, and its catalog is whichever
    // documented reader for that wire answers (`catalog::custom_specs`).
    DecideProviderMeta {
        id: "custom",
        label: "Custom endpoint",
        sub: "Your own endpoint",
        country: "wherever you point it",
        hosting: Hosting::Inferred,
        base: None,
        default_url: None,
        key: KeyNeed::Optional,
        borrow_slugs: &[],
        borrow_by_origin: true,
        wire: WIRE_SYSTEMONE,
        needs_wire: true,
        needs_model: false,
        path: "",
        catalog: None,
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "",
        builtin: false,
    },
    // Every endpoint on Language models, asked through the chat wire and read
    // through `logprobs`. It calls each endpoint directly with that
    // endpoint's own key (not through the metered relay: a decision is not a
    // conversation), so these calls do not reach the token ledger.
    DecideProviderMeta {
        id: BUILTIN_HOST,
        label: "Your language models",
        sub: "Chat models scored from logprobs",
        country: "wherever that endpoint is",
        hosting: Hosting::Inferred,
        base: None,
        default_url: None,
        key: KeyNeed::None,
        borrow_slugs: &[],
        borrow_by_origin: false,
        wire: WIRE_CHAT,
        needs_wire: false,
        needs_model: true,
        path: "/chat/completions",
        catalog: None,
        fallback_models: &[],
        fallback_source: None,
        logo: None,
        docs: "",
        builtin: true,
    },
];

/// The preset a host can be made from or a pick can name — never `off`.
pub fn meta_of(id: &str) -> Option<&'static DecideProviderMeta> {
    DECIDE_PROVIDERS
        .iter()
        .find(|p| p.id == id && p.id != "off")
}

/// The presets an operator can ADD a host from: everything but `off` and the
/// built-in host.
pub fn addable_presets() -> Vec<&'static str> {
    DECIDE_PROVIDERS
        .iter()
        .filter(|p| p.id != "off" && !p.builtin)
        .map(|p| p.id)
        .collect()
}

/// The v2 face of the registry — the admin GET's `presets`.
pub fn presets_public() -> Vec<Value> {
    DECIDE_PROVIDERS
        .iter()
        .map(|p| {
            let sheet = p.sheet();
            let catalog = p.catalog.map(|c| {
                let url = match c.url {
                    CatalogUrl::Relative(path) => path,
                    CatalogUrl::Absolute(url) => url,
                };
                let kind = match c.read {
                    CatalogRead::List { .. } => "list",
                    CatalogRead::TeiInfo => "info",
                };
                // Whether the reader was pinned against a reply a host
                // served, or only against the vendor's documentation of one.
                let observed = crate::sources::source_of(c.fixture).is_some_and(|s| s.observed);
                json!({ "url": url, "auth": c.auth, "kind": kind, "observed": observed })
            });
            let path = if p.path.is_empty() {
                wire_path(p.wire)
            } else {
                p.path
            };
            json!({
                "id": p.id,
                "label": p.label,
                "sub": p.sub,
                "country": p.country,
                "hosting": p.hosting,
                "base": p.base,
                "defaultUrl": p.default_url,
                "key": p.key,
                "borrows": p.borrows(),
                "needsUrl": p.needs_url(),
                "needsWire": p.needs_wire,
                "needsModel": p.needs_model,
                "wire": p.wire,
                "path": path,
                "catalog": catalog,
                "fallbackModels": p.fallback_models,
                "fallbackSource": p.fallback_source,
                "logo": p.logo,
                "docs": p.docs,
                "builtin": p.builtin,
                "primitives": sheet.primitives,
                "fansOut": sheet.fans_out,
                "calibration": sheet.calibration,
            })
        })
        .collect()
}

// ── The legacy (v1) provider view — the PR-2 panel's, until it is replaced ──

/// One entry of the provider list the panel on Models › Decision models still
/// reads. Kept field for field, values included, so that panel keeps working
/// on an upgraded instance with no operator action; it goes when the panel is
/// replaced by the hosts page.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecideProviderPublic {
    pub id: &'static str,
    pub label: &'static str,
    pub country: &'static str,
    pub needs_url: bool,
    pub needs_key: bool,
    pub needs_model: bool,
    pub needs_wire: bool,
    pub wire: &'static str,
    pub fallback_models: &'static [&'static str],
    pub live_catalog: bool,
    pub primitives: &'static [&'static str],
    pub fans_out: bool,
    pub calibration: &'static str,
}

/// The v1 provider ids, in the v1 order, each with the v2 preset it maps to.
pub const LEGACY_PROVIDERS: [(&str, &str); 5] = [
    ("off", "off"),
    ("jev", "typesafe"),
    ("tei", "tei"),
    ("gateway", BUILTIN_HOST),
    ("custom", "custom"),
];

/// The v1 `providers` array, exactly as the panel has always read it.
pub fn providers_public() -> Vec<DecideProviderPublic> {
    LEGACY_PROVIDERS
        .iter()
        .map(|(legacy, _)| legacy_provider(legacy))
        .collect()
}

fn legacy_provider(id: &'static str) -> DecideProviderPublic {
    let entry =
        |label: &'static str, country: &'static str, wire: &'static str| DecideProviderPublic {
            id,
            label,
            country,
            needs_url: false,
            needs_key: false,
            needs_model: false,
            needs_wire: false,
            wire,
            fallback_models: &[],
            live_catalog: false,
            primitives: sheet(wire).primitives,
            fans_out: sheet(wire).fans_out,
            calibration: sheet(wire).calibration,
        };
    match id {
        "jev" => DecideProviderPublic {
            needs_key: true,
            needs_model: true,
            fallback_models: &["jev-latest", "jev-preview", "jev-1.13.0"],
            live_catalog: true,
            ..entry("TypeSafe (Jev)", "US", WIRE_SYSTEMONE)
        },
        "tei" => DecideProviderPublic {
            needs_url: true,
            ..entry(
                "Self-hosted classifier (TEI)",
                "your hardware",
                WIRE_PREDICT,
            )
        },
        "gateway" => DecideProviderPublic {
            needs_model: true,
            live_catalog: true,
            ..entry("A registered model", "wherever that endpoint is", WIRE_CHAT)
        },
        "custom" => DecideProviderPublic {
            needs_url: true,
            needs_wire: true,
            ..entry("Custom endpoint", "wherever you point it", WIRE_SYSTEMONE)
        },
        _ => DecideProviderPublic {
            primitives: Sheet::NONE.primitives,
            fans_out: Sheet::NONE.fans_out,
            calibration: Sheet::NONE.calibration,
            ..entry("Off", "—", WIRE_SYSTEMONE)
        },
    }
}

// ── The v1 row ───────────────────────────────────────────────────────────────

/// THE V1 ROW, as the previous release wrote and read it. Kept for two jobs:
/// `upgrade_v1` reads it, and the tests pin what an older release makes of a
/// v2 row (it reads Off — see `an_older_release_reads_a_v2_row_as_off`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecideConfig {
    #[serde(default)]
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_sealed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<i64>,
}

// ── The v2 state ─────────────────────────────────────────────────────────────

pub const KEY: &str = "decide_config";

/// The default timeout. Jev's documented envelope is 70–500ms, so 4s is not a
/// latency budget — it is the point past which something is wrong and the
/// caller's own path is better than more waiting.
pub const DEFAULT_TIMEOUT_MS: u64 = 4_000;

/// At most this many hosts — a registry an operator fills by hand, not a
/// mirror of a marketplace.
pub const MAX_HOSTS: usize = 20;

fn is_false(b: &bool) -> bool {
    !*b
}

/// One host an operator added. Its key is NOT here: it lives under the row's
/// top-level `keySealed`, by this host's id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub preset: String,
    #[serde(default)]
    pub label: String,
    /// The operator's base URL, for a preset with no fixed base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `custom` only — which wire shape the endpoint speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire: Option<String>,
    /// `custom` only — the decide route, when it is not the wire's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The `llm_endpoints` id whose key this host borrows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_from: Option<String>,
    /// THE KEY CAME FROM A V1 ROW, saved before each host kept its own. v1
    /// showed the key field only for TypeSafe, so a key on an upgraded
    /// classifier or custom row is most likely TypeSafe's — and it is still
    /// sent to this host, as v1 sent it, until the operator replaces or
    /// removes it. The host says so rather than hiding it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub legacy_key: bool,
}

/// THE PICK: one decision model on one host. `endpoint` names the
/// Language-models endpoint for a pick on the built-in host (the model id is
/// then that endpoint's, whole — `llama3:8b` is never split at its colon). A
/// built-in pick with no `endpoint` is the v1 form, `endpoint:model` or a
/// bare id, resolved exactly as v1 resolved it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The whole registry, in memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DecideState {
    /// Host id → host.
    pub hosts: BTreeMap<String, Host>,
    /// Host id → sealed key. A cleared seal (the empty string secret-health's
    /// leaf clear writes) is NO key, and is never carried here.
    pub keys: BTreeMap<String, String>,
    /// None is Off.
    pub pick: Option<Pick>,
    pub timeout_ms: Option<i64>,
    /// Read from a v1 row: the next save writes the upgrade.
    pub from_v1: bool,
}

impl DecideState {
    pub fn timeout(&self) -> u64 {
        self.timeout_ms
            .filter(|t| *t > 0)
            .map(|t| (t as u64).clamp(250, 60_000))
            .unwrap_or(DEFAULT_TIMEOUT_MS)
    }

    /// Does this host hold a key of its own?
    pub fn has_key(&self, id: &str) -> bool {
        self.keys.get(id).is_some_and(|k| !k.is_empty())
    }

    /// The hosts in the order a person reads them: by label, then id.
    pub fn hosts_in_order(&self) -> Vec<(&String, &Host)> {
        let mut out: Vec<(&String, &Host)> = self.hosts.iter().collect();
        out.sort_by(|a, b| {
            a.1.label
                .to_lowercase()
                .cmp(&b.1.label.to_lowercase())
                .then_with(|| a.0.cmp(b.0))
        });
        out
    }
}

/// The wire a host speaks: the declared one where its preset asks for a
/// declaration, the preset's own otherwise. An unknown declared wire answers
/// None — a host naming a protocol we do not speak must not fall through to a
/// different one.
pub fn host_wire(host: &Host, meta: &DecideProviderMeta) -> Option<&'static str> {
    if !meta.needs_wire {
        return Some(meta.wire);
    }
    let declared = host.wire.as_deref()?;
    ALL_WIRES.into_iter().find(|w| *w == declared)
}

/// IS THE PORT SWITCHED OFF — no pick at all? That and nothing else.
///
/// NOT THE SAME QUESTION AS "can the pick be used", and the difference is the
/// census. A pick whose host was removed, whose borrowed key is gone or that
/// needs a key is a port that is ON and failing, and the sites measuring it
/// keep recording their silences so the census says "silent on N of N"
/// beside a pick that needs fixing. Only a port nobody switched on records
/// nothing. A v1 row whose provider is `off`, absent, unparseable or unknown
/// upgrades to no pick, so it is Off here exactly as it was there.
pub fn port_off(state: &DecideState) -> bool {
    state.pick.is_none()
}

// ── Reading the row ──────────────────────────────────────────────────────────

/// Is this a host id an operator's host can have? A slug of 1–40 characters
/// starting with a letter or digit; `off` and the built-in host are reserved.
pub fn valid_host_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && id != "off"
        && id != BUILTIN_HOST
}

/// The row as state: v2 read as it is, anything else upgraded.
pub fn read_state(row: &Value) -> DecideState {
    if row.get("v").and_then(Value::as_i64) == Some(2) {
        read_v2(row)
    } else {
        upgrade_v1(row)
    }
}

fn read_v2(row: &Value) -> DecideState {
    let hosts: BTreeMap<String, Host> = row
        .get("hosts")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter(|(id, _)| valid_host_id(id))
                .filter_map(|(id, h)| {
                    serde_json::from_value::<Host>(h.clone())
                        .ok()
                        .map(|h| (id.clone(), h))
                })
                .collect()
        })
        .unwrap_or_default();
    // A key whose host is gone is dropped from the state, so the next save
    // drops it from the row. A seal that is not a non-empty string — the
    // empty string a leaf clear writes, or a whole map an older release's
    // key save replaced with one string — is no key.
    let keys: BTreeMap<String, String> = row
        .get("keySealed")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter(|(id, _)| hosts.contains_key(*id))
                .filter_map(|(id, k)| {
                    k.as_str()
                        .filter(|k| !k.is_empty())
                        .map(|k| (id.clone(), k.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let pick = row
        .get("use")
        .filter(|u| !u.is_null())
        .and_then(|u| serde_json::from_value::<Pick>(u.clone()).ok());
    DecideState {
        hosts,
        keys,
        pick,
        timeout_ms: row.get("timeoutMs").and_then(Value::as_i64),
        from_v1: false,
    }
}

/// UPGRADE A V1 ROW, PURE. Every case is tabled in the design and pinned by
/// `v1_rows_upgrade_exactly`:
///
///   off / absent / unparseable / unknown → no hosts, no pick
///   jev     → host `typesafe` with the key; pick {typesafe, model}
///   tei     → host `tei` with url and key (legacyKey when keyed); pick {tei}
///   custom  → host `custom` with url, wire and key (legacyKey when keyed);
///             pick {custom, model}. An unknown or absent wire is carried as
///             it was, so the pick stays unusable exactly as v1 said.
///   gateway → no host (the built-in host is always there); pick
///             {providers, model} with NO endpoint, so the legacy chat bytes
///             are kept
///   a key on any other row (gateway, off, unknown) was never sent anywhere:
///             v1 showed the key field only for TypeSafe, so it goes to an
///             inactive `typesafe` host marked legacyKey — neither lost nor
///             sent
///
/// A PICK THAT V1 WOULD HAVE FAILED STAYS A PICK. A chosen provider with no
/// model, key or URL was on and failing in v1 — its sites recorded silences —
/// and the upgrade keeps it so (a pick naming a host, unusable as written)
/// rather than turning it Off and hiding the failure from the census.
///
/// The ciphertext is copied byte for byte: no re-seal, and no plaintext in
/// memory. `url` on a jev row is dropped; v1 never read it.
pub fn upgrade_v1(row: &Value) -> DecideState {
    let v1: DecideConfig = serde_json::from_value(row.clone()).unwrap_or_default();
    let key = v1.key_sealed.clone().filter(|k| !k.is_empty());
    let model = v1.model.clone().filter(|m| !m.trim().is_empty());
    let mut s = DecideState {
        timeout_ms: v1.timeout_ms,
        from_v1: true,
        ..Default::default()
    };
    let host = |s: &mut DecideState, id: &str, h: Host, key: Option<String>| {
        if let Some(k) = key {
            s.keys.insert(id.to_string(), k);
        }
        s.hosts.insert(id.to_string(), h);
    };
    match v1.provider.as_str() {
        "jev" => {
            host(
                &mut s,
                "typesafe",
                Host {
                    preset: "typesafe".into(),
                    label: "TypeSafe".into(),
                    ..Default::default()
                },
                key,
            );
            s.pick = Some(Pick {
                host: "typesafe".into(),
                endpoint: None,
                model,
            });
        }
        "tei" => {
            host(
                &mut s,
                "tei",
                Host {
                    preset: "tei".into(),
                    label: "Self-hosted classifier".into(),
                    url: v1.url.clone(),
                    legacy_key: key.is_some(),
                    ..Default::default()
                },
                key,
            );
            s.pick = Some(Pick {
                host: "tei".into(),
                endpoint: None,
                model: None,
            });
        }
        "custom" => {
            host(
                &mut s,
                "custom",
                Host {
                    preset: "custom".into(),
                    label: "Custom endpoint".into(),
                    url: v1.url.clone(),
                    wire: v1.wire.clone(),
                    legacy_key: key.is_some(),
                    ..Default::default()
                },
                key,
            );
            s.pick = Some(Pick {
                host: "custom".into(),
                endpoint: None,
                model,
            });
        }
        other => {
            if other == "gateway" {
                s.pick = Some(Pick {
                    host: BUILTIN_HOST.into(),
                    endpoint: None,
                    model,
                });
            }
            if key.is_some() {
                host(
                    &mut s,
                    "typesafe",
                    Host {
                        preset: "typesafe".into(),
                        label: "TypeSafe".into(),
                        legacy_key: true,
                        ..Default::default()
                    },
                    key,
                );
            }
        }
    }
    s
}

/// The state as the row stores it.
pub fn state_value(s: &DecideState) -> Value {
    let mut row = Map::new();
    row.insert("v".into(), json!(2));
    let hosts: Map<String, Value> = s
        .hosts
        .iter()
        .map(|(id, h)| (id.clone(), serde_json::to_value(h).unwrap_or(Value::Null)))
        .collect();
    row.insert("hosts".into(), Value::Object(hosts));
    let keys: Map<String, Value> = s
        .keys
        .iter()
        .filter(|(id, k)| !k.is_empty() && s.hosts.contains_key(*id))
        .map(|(id, k)| (id.clone(), json!(k)))
        .collect();
    if !keys.is_empty() {
        row.insert("keySealed".into(), Value::Object(keys));
    }
    row.insert(
        "use".into(),
        s.pick
            .as_ref()
            .and_then(|p| serde_json::to_value(p).ok())
            .unwrap_or(Value::Null),
    );
    if let Some(t) = s.timeout_ms {
        row.insert("timeoutMs".into(), json!(t));
    }
    Value::Object(row)
}

fn defaults_value() -> Value {
    json!({"v": 2, "hosts": {}, "use": null})
}

/// The registry, for an admin read: the row as it is now.
pub async fn get_state(pg: &PgPool) -> DecideState {
    read_state(&get_setting(pg, KEY, Value::Null).await)
}

/// The registry on the hot path — every decision a site asks reads it, so it
/// rides the settings serve window (15s). Every write drops the window, so a
/// save takes effect on the next decision.
pub async fn get_state_hot(pg: &PgPool) -> DecideState {
    read_state(&get_setting_hot(pg, KEY, Value::Null).await)
}

/// FOLD AN EDIT ONTO THE REGISTRY UNDER ITS ROW LOCK, and write v2 — the one
/// writer of this row. A v1 row is upgraded inside the lock, so the upgrade
/// is written by the first save and by nothing else.
pub async fn update_state<T>(
    pg: &PgPool,
    fold: impl FnOnce(&mut DecideState) -> Result<T, String>,
) -> Result<(T, DecideState), UpdateError> {
    update_setting_locked(pg, KEY, defaults_value(), |row| {
        let mut s = read_state(row);
        let out = fold(&mut s)?;
        s.from_v1 = false;
        *row = state_value(&s);
        Ok((out, s))
    })
    .await
}

// ── Editing hosts (pure) ─────────────────────────────────────────────────────

/// A slug of a label: lowercase letters and digits, runs of anything else
/// folded to one hyphen, trimmed to 40. "Lab Ollama" → `lab-ollama`.
pub fn slug_of(label: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in label.trim().chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.truncate(40);
    out.trim_end_matches('-').to_string()
}

/// A fresh host id for `label`: its slug, or `<slug>-2`, `-3`… when taken.
/// A label with no letters or digits becomes `host`.
pub fn fresh_id(s: &DecideState, label: &str) -> String {
    let mut base = slug_of(label);
    if base.is_empty() || base == "off" || base == BUILTIN_HOST {
        base = if base.is_empty() {
            "host".into()
        } else {
            format!("{base}-host")
        };
    }
    base.truncate(36);
    let base = base.trim_end_matches('-').to_string();
    if !s.hosts.contains_key(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let id = format!("{base}-{n}");
        if !s.hosts.contains_key(&id) {
            return id;
        }
        n += 1;
    }
}

/// Is `label` already a host's label (case and surrounding space ignored),
/// other than `except`'s own?
pub fn label_taken(s: &DecideState, label: &str, except: Option<&str>) -> bool {
    let want = label.trim().to_lowercase();
    s.hosts
        .iter()
        .any(|(id, h)| Some(id.as_str()) != except && h.label.trim().to_lowercase() == want)
}

/// Remove a host and everything that is its alone: its key (keys never pass
/// from one host to another — a removed host's key is deleted with it) and,
/// with `force`, the pick that ran on it. Without force a host in use is
/// refused.
pub fn remove_host(s: &mut DecideState, id: &str, force: bool) -> Result<bool, String> {
    if !s.hosts.contains_key(id) {
        return Ok(false);
    }
    let in_use = s.pick.as_ref().is_some_and(|p| p.host == id);
    if in_use && !force {
        return Err(IN_USE.into());
    }
    s.hosts.remove(id);
    s.keys.remove(id);
    if in_use {
        s.pick = None;
    }
    Ok(true)
}

/// The 409 a removal of the host in use answers.
pub const IN_USE: &str = "This host runs the decision model. Removing it turns decisions off: every site runs its own path.";

/// DOES MOVING A HOST FROM `old` TO `new` TAKE IT TO ANOTHER ORIGIN — another
/// scheme, host or port? A host's own key was saved for the origin it
/// pointed at, so a move drops it (`repoint`): the same rule a borrowed key
/// lives by, and the one an MCP server's credentials live by when its URL
/// moves. A path change on the same origin is the same service, and keeps
/// it. A URL that does not parse, or none at all, is an origin of its own.
pub fn moves_origin(old: Option<&str>, new: Option<&str>) -> bool {
    let origin = |u: Option<&str>| u.and_then(talaria_gateway::provider::url_origin);
    origin(old) != origin(new)
}

/// POINT HOST `id` AT `url`, dropping its own key (and the v1-key marker)
/// when the move changes its origin — keys never go anywhere they were not
/// saved for. Answers whether a key was dropped. A key sent in the same edit
/// is written after this, so it stays. Pure.
pub fn repoint(s: &mut DecideState, id: &str, host: &mut Host, url: Option<String>) -> bool {
    let moved = moves_origin(host.url.as_deref(), url.as_deref());
    host.url = url;
    if !moved {
        return false;
    }
    host.legacy_key = false;
    s.keys.remove(id).is_some_and(|k| !k.is_empty())
}

// ── The legacy (v1) wire, folded onto v2 ─────────────────────────────────────

/// The v1 `config` the PR-2 panel reads, derived from the pick and its host.
pub fn legacy_view(s: &DecideState, endpoint_name: impl Fn(&str) -> Option<String>) -> Value {
    let mut m = Map::new();
    let off = |mut m: Map<String, Value>, s: &DecideState| {
        m.insert("provider".into(), json!("off"));
        if let Some(t) = s.timeout_ms {
            m.insert("timeoutMs".into(), json!(t));
        }
        m.insert("hasKey".into(), json!(false));
        Value::Object(m)
    };
    let Some(pick) = &s.pick else {
        return off(m, s);
    };
    if pick.host == BUILTIN_HOST {
        m.insert("provider".into(), json!("gateway"));
        // The endpoint form, spelled as v1 spelled a pick: endpoint:model.
        let model = match (&pick.endpoint, &pick.model) {
            (Some(ep), Some(model)) => Some(format!(
                "{}:{model}",
                endpoint_name(ep).unwrap_or_else(|| ep.clone())
            )),
            (_, model) => model.clone(),
        };
        if let Some(model) = model {
            m.insert("model".into(), json!(model));
        }
        if let Some(t) = s.timeout_ms {
            m.insert("timeoutMs".into(), json!(t));
        }
        m.insert("hasKey".into(), json!(false));
        return Value::Object(m);
    }
    let Some(host) = s.hosts.get(&pick.host) else {
        return off(m, s);
    };
    let provider = match host.preset.as_str() {
        "typesafe" => "jev",
        "tei" => "tei",
        _ => "custom",
    };
    m.insert("provider".into(), json!(provider));
    if provider != "jev" {
        let url = host
            .url
            .clone()
            .or_else(|| meta_of(&host.preset).and_then(|p| p.base).map(String::from));
        if let Some(url) = url {
            m.insert("url".into(), json!(url));
        }
    }
    if let Some(model) = &pick.model {
        m.insert("model".into(), json!(model));
    }
    if provider == "custom" {
        let wire = host.wire.clone().or_else(|| {
            meta_of(&host.preset)
                .filter(|p| !p.needs_wire)
                .map(|p| p.wire.to_string())
        });
        if let Some(wire) = wire {
            m.insert("wire".into(), json!(wire));
        }
    }
    if let Some(t) = s.timeout_ms {
        m.insert("timeoutMs".into(), json!(t));
    }
    m.insert("hasKey".into(), json!(s.has_key(&pick.host)));
    Value::Object(m)
}

/// The patch the v1 panel sends. Absent (leave the field alone) is distinct
/// from null (clear it) — the nested `Option<Option<_>>` is that distinction.
pub struct DecidePatch {
    pub provider: Option<String>,
    pub url: Option<Option<String>>,
    pub model: Option<Option<String>>,
    pub wire: Option<Option<String>>,
    pub api_key: Option<Option<String>>,
    pub timeout_ms: Option<Option<i64>>,
}

/// The legacy id, preset and label a v1 provider id means. None for `off`
/// and `gateway`, which have no host.
fn legacy_ids(provider: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match provider {
        "jev" => Some(("typesafe", "typesafe", "TypeSafe")),
        "tei" => Some(("tei", "tei", "Self-hosted classifier")),
        "custom" => Some(("custom", "custom", "Custom endpoint")),
        _ => None,
    }
}

/// The host a v1 provider id means: the one under that provider's legacy id
/// (`typesafe`, `tei`, `custom` — what the upgrade writes), made when there
/// is none. NEVER A HOST AN OPERATOR ADDED under another id: the v1 panel
/// would point it, and the key it holds, wherever its next URL save says. A
/// legacy id taken by a host of another preset gets a fresh id instead.
fn legacy_host(s: &mut DecideState, provider: &str) -> Option<String> {
    let (preset, id, label) = legacy_ids(provider)?;
    if s.hosts.get(id).is_some_and(|h| h.preset == preset) {
        return Some(id.to_string());
    }
    // A fresh legacy host made by an earlier v1 save (`typesafe-2` when the
    // id was taken) is found again by its label and preset.
    if let Some((found, _)) = s
        .hosts
        .iter()
        .find(|(hid, h)| h.preset == preset && h.label == label && hid.starts_with(id))
    {
        return Some(found.clone());
    }
    let fresh = if s.hosts.contains_key(id) {
        fresh_id(s, label)
    } else {
        id.to_string()
    };
    s.hosts.insert(
        fresh.clone(),
        Host {
            preset: preset.into(),
            label: label.into(),
            ..Default::default()
        },
    );
    Some(fresh)
}

/// FOLD A V1 PATCH ONTO V2 — how the PR-2 panel's PUT keeps working on an
/// upgraded row. `provider` moves the pick to that provider's host (made when
/// absent); `url` and `wire` land on the picked host; `model` on the pick;
/// `apiKey` (already sealed) on the picked host's key, with `null` keeping v1's
/// clear-the-key meaning. A key saved for `off` or `gateway` — which the panel
/// never offers — goes to an inactive TypeSafe host, as the upgrade puts one.
///
/// THE NULLS A PROVIDER SWITCH SENDS reset v1's one row; on v2 each host
/// keeps its own URL and wire, so a switch leaves them where they are. A URL
/// save that moves the host to another origin drops the key it holds
/// (`repoint`), as the hosts route does.
pub fn apply_legacy_patch(
    s: &mut DecideState,
    patch: DecidePatch,
    key_sealed: Option<Option<String>>,
) -> Result<(), String> {
    if let Some(provider) = patch.provider.as_deref() {
        match provider {
            "off" => s.pick = None,
            "gateway" => {
                s.pick = Some(Pick {
                    host: BUILTIN_HOST.into(),
                    ..Default::default()
                })
            }
            "jev" | "tei" | "custom" => {
                if s.hosts.len() >= MAX_HOSTS && !legacy_host_exists(s, provider) {
                    return Err(format!("At most {MAX_HOSTS} decision hosts."));
                }
                let id = legacy_host(s, provider).unwrap_or_default();
                let keep_model = s
                    .pick
                    .as_ref()
                    .filter(|p| p.host == id)
                    .and_then(|p| p.model.clone());
                s.pick = Some(Pick {
                    host: id,
                    endpoint: None,
                    model: keep_model,
                });
            }
            other => return Err(format!("\"{other}\" is not a decision provider")),
        }
    }
    let picked = s
        .pick
        .as_ref()
        .map(|p| p.host.clone())
        .filter(|h| s.hosts.contains_key(h));
    let switching = patch.provider.is_some();
    if let Some(id) = &picked
        && let Some(mut h) = s.hosts.get(id).cloned()
    {
        let configurable = meta_of(&h.preset).is_some_and(|m| m.needs_url());
        if let Some(url) = patch.url.clone()
            && configurable
            && !(switching && url.is_none())
        {
            repoint(s, id, &mut h, url.filter(|u| !u.trim().is_empty()));
        }
        if let Some(wire) = patch.wire.clone()
            && h.preset == "custom"
            && !(switching && wire.is_none())
        {
            h.wire = wire;
        }
        s.hosts.insert(id.clone(), h);
    }
    if let Some(model) = patch.model
        && let Some(p) = s.pick.as_mut()
    {
        p.model = model.filter(|m| !m.trim().is_empty());
        p.endpoint = None;
    }
    if let Some(sealed) = key_sealed {
        let target = match &picked {
            Some(id) => id.clone(),
            None => legacy_host(s, "jev").unwrap_or_default(),
        };
        if let Some(h) = s.hosts.get_mut(&target) {
            // A replaced or removed key is no longer the v1 one.
            h.legacy_key = false;
            if picked.is_none() && sealed.is_some() {
                // The inactive TypeSafe host a stray key goes to says so.
                h.legacy_key = true;
            }
            match sealed {
                Some(k) => {
                    h.key_from = None;
                    s.keys.insert(target, k);
                }
                None => {
                    s.keys.remove(&target);
                }
            }
        }
    }
    if let Some(t) = patch.timeout_ms {
        s.timeout_ms = t.map(|v| v.clamp(250, 60_000));
    }
    Ok(())
}

/// Would `legacy_host` find a host rather than make one?
fn legacy_host_exists(s: &DecideState, provider: &str) -> bool {
    let mut probe = s.clone();
    let before = probe.hosts.len();
    legacy_host(&mut probe, provider);
    probe.hosts.len() == before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(preset: &str, label: &str) -> Host {
        Host {
            preset: preset.into(),
            label: label.into(),
            ..Default::default()
        }
    }

    // ── The registry ─────────────────────────────────────────────────────────

    #[test]
    fn off_is_first_and_no_preset_is_ordered_or_flagged_as_recommended() {
        assert_eq!(DECIDE_PROVIDERS[0].id, "off");
        // Off, then Cloud A–Z, then Self-hosted and URL-inferred A–Z, then
        // Custom, then the built-in host — an order by kind and name, never
        // by preference.
        let rank = |p: &DecideProviderMeta| match (p.id, p.hosting, p.builtin) {
            ("off", _, _) => 0,
            (_, _, true) => 4,
            ("custom", _, _) => 3,
            (_, Hosting::Cloud, _) => 1,
            _ => 2,
        };
        let mut sorted: Vec<&DecideProviderMeta> = DECIDE_PROVIDERS.iter().collect();
        sorted.sort_by(|a, b| {
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        let want: Vec<&str> = sorted.iter().map(|p| p.id).collect();
        let got: Vec<&str> = DECIDE_PROVIDERS.iter().map(|p| p.id).collect();
        assert_eq!(got, want);
        // Ids are unique, and no label or sub-line recommends anything.
        let mut ids = got.clone();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), got.len(), "a preset id is repeated");
        for p in DECIDE_PROVIDERS {
            for text in [p.label, p.sub] {
                let t = text.to_lowercase();
                assert!(
                    !t.contains("recommend") && !t.contains("default") && !t.contains("best"),
                    "{}: {text}",
                    p.id
                );
            }
        }
        // Exactly one built-in host, and it is the reserved id.
        let builtins: Vec<&str> = DECIDE_PROVIDERS
            .iter()
            .filter(|p| p.builtin)
            .map(|p| p.id)
            .collect();
        assert_eq!(builtins, vec![BUILTIN_HOST]);
    }

    #[test]
    fn every_preset_has_a_catalog_or_a_documented_list_or_says_it_needs_neither() {
        for p in DECIDE_PROVIDERS.iter().filter(|p| p.id != "off") {
            match (&p.catalog, p.fallback_models.is_empty()) {
                (Some(c), _) => assert!(
                    crate::sources::SOURCES
                        .iter()
                        .any(|s| s.fixture == c.fixture),
                    "{}: its catalog fixture has no row in sources.rs",
                    p.id
                ),
                (None, false) => assert!(
                    p.fallback_source.is_some_and(|u| u.starts_with("https://")),
                    "{}: documented ids with no page documenting them",
                    p.id
                ),
                // custom reads by its declared wire; the built-in host lists
                // the endpoints on Language models.
                (None, true) => assert!(
                    p.id == "custom" || p.builtin,
                    "{}: no catalog and no documented ids",
                    p.id
                ),
            }
            if !p.fallback_models.is_empty() {
                assert!(p.fallback_source.is_some(), "{}", p.id);
            }
        }
    }

    #[test]
    fn every_documented_id_is_named_on_the_page_it_cites_and_that_page_is_committed() {
        // A FALLBACK LIST IS NOT OUR LIST: each id is one the cited page
        // itself names, and the page is a fixture, so a re-capture that drops
        // an id fails here.
        for p in DECIDE_PROVIDERS
            .iter()
            .filter(|p| !p.fallback_models.is_empty())
        {
            let cited = p.fallback_source.expect("a page");
            let row = crate::sources::SOURCES
                .iter()
                .find(|s| s.url == cited || s.url == format!("{cited}.md"))
                .unwrap_or_else(|| panic!("{}: {cited} is not committed", p.id));
            let page = crate::sources::tests::fixture_text(row.fixture);
            for id in p.fallback_models {
                assert!(
                    page.contains(&format!("`{id}`")) || page.contains(&format!("\"{id}\"")),
                    "{}: {id} is not named on {cited}",
                    p.id
                );
            }
        }
    }

    /// One router preset, as pinned: its hosting, its fixed base or the
    /// prefill for the operator's URL, its route, its key and borrow rule, its
    /// catalog (URL, auth, and whether a host's reply was observed), and its
    /// documented ids.
    struct Pinned {
        id: &'static str,
        hosting: Hosting,
        base: Option<&'static str>,
        default_url: Option<&'static str>,
        path: &'static str,
        key: KeyNeed,
        slugs: &'static [&'static str],
        catalog: Option<(&'static str, CatalogAuth, bool)>,
        fallback: &'static [&'static str],
    }

    #[test]
    fn every_router_preset_states_its_base_route_borrow_rule_and_catalog() {
        // EVERY ONE OF THE NINE, field for field. A catalog that is only
        // documented (no host's reply observed) says so: `observed` false.
        let all = [
            Pinned {
                id: "openrouter",
                hosting: Hosting::Cloud,
                base: Some("https://openrouter.ai"),
                default_url: None,
                path: "/api/v1/systemone",
                key: KeyNeed::Required,
                slugs: &["openrouter"],
                catalog: Some((
                    "/api/v1/models?output_modalities=decisions",
                    CatalogAuth::Public,
                    true,
                )),
                fallback: &[],
            },
            Pinned {
                id: "requesty",
                hosting: Hosting::Cloud,
                base: Some("https://router.requesty.ai"),
                default_url: None,
                path: "/v1/systemone",
                key: KeyNeed::Required,
                slugs: &[],
                catalog: Some(("/v1/models/decision", CatalogAuth::Public, true)),
                fallback: &[],
            },
            Pinned {
                id: "deepinfra",
                hosting: Hosting::Cloud,
                base: Some("https://api.deepinfra.com"),
                default_url: None,
                path: "/v1/systemone",
                key: KeyNeed::Required,
                slugs: &[],
                catalog: Some(("/models/list", CatalogAuth::Public, true)),
                fallback: &[],
            },
            Pinned {
                id: "fireworks",
                hosting: Hosting::Cloud,
                base: Some("https://api.fireworks.ai/inference"),
                default_url: None,
                path: "/v1/systemone",
                key: KeyNeed::Required,
                slugs: &[],
                catalog: None,
                fallback: &["accounts/fireworks/models/rune"],
            },
            Pinned {
                id: "baseten",
                hosting: Hosting::Cloud,
                base: Some("https://inference.baseten.co"),
                default_url: None,
                path: "/v1/systemone",
                key: KeyNeed::Required,
                slugs: &[],
                catalog: Some(("/v1/models", CatalogAuth::WithKey, false)),
                fallback: &[
                    "decision-models/baseten-bison-latest",
                    "decision-models/baseten-groundhog-latest",
                    "decision-models/baseten-elephant-9b-latest",
                    "decision-models/baseten-mammoth-27b-latest",
                    "decision-models/baseten-joey-2b-latest",
                ],
            },
            Pinned {
                id: "perplexity",
                hosting: Hosting::Cloud,
                base: Some("https://api.perplexity.ai"),
                default_url: None,
                path: "/v1/decisions",
                key: KeyNeed::Required,
                slugs: &[],
                catalog: None,
                fallback: &["pplx-decider-v1.3", "pplx-decider-flash-v1.3"],
            },
            Pinned {
                id: "ollama",
                hosting: Hosting::Inferred,
                base: None,
                default_url: Some("http://localhost:11434"),
                path: "/v1/systemone",
                key: KeyNeed::Optional,
                slugs: &[],
                // Docs-sourced: ollama.com's tags were observed, but the URL
                // is prefilled with a local server's, which were not.
                catalog: Some(("/api/tags", CatalogAuth::Public, false)),
                fallback: &[],
            },
            Pinned {
                id: "lmstudio",
                hosting: Hosting::SelfHosted,
                base: None,
                default_url: Some("http://localhost:1234"),
                path: "/v1/systemone",
                key: KeyNeed::Optional,
                slugs: &[],
                catalog: Some(("/api/v1/models", CatalogAuth::Public, false)),
                fallback: &[],
            },
            Pinned {
                id: "vllm",
                hosting: Hosting::Inferred,
                base: None,
                default_url: Some("http://localhost:8000"),
                path: "/v1/systemone",
                key: KeyNeed::Optional,
                slugs: &[],
                catalog: Some(("/v1/models", CatalogAuth::Public, false)),
                fallback: &[],
            },
        ];
        let public = presets_public();
        for want in &all {
            let p = meta_of(want.id).unwrap_or_else(|| panic!("{} is a preset", want.id));
            assert_eq!(p.hosting, want.hosting, "{}", want.id);
            assert_eq!(p.base, want.base, "{}", want.id);
            assert_eq!(p.default_url, want.default_url, "{}", want.id);
            assert_eq!(p.needs_url(), want.base.is_none(), "{}", want.id);
            assert_eq!(p.path, want.path, "{}", want.id);
            assert_eq!(p.wire, WIRE_SYSTEMONE, "{}", want.id);
            assert!(!p.needs_wire && p.needs_model && !p.builtin, "{}", want.id);
            assert_eq!(p.key, want.key, "{}", want.id);
            // Borrowing: the named slugs, and by origin — never a hostname.
            assert_eq!(p.borrow_slugs, want.slugs, "{}", want.id);
            assert!(p.borrow_by_origin, "{}", want.id);
            let got = p.catalog.map(|c| {
                let url = match c.url {
                    CatalogUrl::Relative(u) | CatalogUrl::Absolute(u) => u,
                };
                let observed = crate::sources::source_of(c.fixture)
                    .unwrap_or_else(|| panic!("{}: {} has no source row", want.id, c.fixture))
                    .observed;
                (url, c.auth, observed)
            });
            assert_eq!(got, want.catalog, "{}", want.id);
            assert_eq!(p.fallback_models, want.fallback, "{}", want.id);
            // The admin GET says the same, docs-sourced catalogs included.
            let shown = public.iter().find(|v| v["id"] == want.id).expect("listed");
            assert_eq!(shown["path"], json!(want.path), "{}", want.id);
            assert_eq!(shown["borrows"], json!(true), "{}", want.id);
            assert_eq!(
                shown["catalog"]["observed"],
                want.catalog.map_or(Value::Null, |c| json!(c.2)),
                "{}",
                want.id
            );
        }
        // Only OpenRouter's catalog states a route per model, and only
        // OpenRouter's keeps a row by it.
        for p in DECIDE_PROVIDERS {
            let (route, by_route) = match p.catalog.map(|c| c.read) {
                Some(CatalogRead::List {
                    route_field,
                    filter,
                    ..
                }) => (route_field, filter == Some(CatalogFilter::RouteStated)),
                _ => (None, false),
            };
            assert_eq!(route.is_some(), p.id == "openrouter", "{}", p.id);
            assert_eq!(by_route, p.id == "openrouter", "{}", p.id);
        }
    }

    #[test]
    fn a_catalog_is_observed_only_where_the_server_its_preset_points_at_was_captured() {
        // `observed` speaks for the server a preset points at: its fixed base,
        // or the server its URL is prefilled with. A capture from anywhere
        // else is no evidence about that server — ollama.com's tags, for a
        // preset prefilled with a local Ollama, would show a docs-sourced
        // reader as checked against a real reply.
        for p in DECIDE_PROVIDERS {
            let Some(c) = p.catalog else { continue };
            let source = crate::sources::source_of(c.fixture)
                .unwrap_or_else(|| panic!("{}: {} has no source row", p.id, c.fixture));
            if !source.observed {
                continue;
            }
            let at = match c.url {
                CatalogUrl::Absolute(url) => url.to_string(),
                CatalogUrl::Relative(path) => {
                    let server = p.base.or(p.default_url).unwrap_or_else(|| {
                        panic!("{}: observed, with no server it could be from", p.id)
                    });
                    format!("{server}{path}")
                }
            };
            assert_eq!(source.url, at, "{}: observed at another server", p.id);
        }
        // Ollama's cloud tags were observed; its preset, prefilled with a
        // local server, is pinned to the local docs and says docs-sourced.
        assert!(
            crate::sources::source_of("tests/fixtures/catalog/ollama-cloud-tags.json")
                .is_some_and(|s| s.observed)
        );
        let ollama = meta_of("ollama")
            .and_then(|m| m.catalog)
            .expect("a catalog");
        assert_eq!(
            ollama.fixture,
            "tests/fixtures/catalog/ollama-local-tags.json"
        );
        let public = presets_public();
        let shown = public.iter().find(|v| v["id"] == "ollama").expect("listed");
        assert_eq!(shown["catalog"]["observed"], json!(false));
    }

    #[test]
    fn every_dispatchable_preset_speaks_a_known_wire_that_serves_something() {
        for p in DECIDE_PROVIDERS.iter().filter(|p| p.id != "off") {
            assert!(ALL_WIRES.contains(&p.wire), "{} speaks {}", p.id, p.wire);
            assert!(!p.sheet().primitives.is_empty(), "{}", p.id);
        }
        assert!(meta_of("off").is_none());
        assert!(meta_of("").is_none());
        assert!(meta_of("jev").is_none(), "v1 ids are not presets");
        assert!(meta_of("typesafe").is_some());
        assert_eq!(
            addable_presets(),
            vec![
                "baseten",
                "deepinfra",
                "fireworks",
                "openrouter",
                "perplexity",
                "requesty",
                "typesafe",
                "lmstudio",
                "ollama",
                "tei",
                "vllm",
                "custom"
            ]
        );
    }

    #[test]
    fn every_wire_has_a_sheet_and_only_known_primitives_are_on_it() {
        for w in ALL_WIRES {
            let s = sheet(w);
            assert!(!s.primitives.is_empty(), "{w} serves nothing");
            for prim in s.primitives {
                assert!(["noul", "choice", "score"].contains(prim), "{w}: {prim}");
            }
        }
        assert_eq!(sheet(WIRE_PREDICT).primitives, &["noul", "choice"]);
        assert!(!sheet(WIRE_PREDICT).fans_out);
        assert_eq!(sheet(WIRE_SYSTEMONE).calibration, "native");
        assert_eq!(sheet(WIRE_CHAT).calibration, "logprobs");
        assert_eq!(sheet("grpc"), Sheet::NONE);
    }

    #[test]
    fn the_panels_provider_list_reads_exactly_what_it_read_before_hosts() {
        // The PR-2 panel keeps reading this until the hosts page replaces it.
        let got: Vec<(&str, &str, bool, bool, &[&str], bool, &str)> = providers_public()
            .iter()
            .map(|p| {
                (
                    p.id,
                    p.label,
                    p.needs_key,
                    p.needs_url,
                    p.primitives,
                    p.fans_out,
                    p.calibration,
                )
            })
            .collect();
        let all: &[&str] = &["noul", "choice", "score"];
        assert_eq!(
            got,
            vec![
                ("off", "Off", false, false, &[][..], false, "none"),
                ("jev", "TypeSafe (Jev)", true, false, all, true, "native"),
                (
                    "tei",
                    "Self-hosted classifier (TEI)",
                    false,
                    true,
                    &["noul", "choice"][..],
                    false,
                    "classifier"
                ),
                (
                    "gateway",
                    "A registered model",
                    false,
                    false,
                    all,
                    true,
                    "logprobs"
                ),
                (
                    "custom",
                    "Custom endpoint",
                    false,
                    true,
                    all,
                    true,
                    "native"
                ),
            ]
        );
    }

    #[test]
    fn host_ids_are_slugs_and_the_reserved_two_are_refused() {
        let forty = "a".repeat(40);
        let forty_one = "a".repeat(41);
        for ok in ["typesafe", "lab-ollama", "a", "x1-2", forty.as_str()] {
            assert!(valid_host_id(ok), "{ok}");
        }
        for bad in [
            "",
            "off",
            BUILTIN_HOST,
            "-lead",
            "Upper",
            "a.b",
            "a:b",
            "a b",
            "a/b",
            forty_one.as_str(),
        ] {
            assert!(!valid_host_id(bad), "{bad}");
        }
        assert_eq!(slug_of("Lab Ollama"), "lab-ollama");
        assert_eq!(slug_of("  TypeSafe!! (prod) "), "typesafe-prod");
        assert_eq!(slug_of("***"), "");
        let mut s = DecideState::default();
        assert_eq!(fresh_id(&s, "***"), "host");
        assert_eq!(fresh_id(&s, "Off"), "off-host");
        assert_eq!(fresh_id(&s, "Providers"), "providers-host");
        s.hosts.insert("lab".into(), h("custom", "Lab"));
        s.hosts.insert("lab-2".into(), h("custom", "Lab!"));
        assert_eq!(fresh_id(&s, "lab"), "lab-3");
        assert!(label_taken(&s, " lab ", None));
        assert!(!label_taken(&s, "lab", Some("lab")));
        let long = "Long ".repeat(20);
        for label in ["Lab Ollama", long.as_str(), "a", "Z9"] {
            assert!(valid_host_id(&fresh_id(&s, label)), "{label}");
        }
    }

    // ── The upgrade ──────────────────────────────────────────────────────────

    /// The row a state writes, for comparing whole.
    fn upgraded(row: Value) -> Value {
        state_value(&upgrade_v1(&row))
    }

    #[test]
    fn v1_rows_upgrade_exactly() {
        let k = "v2:AAAA:BBBB:the-sealed-key-bytes";
        let cases = [
            // Off, in every spelling.
            (Value::Null, json!({"v": 2, "hosts": {}, "use": null})),
            (
                json!({"provider": "off", "timeoutMs": 900}),
                json!({"v": 2, "hosts": {}, "use": null, "timeoutMs": 900}),
            ),
            (json!("garbage"), json!({"v": 2, "hosts": {}, "use": null})),
            (
                json!({"provider": 7}),
                json!({"v": 2, "hosts": {}, "use": null}),
            ),
            (
                json!({"provider": "nonsense"}),
                json!({"v": 2, "hosts": {}, "use": null}),
            ),
            // jev with a key and a model; its url is dropped (v1 never read it).
            (
                json!({"provider": "jev", "model": "jev-latest", "keySealed": k, "url": "https://x", "timeoutMs": 4000}),
                json!({"v": 2,
                    "hosts": {"typesafe": {"preset": "typesafe", "label": "TypeSafe"}},
                    "keySealed": {"typesafe": k},
                    "use": {"host": "typesafe", "model": "jev-latest"},
                    "timeoutMs": 4000}),
            ),
            // jev with no model and no key: chosen and failing, still a pick.
            (
                json!({"provider": "jev", "model": "  "}),
                json!({"v": 2,
                    "hosts": {"typesafe": {"preset": "typesafe", "label": "TypeSafe"}},
                    "use": {"host": "typesafe"}}),
            ),
            // tei with and without a key.
            (
                json!({"provider": "tei", "url": "http://tei:80", "keySealed": k}),
                json!({"v": 2,
                    "hosts": {"tei": {"preset": "tei", "label": "Self-hosted classifier", "url": "http://tei:80", "legacyKey": true}},
                    "keySealed": {"tei": k},
                    "use": {"host": "tei"}}),
            ),
            (
                json!({"provider": "tei", "url": "http://tei:80"}),
                json!({"v": 2,
                    "hosts": {"tei": {"preset": "tei", "label": "Self-hosted classifier", "url": "http://tei:80"}},
                    "use": {"host": "tei"}}),
            ),
            // custom with a known, an unknown and an absent wire.
            (
                json!({"provider": "custom", "url": "https://c.example", "wire": "chat", "model": "m", "keySealed": k}),
                json!({"v": 2,
                    "hosts": {"custom": {"preset": "custom", "label": "Custom endpoint", "url": "https://c.example", "wire": "chat", "legacyKey": true}},
                    "keySealed": {"custom": k},
                    "use": {"host": "custom", "model": "m"}}),
            ),
            (
                json!({"provider": "custom", "url": "https://c.example", "wire": "grpc"}),
                json!({"v": 2,
                    "hosts": {"custom": {"preset": "custom", "label": "Custom endpoint", "url": "https://c.example", "wire": "grpc"}},
                    "use": {"host": "custom"}}),
            ),
            (
                json!({"provider": "custom", "url": "https://c.example"}),
                json!({"v": 2,
                    "hosts": {"custom": {"preset": "custom", "label": "Custom endpoint", "url": "https://c.example"}},
                    "use": {"host": "custom"}}),
            ),
            // gateway, endpoint:model and bare — no host, no endpoint.
            (
                json!({"provider": "gateway", "model": "ollama:llama3:8b"}),
                json!({"v": 2, "hosts": {}, "use": {"host": BUILTIN_HOST, "model": "ollama:llama3:8b"}}),
            ),
            (
                json!({"provider": "gateway", "model": "gpt-x"}),
                json!({"v": 2, "hosts": {}, "use": {"host": BUILTIN_HOST, "model": "gpt-x"}}),
            ),
            // A stray key on a gateway or an off row: parked, not sent.
            (
                json!({"provider": "gateway", "model": "gpt-x", "keySealed": k}),
                json!({"v": 2,
                    "hosts": {"typesafe": {"preset": "typesafe", "label": "TypeSafe", "legacyKey": true}},
                    "keySealed": {"typesafe": k},
                    "use": {"host": BUILTIN_HOST, "model": "gpt-x"}}),
            ),
            (
                json!({"provider": "off", "keySealed": k}),
                json!({"v": 2,
                    "hosts": {"typesafe": {"preset": "typesafe", "label": "TypeSafe", "legacyKey": true}},
                    "keySealed": {"typesafe": k},
                    "use": null}),
            ),
            // A cleared seal (secret-health's leaf clear writes "") is no key.
            (
                json!({"provider": "jev", "model": "jev-latest", "keySealed": ""}),
                json!({"v": 2,
                    "hosts": {"typesafe": {"preset": "typesafe", "label": "TypeSafe"}},
                    "use": {"host": "typesafe", "model": "jev-latest"}}),
            ),
        ];
        for (v1, want) in cases {
            let got = upgraded(v1.clone());
            assert_eq!(got, want, "{v1}");
            // THE CIPHERTEXT IS THE SAME BYTES, wherever the case put it.
            if v1.get("keySealed").and_then(Value::as_str) == Some(k) {
                let seals: Vec<&str> = got["keySealed"]
                    .as_object()
                    .expect("the key moved under keySealed")
                    .values()
                    .filter_map(Value::as_str)
                    .collect();
                assert_eq!(seals, vec![k], "{v1}");
            }
            assert!(upgrade_v1(&v1).from_v1);
        }
    }

    #[test]
    fn a_v2_row_reads_back_as_itself() {
        let row = json!({"v": 2,
            "hosts": {
                "typesafe": {"preset": "typesafe", "label": "TypeSafe"},
                "lab": {"preset": "custom", "label": "Lab", "url": "http://10.0.0.5:8080", "wire": "systemone", "path": "/v1/decisions", "keyFrom": "0b4f3c1e-0000-4000-8000-000000000001"},
            },
            "keySealed": {"typesafe": "sealed-1"},
            "use": {"host": "lab", "model": "m"},
            "timeoutMs": 5000});
        let s = read_state(&row);
        assert!(!s.from_v1);
        assert_eq!(state_value(&s), row, "upgrading v2 is the identity");
        // An endpoint-form pick round-trips with its endpoint.
        let ep = json!({"v": 2, "hosts": {}, "use": {"host": BUILTIN_HOST, "endpoint": "e1", "model": "llama3:8b"}});
        assert_eq!(state_value(&read_state(&ep)), ep);
    }

    #[test]
    fn a_v2_rows_bad_parts_read_as_absent_rather_than_as_something_worse() {
        let s = read_state(&json!({"v": 2,
            "hosts": {
                "ok": {"preset": "custom", "label": "OK"},
                "Bad Id": {"preset": "custom", "label": "x"},
                "providers": {"preset": "custom", "label": "y"},
                "broken": 7,
            },
            // A key for a host that is gone, an emptied seal, a non-string.
            "keySealed": {"ok": "", "gone": "sealed", "broken": 5},
            "use": {"nohost": true}}));
        assert_eq!(s.hosts.keys().collect::<Vec<_>>(), vec!["ok"]);
        assert!(s.keys.is_empty(), "{:?}", s.keys);
        assert!(!s.has_key("ok"), "an emptied seal is no key");
        assert_eq!(s.pick, None);
        // An older release's key save replaced the map with one string: no
        // host has a key, and none is guessed at.
        let s = read_state(
            &json!({"v": 2, "hosts": {"t": {"preset": "typesafe", "label": "T"}},
            "keySealed": "one-string", "provider": "jev", "model": "jev-latest"}),
        );
        assert!(s.keys.is_empty());
        assert_eq!(s.pick, None, "v1 fields on a v2 row are ignored");
    }

    #[test]
    fn an_older_release_reads_a_v2_row_as_off_and_its_public_view_carries_no_seal() {
        // What the previous release does with this row, by its own code: the
        // v1 struct and the fallback `get_decide_config` used, then its
        // `port_off` (meta_of on the provider; `off` and unknown are Off).
        let older_port_off = |row: &Value| {
            let cfg: DecideConfig = serde_json::from_value(row.clone()).unwrap_or(DecideConfig {
                provider: "off".into(),
                ..Default::default()
            });
            !["jev", "tei", "gateway", "custom"].contains(&cfg.provider.as_str())
        };
        let mut s = DecideState::default();
        s.hosts.insert("typesafe".into(), h("typesafe", "TypeSafe"));
        s.hosts.insert("lab".into(), h("custom", "Lab"));
        s.keys.insert("typesafe".into(), "SEAL-ONE".into());
        s.keys.insert("lab".into(), "SEAL-TWO".into());
        s.pick = Some(Pick {
            host: "typesafe".into(),
            endpoint: None,
            model: Some("jev-latest".into()),
        });
        let row = state_value(&s);
        assert!(older_port_off(&row), "an older release reads Off");
        // Its redacted view strips the top-level `keySealed` — every seal.
        let public = talaria_gateway::settings::public_of(row.clone());
        let text = public.to_string();
        assert!(
            !text.contains("SEAL-ONE") && !text.contains("SEAL-TWO"),
            "{text}"
        );
        // With no keys at all it still reads Off.
        s.keys.clear();
        assert!(older_port_off(&state_value(&s)));
    }

    #[test]
    fn only_a_missing_pick_is_off_and_a_broken_one_is_on() {
        let mut s = DecideState::default();
        assert!(port_off(&s));
        // A pick on a host that is gone, a host with no key, a model nobody
        // named: each on, and failing.
        for pick in [
            Pick {
                host: "gone".into(),
                ..Default::default()
            },
            Pick {
                host: "typesafe".into(),
                ..Default::default()
            },
            Pick {
                host: BUILTIN_HOST.into(),
                ..Default::default()
            },
        ] {
            s.pick = Some(pick);
            assert!(!port_off(&s));
        }
    }

    #[test]
    fn removing_a_host_takes_its_key_and_refuses_the_one_in_use_without_force() {
        let mut s = DecideState::default();
        s.hosts.insert("a".into(), h("typesafe", "A"));
        s.hosts.insert("b".into(), h("custom", "B"));
        s.keys.insert("a".into(), "seal-a".into());
        s.keys.insert("b".into(), "seal-b".into());
        s.pick = Some(Pick {
            host: "a".into(),
            ..Default::default()
        });
        assert_eq!(remove_host(&mut s, "a", false), Err(IN_USE.to_string()));
        assert!(s.has_key("a"));
        assert_eq!(remove_host(&mut s, "b", false), Ok(true));
        assert!(
            !s.keys.contains_key("b"),
            "a removed host's key goes with it"
        );
        assert_eq!(remove_host(&mut s, "b", false), Ok(false));
        assert_eq!(remove_host(&mut s, "a", true), Ok(true));
        assert_eq!(s.pick, None, "force turns decisions off");
        assert!(s.keys.is_empty());
        // And a write never carries a key for a host that is not there.
        s.keys.insert("ghost".into(), "seal".into());
        assert!(state_value(&s).get("keySealed").is_none());
    }

    #[test]
    fn the_timeout_clamps_and_an_absent_or_nonsense_value_takes_the_default() {
        let d = |t: Option<i64>| {
            DecideState {
                timeout_ms: t,
                ..Default::default()
            }
            .timeout()
        };
        assert_eq!(d(None), DEFAULT_TIMEOUT_MS);
        assert_eq!(d(Some(0)), DEFAULT_TIMEOUT_MS);
        assert_eq!(d(Some(-5)), DEFAULT_TIMEOUT_MS);
        assert_eq!(d(Some(10)), 250);
        assert_eq!(d(Some(900)), 900);
        assert_eq!(d(Some(999_999)), 60_000);
    }

    #[test]
    fn a_hosts_wire_is_its_presets_unless_it_declares_one_this_build_speaks() {
        let custom = meta_of("custom").unwrap();
        let typesafe = meta_of("typesafe").unwrap();
        let mut host = h("custom", "C");
        assert_eq!(host_wire(&host, custom), None, "no wire declared");
        host.wire = Some("predict".into());
        assert_eq!(host_wire(&host, custom), Some(WIRE_PREDICT));
        host.wire = Some("grpc".into());
        assert_eq!(host_wire(&host, custom), None);
        // A preset that knows its own wire ignores a declared one.
        assert_eq!(host_wire(&host, typesafe), Some(WIRE_SYSTEMONE));
    }

    // ── The v1 panel, on v2 ──────────────────────────────────────────────────

    fn patch() -> DecidePatch {
        DecidePatch {
            provider: None,
            url: None,
            model: None,
            wire: None,
            api_key: None,
            timeout_ms: None,
        }
    }

    #[test]
    fn the_v1_panels_patches_map_onto_hosts_and_the_pick() {
        let mut s = DecideState::default();
        // Provider change, as the panel sends it: provider plus nulls.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("jev".into()),
                url: Some(None),
                model: Some(None),
                wire: Some(None),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.hosts["typesafe"], h("typesafe", "TypeSafe"));
        assert_eq!(
            s.pick,
            Some(Pick {
                host: "typesafe".into(),
                ..Default::default()
            })
        );
        // The key, then the model.
        apply_legacy_patch(&mut s, patch(), Some(Some("seal-1".into()))).unwrap();
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                model: Some(Some("jev-latest".into())),
                timeout_ms: Some(Some(10)),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.keys["typesafe"], "seal-1");
        assert_eq!(
            s.pick.as_ref().unwrap().model.as_deref(),
            Some("jev-latest")
        );
        assert_eq!(s.timeout_ms, Some(250), "clamped as v1 clamped it");
        let v = legacy_view(&s, |_| None);
        assert_eq!(
            v,
            json!({"provider": "jev", "model": "jev-latest", "timeoutMs": 250, "hasKey": true})
        );

        // To custom: a host of its own, its url and wire land there.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("custom".into()),
                url: Some(None),
                model: Some(None),
                wire: Some(None),
                ..patch()
            },
            None,
        )
        .unwrap();
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                url: Some(Some("https://c.example".into())),
                wire: Some(Some("chat".into())),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.hosts["custom"].url.as_deref(), Some("https://c.example"));
        assert_eq!(s.hosts["custom"].wire.as_deref(), Some("chat"));
        assert_eq!(
            s.keys.get("custom"),
            None,
            "TypeSafe's key stayed on TypeSafe"
        );
        assert_eq!(
            legacy_view(&s, |_| None),
            json!({"provider": "custom", "url": "https://c.example", "wire": "chat", "timeoutMs": 250, "hasKey": false})
        );
        // Back to jev: the key is still TypeSafe's, and the model is asked again.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("jev".into()),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(legacy_view(&s, |_| None)["hasKey"], json!(true));
        // null clears the key, as v1's null did.
        apply_legacy_patch(&mut s, patch(), Some(None)).unwrap();
        assert!(!s.has_key("typesafe"));
        // gateway and off have no host.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("gateway".into()),
                ..patch()
            },
            None,
        )
        .unwrap();
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                model: Some(Some("ollama:llama3:8b".into())),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(
            legacy_view(&s, |_| None),
            json!({"provider": "gateway", "model": "ollama:llama3:8b", "timeoutMs": 250, "hasKey": false})
        );
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("off".into()),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.pick, None);
        assert_eq!(legacy_view(&s, |_| None)["provider"], json!("off"));
        // A host made by the hosts routes under the legacy id but another
        // preset is never reused for the wrong provider.
        let mut s = DecideState::default();
        s.hosts.insert("typesafe".into(), h("custom", "typesafe"));
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("jev".into()),
                ..patch()
            },
            None,
        )
        .unwrap();
        let picked = s.pick.as_ref().unwrap().host.clone();
        assert_ne!(picked, "typesafe");
        assert_eq!(s.hosts[&picked].preset, "typesafe");
    }

    #[test]
    fn a_hosts_own_key_stays_with_the_origin_it_was_saved_for() {
        // Same origin: a new path, a written default port, a trailing slash.
        for (old, new) in [
            ("http://10.0.0.5:8080", "http://10.0.0.5:8080/v2"),
            ("https://h.example", "https://H.example:443/"),
        ] {
            assert!(!moves_origin(Some(old), Some(new)), "{old} → {new}");
        }
        // Another origin: host, port, scheme; or no URL on either side.
        for (old, new) in [
            (Some("http://10.0.0.5:8080"), Some("http://10.0.0.6:8080")),
            (Some("http://10.0.0.5:8080"), Some("http://10.0.0.5:4000")),
            (Some("https://h.example"), Some("http://h.example")),
            (None, Some("http://h.example")),
            (Some("http://h.example"), None),
        ] {
            assert!(moves_origin(old, new), "{old:?} → {new:?}");
        }
        let mut s = DecideState::default();
        let mut lab = h("custom", "Lab");
        lab.url = Some("http://lab.internal".into());
        lab.legacy_key = true;
        s.keys.insert("lab".into(), "K".into());
        assert!(!repoint(
            &mut s,
            "lab",
            &mut lab,
            Some("http://lab.internal/v1".into())
        ));
        assert_eq!(s.keys.get("lab").map(String::as_str), Some("K"));
        assert!(lab.legacy_key);
        assert!(repoint(
            &mut s,
            "lab",
            &mut lab,
            Some("https://elsewhere.example".into())
        ));
        assert_eq!(
            s.keys.get("lab"),
            None,
            "K is not sent to elsewhere.example"
        );
        assert!(!lab.legacy_key);
        assert_eq!(lab.url.as_deref(), Some("https://elsewhere.example"));
    }

    #[test]
    fn the_v1_panel_never_repoints_an_operators_host_or_its_key() {
        // An operator's custom host with its own key; the pick is TypeSafe.
        let mut s = DecideState::default();
        let mut lab = h("custom", "Lab");
        lab.url = Some("http://lab.internal".into());
        s.hosts.insert("lab".into(), lab.clone());
        s.keys.insert("lab".into(), "K".into());
        s.hosts.insert("typesafe".into(), h("typesafe", "TypeSafe"));
        s.pick = Some(Pick {
            host: "typesafe".into(),
            endpoint: None,
            model: Some("jev-latest".into()),
        });
        // The panel switches to custom (provider plus nulls), then saves a URL.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                provider: Some("custom".into()),
                url: Some(None),
                model: Some(None),
                wire: Some(None),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.pick.as_ref().unwrap().host, "custom", "a host of its own");
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                url: Some(Some("https://elsewhere.example".into())),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.hosts["lab"], lab, "the operator's host is untouched");
        assert_eq!(s.keys.get("lab").map(String::as_str), Some("K"));
        assert_eq!(
            s.hosts["custom"].url.as_deref(),
            Some("https://elsewhere.example")
        );
        assert_eq!(s.keys.get("custom"), None);
    }

    #[test]
    fn a_v1_switch_keeps_each_hosts_address_and_a_url_save_elsewhere_drops_its_key() {
        // An upgraded v1 classifier row with the v1 key.
        let mut s = upgrade_v1(
            &json!({"provider": "tei", "url": "http://tei.internal:80", "keySealed": "K"}),
        );
        // Away to TypeSafe and back: the classifier keeps its URL and key.
        for provider in ["jev", "tei"] {
            apply_legacy_patch(
                &mut s,
                DecidePatch {
                    provider: Some(provider.into()),
                    url: Some(None),
                    model: Some(None),
                    wire: Some(None),
                    ..patch()
                },
                None,
            )
            .unwrap();
        }
        assert_eq!(
            s.hosts["tei"].url.as_deref(),
            Some("http://tei.internal:80")
        );
        assert_eq!(s.keys.get("tei").map(String::as_str), Some("K"));
        assert!(s.hosts["tei"].legacy_key);
        // A URL on the same origin keeps it; another origin drops it — unless
        // the same save carries a key, which is then the host's.
        let url = |u: &str| DecidePatch {
            url: Some(Some(u.into())),
            ..patch()
        };
        apply_legacy_patch(&mut s, url("http://tei.internal/"), None).unwrap();
        assert_eq!(s.keys.get("tei").map(String::as_str), Some("K"));
        apply_legacy_patch(&mut s, url("http://tei.other:80"), None).unwrap();
        assert_eq!(s.keys.get("tei"), None);
        assert!(!s.hosts["tei"].legacy_key);
        apply_legacy_patch(&mut s, url("http://tei.third"), Some(Some("K2".into()))).unwrap();
        assert_eq!(s.keys.get("tei").map(String::as_str), Some("K2"));
        // An explicit clear from the URL field still clears the URL.
        apply_legacy_patch(
            &mut s,
            DecidePatch {
                url: Some(None),
                ..patch()
            },
            None,
        )
        .unwrap();
        assert_eq!(s.hosts["tei"].url, None);
        assert_eq!(s.keys.get("tei"), None);
    }

    #[test]
    fn the_legacy_view_spells_an_endpoint_form_pick_as_v1_did() {
        let s = DecideState {
            pick: Some(Pick {
                host: BUILTIN_HOST.into(),
                endpoint: Some("e1".into()),
                model: Some("llama3:8b".into()),
            }),
            ..Default::default()
        };
        assert_eq!(
            legacy_view(&s, |id| (id == "e1").then(|| "ollama".to_string()))["model"],
            json!("ollama:llama3:8b")
        );
    }
}
