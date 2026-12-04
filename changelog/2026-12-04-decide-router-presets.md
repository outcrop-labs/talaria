- **Decision hosts can now be made from nine more presets: OpenRouter, Requesty, DeepInfra, Fireworks AI, Baseten, Perplexity, Ollama, LM Studio and vLLM.** Each has its own base or a URL you set, its own decide route, its own rule for borrowing a key from Language models, and its own way of finding decision models. None is ordered or marked as recommended, and adding one does not turn decisions on. All nine can be added through `POST /api/admin/decide/hosts` now. The Decision models page shows them once the hosts page replaces the current panel.
  - **Routes.** OpenRouter sends each model to the route its public catalog names for that model. A catalog row is kept only if its `endpoints` list includes the decisions route, and that entry is the route, whatever its position in the list. In the committed capture, 47 of the 48 rows qualify: `cloudflare/clairic` lists only the extractions route, so it is not offered. A model the catalog does not route goes to `/api/v1/systemone`, which OpenRouter documents for System One models. Perplexity takes the System One body at `/v1/decisions`. Every other preset uses `/v1/systemone` under its own base. Fireworks' base is `https://api.fireworks.ai/inference`.
  - **Finding models.** OpenRouter, Requesty, DeepInfra and Ollama read public catalogs that need no key:
    - OpenRouter's decision catalog.
    - Requesty's `/v1/models/decision`, with each model's `geolocation` and `data_retention`.
    - DeepInfra's `/models/list`, filtered on `type: "decision"`, with each model's `zdr` flag.
    - Ollama's `/api/tags`, filtered on the `decision` capability.

    The others work as follows:
    - Baseten reads `/v1/models` with a key and keeps the `decision-models/` slugs. Before a key, it offers the five slugs its docs list.
    - LM Studio reads `/api/v1/models` and keeps `type: "decision"`.
    - vLLM lists what its `/v1/models` serves.
    - Fireworks and Perplexity publish no catalog marker, so they offer the model ids their reference pages name: `accounts/fireworks/models/rune`, and `pplx-decider-v1.3` with `pplx-decider-flash-v1.3`.
  - **A catalog with no decision marker is listed whole.** Ollama documents no `capabilities` on a local server's tags, and only ollama.com's tags were observed carrying them. When no row in a catalog carries the marker its filter reads, every model is listed and the reply's new `caveat` says why. Without this, the server would appear to have no decision models.
  - **Borrowing a key.** A host borrows by provider slug, used only when the endpoint has no base URL of its own (OpenRouter), or by origin: an endpoint whose base URL has the same scheme, host and port as the host. Matching on the hostname alone is gone from the decide registry. DeepInfra, Fireworks and Perplexity, which Language models adds as custom endpoints, therefore lend their keys to their decision presets. An endpoint on plain `http`, on another port, or on a lookalike host lends nothing. An OpenRouter host that borrows an OpenRouter endpoint's key also carries that endpoint's no-train preferences (`data_collection: deny` and the US provider pool) in the request's `provider` field. This is the same path a borrowing System One host already took.
  - **A 404 on a catalog** quotes the host's body and then adds the next step: the host publishes no model catalog at that path, so type model ids from its docs.

  Verified: CI, through this PR's checks. The talaria-decide unit tests cover every new preset. Each fixture is listed in `sources.rs` with its public URL and capture date (2026-12-04, no key sent), and each row is marked observed (a reply a host served) or documented.
  - **Observed captures.** Requesty's decision catalog reads as its 13 ids, with geolocation and data retention. DeepInfra's model list reads as its 6 decision models with `zdr`, including the one whose `reported_type` is "custom". Ollama's cloud tags read as `clef:27b` only.
  - **Documented examples.** LM Studio's documented example offers nothing until a row has the documented `type: "decision"`, and is then read by `key`. vLLM's documented list reads every id. Baseten's catalog, assembled from its docs page's slug table, keeps only the `decision-models/` slugs, and its documented fallback equals that table.
  - **OpenRouter's capture.** It reads as 47 rows, without `cloudflare/clairic`, and every row is routed to `/api/alpha/decisions`. That includes the 8 rows that also list extractions, and a row that lists extractions first.
  - **Ollama without a marker.** Ollama's documented local tag list, which has no `capabilities`, lists every tag with the caveat.
  - **Routes.** A test pins each preset's route, OpenRouter's per-model route against its fallback, and a catalog route at another origin being ignored.
  - **Borrowing.** A test shows that each preset borrows from its own Language-models row and from no other. Plain http, another port, another host, a lookalike and a proxy are all refused.
  - **No-train.** The OpenRouter preset's request through a borrowed OpenRouter key carries `data_collection: deny` and the US pool.
  - **404 notes.** TypeSafe's and Requesty's observed 404 bodies are quoted, followed by the next step, which is never clipped.
  - **Fallback ids.** Each fallback id is named on the committed page it cites.
  - **Registry.** A test pins every preset field for field, and shows that no preset is ordered or flagged as recommended.
  - **Route test.** A talaria-routes-admin test shows that DeepInfra, Fireworks, Perplexity and OpenRouter each borrow only from their own row.
  - **Live test.** A new live test in `decide_hosts_live` adds all nine presets through `POST /api/admin/decide/hosts`. Each borrows its key from an endpoint at its own origin, reads "Key from Language models" and shows its route. A borrow from another origin is a 400. A catalog read answered 404 carries the next step.
