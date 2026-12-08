// What Models › Decision models says about its hosts, its picker, a Test and
// each census row — every helper and every branch, pinned against the shapes
// GET /api/admin/decide and the host routes answer.
import { describe, expect, it } from 'vitest'
import {
  BUILTIN_HOST,
  OFF,
  SHOW_NO_CONFIDENCE,
  addablePresets,
  catalogWords,
  decodePick,
  egressNotice,
  encodePick,
  hostClass,
  hostFacts,
  hostGroups,
  hostHint,
  hostNeedsModel,
  hostSheet,
  latencyWords,
  lenderUrl,
  measuredNoConfidence,
  mergeCapabilities,
  modelFacts,
  needsKey,
  noConfidence,
  pickEndpoint,
  resolvedPick,
  pct,
  pickOptions,
  pickState,
  probeKey,
  readHostLink,
  refusalSentence,
  resolveHostLink,
  rowPick,
  runsIn,
  samePick,
  shownProbe,
  siteFacts,
  siteStatus,
  teiLine,
  testRows,
  tileLine,
  wireLabel,
  wirePath,
  type CatalogModel,
  type DecideHost,
  type Preset,
  type Probe,
  type Site,
  type SiteShadow,
} from './decision'

// ── Fixtures: the api's shapes ───────────────────────────────────────────────

const preset = (over: Partial<Preset> & Pick<Preset, 'id'>): Preset => ({
  label: over.id,
  sub: '',
  country: 'US',
  hosting: 'cloud',
  base: `https://${over.id}.example`,
  defaultUrl: null,
  key: 'required',
  borrows: true,
  needsUrl: false,
  needsWire: false,
  needsModel: true,
  wire: 'systemone',
  path: '/v1/systemone',
  catalog: { url: '/v1/models', auth: 'public', kind: 'list', observed: true },
  fallbackModels: [],
  fallbackSource: null,
  logo: null,
  docs: '',
  builtin: false,
  primitives: ['noul', 'choice', 'score'],
  fansOut: true,
  calibration: 'native',
  modelRequired: false,
  ...over,
})

// In the api's pinned order: Off, Cloud A–Z, Self-hosted A–Z, Custom, built in.
const PRESETS: Preset[] = [
  preset({ id: 'off', label: 'Off', hosting: 'inferred', base: null, key: 'none', borrows: false, primitives: [], fansOut: false, calibration: 'none', catalog: null }),
  preset({ id: 'openai', label: 'OpenAI', logo: 'openai', wire: 'decisions', path: '/v1/decisions', catalog: null, fallbackModels: ['gpt-6-luna'], fallbackSource: 'https://developers.openai.com/api/reference/resources/decisions/methods/create', modelRequired: true }),
  preset({ id: 'openrouter', label: 'OpenRouter', logo: 'openrouter', catalog: { url: '/api/v1/models', auth: 'public', kind: 'list', observed: true } }),
  preset({ id: 'requesty', label: 'Requesty', country: 'per model (its geolocation)' }),
  preset({ id: 'typesafe', label: 'TypeSafe', borrows: false, catalog: { url: '/v1/models', auth: 'withKey', kind: 'list', observed: true }, fallbackModels: ['jev-latest', 'jev-preview'] }),
  preset({ id: 'vercel', label: 'Vercel AI Gateway', country: 'per model (its regions)', wire: 'decisions', path: '/v1/decisions', modelRequired: true }),
  preset({ id: 'lmstudio', label: 'LM Studio', hosting: 'selfHosted', country: 'your hardware', base: null, needsUrl: true, key: 'optional', defaultUrl: 'http://localhost:1234', catalog: { url: '/api/v1/models', auth: 'public', kind: 'list', observed: false } }),
  preset({ id: 'ollama', label: 'Ollama', hosting: 'inferred', country: "your hardware, or Ollama's cloud", base: null, needsUrl: true, key: 'optional', logo: 'ollama' }),
  preset({ id: 'tei', label: 'Self-hosted classifier (TEI)', hosting: 'inferred', country: 'your hardware', base: null, needsUrl: true, key: 'optional', needsModel: false, wire: 'predict', path: '/predict', catalog: { url: '/info', auth: 'public', kind: 'info', observed: true }, primitives: ['noul', 'choice'], fansOut: false, calibration: 'classifier' }),
  preset({ id: 'custom', label: 'Custom endpoint', hosting: 'inferred', country: 'wherever you point it', base: null, needsUrl: true, key: 'optional', needsWire: true, needsModel: false, path: '/v1/systemone', catalog: null }),
  preset({ id: BUILTIN_HOST, label: 'Your language models', hosting: 'inferred', base: null, key: 'none', borrows: false, builtin: true, wire: 'chat', path: '/chat/completions', catalog: null, calibration: 'logprobs' }),
]
const P = (id: string) => PRESETS.find((p) => p.id === id)!

const host = (over: Partial<DecideHost> & Pick<DecideHost, 'id' | 'preset'>): DecideHost => ({
  label: over.id,
  hasKey: false,
  keyFrom: null,
  legacyKey: false,
  status: { state: 'ok', word: 'Key stored', note: null },
  route: null,
  inUse: false,
  builtin: false,
  ...over,
})
const OR = host({ id: 'openrouter', preset: 'openrouter', label: 'OpenRouter', status: { state: 'ok', word: 'Key from Language models', note: null } })
const TS = host({ id: 'typesafe', preset: 'typesafe', label: 'TypeSafe', status: { state: 'warn', word: 'Needs a key', note: null } })
const LAB = host({ id: 'lab-ollama', preset: 'ollama', label: 'Lab Ollama', url: 'http://10.0.0.5:11434', status: { state: 'idle', word: 'No key required', note: null } })
const OLLAMA_CLOUD = host({ id: 'ollama-cloud', preset: 'ollama', label: 'Ollama Cloud', url: 'https://ollama.com' })
const TEI = host({ id: 'tei', preset: 'tei', label: 'Classifier', url: 'http://tei:80' })
const TEI_HOSTED = host({ id: 'tei-hosted', preset: 'tei', label: 'Hosted classifier', url: 'https://x.endpoints.huggingface.cloud' })
const CUSTOM = host({ id: 'custom', preset: 'custom', label: 'Lab endpoint', url: 'http://10.0.0.9:9000', wire: 'predict' })
const YOURS = host({ id: BUILTIN_HOST, preset: BUILTIN_HOST, label: 'Your language models', builtin: true, status: { state: 'idle', word: "Each provider's key", note: null } })
const EP = '0b4f3c1e-0000-4000-8000-000000000001'

const done = (outcomes: Probe['outcomes'], over: Partial<Probe> = {}): Probe => ({ state: 'done', ok: true, outcomes, ...over })
const yes = { answered: true as const, calibrated: true, answer: 0.96, certainty: 0.92, latencyMs: 80, model: 'jev-1.14' }
const flat = { answered: true as const, calibrated: false, answer: 'billing', latencyMs: 90 }
const refused = { answered: false as const, kind: 'refused', status: 400, message: 'logprobs is not supported' }

// ── The registry ─────────────────────────────────────────────────────────────

describe('the presets a host is added from', () => {
  it("keeps the api's order and drops Off and the built-in host — nothing is reordered or recommended", () => {
    expect(addablePresets(PRESETS).map((p) => p.id)).toEqual(['openai', 'openrouter', 'requesty', 'typesafe', 'vercel', 'lmstudio', 'ollama', 'tei', 'custom'])
  })

  it("reads a custom wire's usual path off the presets that speak it", () => {
    expect(wirePath(PRESETS, 'systemone')).toBe('/v1/systemone')
    expect(wirePath(PRESETS, 'decisions')).toBe('/v1/decisions')
    expect(wirePath(PRESETS, 'predict')).toBe('/predict')
    expect(wirePath(PRESETS, 'chat')).toBe('/chat/completions')
    expect(wirePath(PRESETS, 'grpc')).toBe('')
  })

  it('asks for lenders only once a typed URL is an address', () => {
    expect(lenderUrl('http://10.0.0.5:11434')).toBe('http://10.0.0.5:11434')
    expect(lenderUrl('  https://h.example/v1 ')).toBe('https://h.example/v1')
    for (const raw of ['', 'http://', 'http:/', 'localhost:11434', 'ftp://h']) expect(lenderUrl(raw), raw).toBeNull()
  })
})

describe('where a host runs', () => {
  it("files each host by its preset's word, or by its URL where the operator typed one", () => {
    expect(hostClass(OR, P('openrouter'))).toBe('cloud')
    // LM Studio is self-hosted at an address on your own network, and at a
    // public one it is that address's class like any operator URL.
    expect(hostClass(host({ id: 'lm', preset: 'lmstudio', url: 'http://localhost:1234' }), P('lmstudio'))).toBe('local')
    expect(hostClass(host({ id: 'lm', preset: 'lmstudio', url: 'http://192.168.1.20:1234' }), P('lmstudio'))).toBe('local')
    expect(hostClass(host({ id: 'lm', preset: 'lmstudio', url: 'https://lm.example' }), P('lmstudio'))).toBe('cloud')
    expect(hostClass(host({ id: 'lm', preset: 'lmstudio' }), P('lmstudio'))).toBe('local')
    expect(hostClass(LAB, P('ollama'))).toBe('local')
    expect(hostClass(OLLAMA_CLOUD, P('ollama'))).toBe('cloud')
    expect(hostClass(YOURS, P(BUILTIN_HOST))).toBe('builtin')
  })

  it('groups the cards Self-hosted, Cloud, From Language models', () => {
    const groups = hostGroups([OR, TS, LAB, OLLAMA_CLOUD, YOURS], PRESETS)
    expect(groups.map((g) => [g.title, g.hosts.map((h) => h.id)])).toEqual([
      ['Self-hosted', ['lab-ollama']],
      ['Cloud', ['openrouter', 'typesafe', 'ollama-cloud']],
      ['From Language models', [BUILTIN_HOST]],
    ])
  })

  it('says where the judgment is made, and an operator URL on your network is your hardware', () => {
    expect(runsIn(OR, P('openrouter'))).toBe('US')
    expect(runsIn(LAB, P('ollama'))).toBe('your hardware')
    expect(runsIn(TEI, P('tei'))).toBe('your hardware')
    expect(runsIn(CUSTOM, P('custom'))).toBe('your hardware')
    // An inferred preset whose own word claims your hardware does not keep
    // that word at a public address.
    expect(runsIn(OLLAMA_CLOUD, P('ollama'))).toBe('wherever that address is')
    expect(runsIn(TEI_HOSTED, P('tei'))).toBe('wherever that address is')
    // A word that makes no such claim stands.
    expect(runsIn(host({ id: 'c', preset: 'custom', url: 'https://decide.example', wire: 'chat' }), P('custom'))).toBe('wherever you point it')
  })

  it('files LM Studio at a public URL under Cloud, and says its text leaves the instance', () => {
    const near = host({ id: 'lm', preset: 'lmstudio', label: 'LM Studio', url: 'http://localhost:1234' })
    const far = host({ id: 'lm-far', preset: 'lmstudio', label: 'Studio box', url: 'https://lm.example' })
    expect(runsIn(near, P('lmstudio'))).toBe('your hardware')
    expect(egressNotice(near, P('lmstudio'))).toBeNull()
    expect(runsIn(far, P('lmstudio'))).toBe('wherever that address is')
    expect(egressNotice(far, P('lmstudio'))).toBe('Ticket and message text is sent to Studio box to be judged, so it leaves your instance.')
  })

  it('files a classifier at a public URL under Cloud, and says its text leaves the instance', () => {
    expect(hostClass(TEI_HOSTED, P('tei'))).toBe('cloud')
    expect(hostGroups([TEI, TEI_HOSTED], PRESETS).map((g) => g.hosts.map((h) => h.id))).toEqual([['tei'], ['tei-hosted'], []])
    expect(egressNotice(TEI_HOSTED, P('tei'))).toBe('Ticket and message text is sent to Hosted classifier to be judged, so it leaves your instance.')
    expect(egressNotice(TEI, P('tei'))).toBeNull()
    expect(egressNotice(OLLAMA_CLOUD, P('ollama'))).toBe('Ticket and message text is sent to Ollama Cloud to be judged, so it leaves your instance.')
  })

  it('warns that text leaves the instance only when the pick runs off your hardware', () => {
    expect(egressNotice(OR, P('openrouter'))).toBe('Ticket and message text is sent to OpenRouter (US) to be judged, so it leaves your instance.')
    // A jurisdiction that is not one place is not put in brackets.
    expect(egressNotice(host({ id: 'r', preset: 'requesty', label: 'Requesty' }), P('requesty'))).toBe(
      'Ticket and message text is sent to Requesty to be judged, so it leaves your instance.',
    )
    expect(egressNotice(LAB, P('ollama'))).toBeNull()
    expect(egressNotice(undefined, undefined)).toBeNull()
    // Your language models: the endpoint's own class decides.
    expect(egressNotice(YOURS, P(BUILTIN_HOST), { name: 'ollama', class: 'local' })).toBeNull()
    expect(egressNotice(YOURS, P(BUILTIN_HOST), { name: 'openrouter', class: 'cloud' })).toBe(
      'Ticket and message text is sent to openrouter to be judged, so it leaves your instance.',
    )
    expect(egressNotice(YOURS, P(BUILTIN_HOST), null)).toBeNull()
  })
})

describe('the endpoint a pick on Your language models runs on', () => {
  const eps = [
    { id: EP, name: 'ollama', provider: 'custom', models: ['llama3:8b'] },
    { id: 'e2', name: 'or', provider: 'openrouter', models: ['openai/gpt-4o'] },
  ]
  it('is the one it names, or the one a pick saved before hosts resolves to', () => {
    expect(pickEndpoint({ host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' }, eps)?.name).toBe('ollama')
    expect(pickEndpoint({ host: BUILTIN_HOST, model: 'ollama:llama3:8b' }, eps)?.name).toBe('ollama')
    expect(pickEndpoint({ host: BUILTIN_HOST, model: 'openrouter:openai/gpt-4o' }, eps)?.name).toBe('or')
    expect(pickEndpoint({ host: BUILTIN_HOST, model: 'openai/gpt-4o' }, eps)?.name).toBe('or')
    expect(pickEndpoint({ host: BUILTIN_HOST, model: 'gone:m' }, eps)).toBeUndefined()
    expect(pickEndpoint({ host: 'openrouter', model: 'ollama:x' }, eps)).toBeUndefined()
    expect(pickEndpoint(null, eps)).toBeUndefined()
  })

  it('reads a pick saved before hosts as the row it names, and leaves every other pick as it is', () => {
    expect(resolvedPick({ host: BUILTIN_HOST, model: 'ollama:llama3:8b' }, eps)).toEqual({ host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' })
    expect(resolvedPick({ host: BUILTIN_HOST, model: 'openrouter:openai/gpt-4o' }, eps)).toEqual({ host: BUILTIN_HOST, endpoint: 'e2', model: 'openai/gpt-4o' })
    // A bare id: the endpoint that serves it.
    expect(resolvedPick({ host: BUILTIN_HOST, model: 'openai/gpt-4o' }, eps)).toEqual({ host: BUILTIN_HOST, endpoint: 'e2', model: 'openai/gpt-4o' })
    // The row the resolved pick names is the same pick as the dialog's row.
    expect(samePick(resolvedPick({ host: BUILTIN_HOST, model: 'ollama:llama3:8b' }, eps), { host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' })).toBe(true)
    const endpointForm = { host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' }
    expect(resolvedPick(endpointForm, eps)).toBe(endpointForm)
    const unresolved = { host: BUILTIN_HOST, model: 'gone:m' }
    expect(resolvedPick(unresolved, eps)).toBe(unresolved)
    const elsewhere = { host: 'openrouter', model: 'ollama:x' }
    expect(resolvedPick(elsewhere, eps)).toBe(elsewhere)
    expect(resolvedPick(null, eps)).toBeNull()
  })
})

describe('a host card', () => {
  it('counts the decision models its catalog lists, or says it was not read', () => {
    const live = { models: [{ id: 'a', facts: {} }, { id: 'b', facts: {} }], source: 'live' as const }
    expect(hostHint(OR, P('openrouter'), live)).toBe('2 decision models')
    expect(hostHint(OR, P('openrouter'), { models: [{ id: 'a', facts: {} }], source: 'live' })).toBe('1 decision model')
    expect(hostHint(OR, P('openrouter'), { models: [], source: 'live' })).toBe('0 decision models')
    expect(hostHint(OR, P('openrouter'), undefined)).toBe('Catalog not read yet')
    expect(hostHint(OR, P('openrouter'), { models: [], source: 'documented', note: 'Add a key to read this host’s catalog.' })).toBe(
      'Catalog unavailable',
    )
    // Before a key, TypeSafe's documented ids: counted as what they are.
    expect(hostHint(TS, P('typesafe'), { models: [{ id: 'jev-latest', facts: {} }, { id: 'jev-preview', facts: {} }], source: 'documented', note: 'Add a key to read this host’s catalog.' })).toBe(
      '2 documented models',
    )
  })

  it('names where a host of your own is, and the one the decision model runs on', () => {
    expect(hostHint({ ...LAB, inUse: true }, P('ollama'), { models: [{ id: 'clef:27b', facts: {} }], source: 'live' })).toBe(
      '1 decision model · http://10.0.0.5:11434 · in use',
    )
    expect(hostHint(YOURS, P(BUILTIN_HOST), { models: [{ id: 'm', facts: {} }], source: 'endpoints' })).toBe('Chat models scored from logprobs · 1')
  })

  it('offers Add key only where a key is missing and one can be stored', () => {
    expect(needsKey(TS, P('typesafe'))).toBe(true)
    expect(needsKey(OR, P('openrouter'))).toBe(false)
    expect(needsKey(YOURS, P(BUILTIN_HOST))).toBe(false)
    expect(needsKey(host({ id: 'x', preset: BUILTIN_HOST, status: { state: 'warn', word: 'Needs a key', note: null } }), P(BUILTIN_HOST))).toBe(false)
  })
})

describe("a host's sheet and facts", () => {
  it("is its wire's, and a custom endpoint's is the sheet of the wire it declares", () => {
    expect(hostSheet(OR, P('openrouter'), PRESETS)).toEqual({ primitives: ['noul', 'choice', 'score'], fansOut: true, calibration: 'native' })
    expect(hostSheet(CUSTOM, P('custom'), PRESETS)).toEqual({ primitives: ['noul', 'choice'], fansOut: false, calibration: 'classifier' })
    expect(hostSheet({ ...CUSTOM, wire: 'chat' }, P('custom'), PRESETS)?.calibration).toBe('logprobs')
    // A custom endpoint declaring OpenAI's Decisions shape answers what that
    // wire answers, read off the presets that speak it.
    expect(hostSheet({ ...CUSTOM, wire: 'decisions' }, P('custom'), PRESETS)).toEqual({ primitives: ['noul', 'choice', 'score'], fansOut: true, calibration: 'native' })
    expect(hostSheet({ ...CUSTOM, wire: null }, P('custom'), PRESETS)).toBeNull()
    expect(hostSheet(OR, undefined, PRESETS)).toBeNull()
  })

  it('needs a model where the preset does, or where the wire takes no request without one', () => {
    expect(hostNeedsModel(OR, P('openrouter'), PRESETS)).toBe(true)
    expect(hostNeedsModel(TEI, P('tei'), PRESETS)).toBe(false)
    // A custom endpoint: only OpenAI Decisions names a model on every request.
    expect(hostNeedsModel({ ...CUSTOM, wire: 'decisions' }, P('custom'), PRESETS)).toBe(true)
    for (const wire of ['systemone', 'chat', 'predict', null]) {
      expect(hostNeedsModel({ ...CUSTOM, wire }, P('custom'), PRESETS), String(wire)).toBe(false)
    }
    expect(hostNeedsModel(CUSTOM, undefined, PRESETS)).toBe(false)
  })

  it('lists what the preset declares, where requests go, and the page it comes from', () => {
    const facts = hostFacts({ ...OR, route: 'https://openrouter.ai/api/v1/systemone' }, { ...P('openrouter'), docs: 'https://openrouter.ai/docs' }, hostSheet(OR, P('openrouter'), PRESETS))
    expect(facts.map((f) => [f.label, f.value])).toEqual([
      ['Speaks', 'System One'],
      ['Sends to', 'https://openrouter.ai/api/v1/systemone'],
      ['Runs in', 'US'],
      ['Catalog', 'Public catalog'],
      ['Answers', 'Yes or no, pick one, how much'],
      ['Per request', 'Several questions'],
      ['Confidence from', 'The model reports calibrated probabilities itself'],
      ['Source', 'https://openrouter.ai/docs'],
    ])
    expect(hostFacts({ ...CUSTOM, wire: null }, P('custom'), null)[0]).toEqual({ label: 'Speaks', value: 'Choose which wire this endpoint speaks' })
    // Each wire by its shape's name — OpenAI's Decisions shape among them, on
    // a preset that speaks it and on a custom endpoint that declares it.
    expect(wireLabel('decisions')).toBe('OpenAI Decisions')
    expect(hostFacts(host({ id: 'v', preset: 'vercel' }), P('vercel'), null)[0]).toEqual({ label: 'Speaks', value: 'OpenAI Decisions' })
    expect(hostFacts({ ...CUSTOM, wire: 'decisions' }, P('custom'), null)[0]).toEqual({ label: 'Speaks', value: 'OpenAI Decisions' })
    expect(['systemone', 'decisions', 'chat', 'predict'].map(wireLabel)).toEqual(['System One', 'OpenAI Decisions', 'Chat', 'Classifier'])
  })

  it('says how each preset finds its decision models, and marks a docs-sourced reader', () => {
    expect(catalogWords(P('openrouter'))).toBe('Public catalog')
    expect(catalogWords(P('typesafe'))).toBe('Catalog read with a key')
    expect(catalogWords(P('openai'))).toBe('A documented list; this host publishes no decision catalog')
    expect(catalogWords(P('vercel'))).toBe('Public catalog')
    expect(catalogWords(P('lmstudio'))).toBe('Public catalog, docs-sourced')
    expect(catalogWords(P('tei'))).toBe('The served model (/info)')
    expect(catalogWords({ ...P('typesafe'), catalog: null })).toBe('A documented list; this host publishes no decision catalog')
    expect(catalogWords(P('custom'))).toBe('Read from the endpoint')
    expect(catalogWords(P(BUILTIN_HOST))).toBe('The models chosen on each Language-models endpoint')
  })
})

describe("a catalog row's facts", () => {
  it('says only what the host states, yes and never no', () => {
    const row = (facts: Record<string, unknown>, released?: string): CatalogModel => ({ id: 'm', facts, released })
    expect(modelFacts(row({}))).toEqual([])
    expect(modelFacts(row({ zdr: true }))).toEqual(['Zero data retention'])
    expect(modelFacts(row({ zdr: false }))).toEqual([])
    expect(modelFacts(row({ geolocation: 'EU' }))).toEqual(['Runs in EU'])
    expect(modelFacts(row({ geolocation: ['US', 'EU'] }))).toEqual(['Runs in US, EU'])
    expect(modelFacts(row({ data_retention: 'none' }))).toEqual(['Data retention: none'])
    expect(modelFacts(row({ logprobs: 'listed' }))).toEqual(['Provider lists logprobs'])
    expect(modelFacts(row({ noLogprobs: true }))).toEqual(['The endpoint refused logprobs'])
    expect(modelFacts(row({ labels: ['NEGATIVE', 'POSITIVE'] }))).toEqual(['Labels NEGATIVE, POSITIVE'])
    expect(modelFacts(row({}, '2026-09-15'))).toEqual(['Released 2026-09-15'])
    // Vercel's retention and training words ("all", "some", "none" of a
    // model's providers) as facts, yes only — "none" says nothing, as
    // DeepInfra's `zdr: false` does, and is never shown to be misread as a
    // promise. A null region says nothing either.
    expect(modelFacts(row({ regions: ['us'], zdr: 'all', no_training: 'all' }))).toEqual(['Zero data retention', 'No prompt training', 'Runs in us'])
    expect(modelFacts(row({ zdr: 'some', no_training: 'all' }))).toEqual(['Zero data retention on some providers', 'No prompt training'])
    expect(modelFacts(row({ zdr: 'none', no_training: 'some' }))).toEqual(['No prompt training on some providers'])
    expect(modelFacts(row({ regions: null, zdr: 'none', no_training: 'none' }))).toEqual([])
    expect(modelFacts(row({ zdr: 'unknown', no_training: 'partial' }))).toEqual([])
    expect(modelFacts(row({ regions: ['eu', 'us'] }))).toEqual(['Runs in eu, us'])
  })

  it("reads TEI's one model, its labels, and whether the classifier wire reads them", () => {
    expect(teiLine({ id: 'model-x', facts: { modelType: 'classifier', labels: ['no', 'yes'], readsLabels: true } })).toEqual({
      serves: 'model-x',
      labels: ['no', 'yes'],
      reads: true,
    })
    expect(teiLine({ id: 'm', facts: { labels: ['LABEL_0'], readsLabels: false } })?.reads).toBe(false)
    expect(teiLine({ id: 'm', facts: {} })).toBeNull()
  })
})

// ── The picker ───────────────────────────────────────────────────────────────

describe('a pick as a value', () => {
  it('round-trips, keeps a model id with a colon whole, and Off is its own value', () => {
    for (const p of [
      { host: 'openrouter', model: 'typesafe/jev-1.14' },
      { host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' },
      { host: 'tei' },
    ]) {
      expect(decodePick(encodePick(p))).toEqual(p)
    }
    expect(encodePick(null)).toBe(OFF)
    expect(decodePick(OFF)).toBeNull()
    expect(samePick({ host: 'a', model: 'm', endpoint: null }, { host: 'a', model: 'm' })).toBe(true)
    expect(samePick({ host: 'a', model: 'm' }, { host: 'a', model: 'n' })).toBe(false)
  })

  it("keys a Test the way the api's probe_key does: host|endpoint|model", () => {
    expect(probeKey({ host: 'openrouter', model: 'typesafe/jev-1.14' })).toBe('openrouter||typesafe/jev-1.14')
    expect(probeKey({ host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' })).toBe(`providers|${EP}|llama3:8b`)
    expect(probeKey({ host: 'tei' })).toBe('tei||')
  })

  it('picks a row as the host and its model, its endpoint, or the classifier host alone', () => {
    expect(rowPick(OR, P('openrouter'), { id: 'typesafe/jev-1.14', facts: {} })).toEqual({ host: 'openrouter', model: 'typesafe/jev-1.14' })
    expect(rowPick(YOURS, P(BUILTIN_HOST), { id: 'llama3:8b', endpoint: EP, facts: {} })).toEqual({ host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' })
    expect(rowPick(TEI, P('tei'), { id: 'model-x', facts: {} })).toEqual({ host: 'tei' })
    // A custom endpoint speaking predict is a classifier too.
    expect(rowPick(CUSTOM, P('custom'), { id: 'x', facts: {} })).toEqual({ host: 'custom' })
  })
})

describe('the picker', () => {
  const base = {
    presets: PRESETS,
    hosts: [OR, TS, TEI, YOURS],
    catalogs: {
      openrouter: { models: [{ id: 'typesafe/jev-1.14', name: 'TypeSafe: Jev 1.14', facts: {} }], source: 'live' as const },
      tei: { models: [{ id: 'model-x', facts: { readsLabels: true } }], source: 'live' as const },
      [BUILTIN_HOST]: {
        source: 'endpoints' as const,
        models: [
          { id: 'gpt-4o', endpoint: EP, endpointName: 'openrouter', facts: { logprobs: 'listed' } },
          { id: 'llama3:8b', endpoint: EP, endpointName: 'groq', facts: { noLogprobs: true } },
        ],
      },
    },
    probes: {} as Record<string, Probe>,
    current: null,
    showNoConfidence: false,
  }

  it('leads with Off, names the host in every row, and offers documented ids before a catalog is read', () => {
    const { options } = pickOptions(base)
    expect(options[0]).toEqual({ value: OFF, label: 'Off', sub: 'Every site runs its own path', mark: null })
    const or = options.find((o) => o.value === encodePick({ host: 'openrouter', model: 'typesafe/jev-1.14' }))!
    expect(or.label).toBe('TypeSafe: Jev 1.14')
    expect(or.sub).toBe('typesafe/jev-1.14 · OpenRouter · System One')
    expect(or.mark).toEqual({ provider: 'openrouter', name: 'OpenRouter' })
    // TypeSafe's catalog needs a key: its documented ids stand in.
    expect(options.filter((o) => o.sub.includes('TypeSafe')).map((o) => o.label)).toEqual(['jev-latest', 'jev-preview'])
    // A classifier is one option: the host, and the model it serves.
    expect(options.find((o) => o.value === encodePick({ host: 'tei' }))?.sub).toBe('model-x · Classifier · Classifier')
    // Your language models scored from logprobs, named by endpoint.
    expect(options.find((o) => o.label === 'gpt-4o')?.sub).toBe('openrouter · Chat')
  })

  it('puts the language models with no confidence behind one trailing row, and shows them when asked', () => {
    const hidden = pickOptions(base)
    expect(hidden.hiddenNoConfidence).toBe(1)
    expect(hidden.options.some((o) => o.label === 'llama3:8b')).toBe(false)
    expect(hidden.options.at(-1)).toMatchObject({ value: SHOW_NO_CONFIDENCE, label: 'Show 1 model with no confidence' })
    const shown = pickOptions({ ...base, showNoConfidence: true })
    expect(shown.hiddenNoConfidence).toBe(0)
    expect(shown.options.at(-1)).toMatchObject({ label: 'llama3:8b', sub: 'groq · Chat · No confidence' })
    expect(shown.options.some((o) => o.value === SHOW_NO_CONFIDENCE)).toBe(false)
  })

  it('fills the no-confidence group by measurement: a Test that answered with no probability', () => {
    const gpt = { host: BUILTIN_HOST, endpoint: EP, model: 'gpt-4o' }
    const measured = pickOptions({ ...base, probes: { [probeKey(gpt)]: done({ noul: flat, choice: flat, score: flat }) } })
    expect(measured.hiddenNoConfidence).toBe(2)
    expect(measured.options.some((o) => o.label === 'gpt-4o')).toBe(false)
  })

  it('never hides the current pick behind the trailing row', () => {
    const pick = { host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' }
    const { options, hiddenNoConfidence } = pickOptions({ ...base, current: pick })
    expect(hiddenNoConfidence).toBe(0)
    expect(options.some((o) => o.value === encodePick(pick))).toBe(true)
  })

  it('keeps a pick no catalog lists any more, first after Off, and says so', () => {
    const stale = { host: 'openrouter', model: 'typesafe/jev-1.13' }
    const { options } = pickOptions({ ...base, current: stale })
    expect(options[1]).toMatchObject({ value: encodePick(stale), label: 'typesafe/jev-1.13', sub: 'OpenRouter · No longer listed' })
    const gone = pickOptions({ ...base, current: { host: 'removed', model: 'm' } }).options[1]
    expect(gone).toMatchObject({ label: 'm', sub: 'Host removed · No longer listed', mark: null })
    // A v1 pick on Your language models (`endpoint:model`) still resolves.
    const v1 = pickOptions({ ...base, current: { host: BUILTIN_HOST, model: 'ollama:llama3:8b' } }).options[1]
    expect(v1).toMatchObject({ label: 'ollama:llama3:8b', sub: 'Your language models · Saved before hosts' })
  })

  it('offers a custom host alone when it lists nothing, except on a wire that takes no request without a model', () => {
    const alone = (wire: string | null) => {
      const h = { ...CUSTOM, wire }
      const { options } = pickOptions({ ...base, hosts: [h], catalogs: { custom: { models: [], source: 'live' as const } } })
      return options.find((o) => o.value === encodePick({ host: 'custom' }))
    }
    // A classifier is the host whatever it lists; System One and chat may
    // serve the one model they were started with.
    expect(alone('predict')?.sub).toBe('Lab endpoint · Classifier')
    expect(alone('systemone')?.sub).toBe('Lab endpoint · System One')
    expect(alone('chat')?.sub).toBe('Lab endpoint · Chat')
    expect(alone(null)?.sub).toBe('Lab endpoint')
    // OpenAI Decisions: never the host alone — its id is typed instead.
    expect(alone('decisions')).toBeUndefined()
    // Listed, it offers the listed models as on any wire.
    const listed = pickOptions({
      ...base,
      hosts: [{ ...CUSTOM, wire: 'decisions' }],
      catalogs: { custom: { models: [{ id: 'lab/decider-1', facts: {} }], source: 'live' as const } },
    })
    expect(listed.options.map((o) => o.value)).toContain(encodePick({ host: 'custom', model: 'lab/decider-1' }))
    expect(listed.options.some((o) => o.value === encodePick({ host: 'custom' }))).toBe(false)
  })

  it('marks nothing as recommended and preselects nothing', () => {
    const { options } = pickOptions(base)
    expect(JSON.stringify(options).toLowerCase()).not.toContain('recommend')
    expect(options[0]!.value).toBe(OFF)
  })
})

describe('a model with no confidence', () => {
  it('is one whose endpoint refused logprobs, or whose last Test answered with none', () => {
    expect(noConfidence({ id: 'm', facts: { noLogprobs: true } }, undefined)).toBe(true)
    expect(noConfidence({ id: 'm', facts: { logprobs: 'listed' } }, undefined)).toBe(false)
    expect(measuredNoConfidence(done({ noul: flat }))).toBe(true)
    expect(measuredNoConfidence(done({ noul: yes, choice: flat }))).toBe(false)
    // Untested, running, or refused outright is not a measurement of none.
    expect(measuredNoConfidence(undefined)).toBe(false)
    expect(measuredNoConfidence({ state: 'running' })).toBe(false)
    expect(measuredNoConfidence(done({ noul: refused }, { ok: false }))).toBe(false)
  })
})

// ── The pick's state ─────────────────────────────────────────────────────────

describe("the pick's state", () => {
  const ready = { state: 'ready' as const }
  it('is a dot and a word for every state the api and a Test can be in', () => {
    expect(pickState({ state: 'off' }, undefined)).toEqual({ status: 'idle', word: 'Off' })
    expect(pickState(undefined, undefined)).toEqual({ status: 'idle', word: 'Off' })
    expect(pickState({ state: 'host-removed', reason: 'gone' }, undefined)).toEqual({ status: 'warn', word: 'Host removed', note: 'gone' })
    expect(pickState({ state: 'unusable', reason: 'TypeSafe needs a key.' }, undefined)).toEqual({
      status: 'warn',
      word: 'Not usable',
      note: 'TypeSafe needs a key.',
    })
    expect(pickState(ready, undefined)).toEqual({ status: 'idle', word: 'Not tested' })
    expect(pickState(ready, { state: 'running' })).toEqual({ status: 'idle', word: 'Testing…' })
    expect(pickState(ready, { state: 'interrupted' })).toEqual({ status: 'warn', word: 'Interrupted' })
    expect(pickState(ready, done({ noul: yes }))).toEqual({ status: 'ok', word: 'Answering' })
    expect(pickState(ready, done({ noul: flat }))).toEqual({ status: 'warn', word: 'No confidence' })
    const no = done({ noul: refused }, { ok: false, refusal: { kind: 'refused', status: 403, message: 'Must supply an API key!' } })
    expect(pickState(ready, no)).toEqual({ status: 'danger', word: 'Refused', note: 'Must supply an API key!' })
    const declined = done({}, { ok: false, refusal: { kind: 'declined', message: 'no' } })
    expect(pickState(ready, declined).word).toBe('Declined')
  })

  it('says Refused only when the host refused: a timeout or an unreachable host gave no answer', () => {
    const failed = (kind: string, message = 'why') => done({}, { ok: false, refusal: { kind, message } })
    expect(pickState(ready, failed('unreachable', 'No answer within 1000 ms (the timeout).'))).toEqual({
      status: 'danger',
      word: 'No answer',
      note: 'No answer within 1000 ms (the timeout).',
    })
    expect(pickState(ready, failed('unreadable')).word).toBe('Unreadable')
    expect(pickState(ready, failed('unusable')).word).toBe('Not usable')
    expect(pickState(ready, failed('not-configured')).word).toBe('Not usable')
    expect(pickState(ready, failed('refused')).word).toBe('Refused')
    // A kind this build does not know, or none at all, is no answer — never a refusal.
    expect(pickState(ready, failed('something-new')).word).toBe('No answer')
    expect(pickState(ready, done({}, { ok: false })).word).toBe('No answer')
  })

  it("is the overview tile's line, from the light read", () => {
    expect(tileLine(undefined)).toBeNull()
    expect(tileLine({ use: null, useStatus: { state: 'off' }, hostLabel: null, endpointName: null })).toBe('Decisions: Off')
    expect(
      tileLine({ use: { host: 'openrouter', model: 'typesafe/jev-1.14' }, useStatus: { state: 'ready' }, hostLabel: 'OpenRouter', endpointName: null }),
    ).toBe('Decisions: typesafe/jev-1.14 via OpenRouter')
    expect(
      tileLine({ use: { host: BUILTIN_HOST, endpoint: EP, model: 'llama3:8b' }, useStatus: { state: 'ready' }, hostLabel: 'Your language models', endpointName: 'ollama' }),
    ).toBe('Decisions: llama3:8b via ollama')
    expect(tileLine({ use: { host: 'tei' }, useStatus: { state: 'ready' }, hostLabel: 'Classifier', endpointName: null })).toBe('Decisions: Classifier')
    expect(tileLine({ use: { host: 'gone', model: 'm' }, useStatus: { state: 'host-removed' }, hostLabel: null, endpointName: null })).toBe(
      'Decisions: host removed',
    )
    expect(
      tileLine({ use: { host: 'typesafe', model: 'jev-latest' }, useStatus: { state: 'unusable', reason: 'x' }, hostLabel: 'TypeSafe', endpointName: null }),
    ).toBe('Decisions: jev-latest via TypeSafe, not usable')
  })
})

describe('the Test a pick shows', () => {
  const ready = { state: 'ready' as const }
  const A = { host: 'typesafe', model: 'jev-latest' }
  const B = { host: 'typesafe', model: 'jev-preview' }
  const refusedA = done({}, { ok: false, refusal: { kind: 'refused', status: 401, message: 'Unauthorized' } })

  it("is the server's kept entry, and nothing the browser kept beside it", () => {
    expect(shownProbe({ [probeKey(A)]: refusedA }, A, {})).toBe(refusedA)
    // The server forgot the host's Tests (its key was saved): the GET no
    // longer lists one, so the pick reads Not tested — not the old refusal.
    expect(shownProbe({}, A, {})).toBeUndefined()
    expect(pickState(ready, shownProbe({}, A, {}))).toEqual({ status: 'idle', word: 'Not tested' })
    // One pick's answer never shows under another.
    expect(shownProbe({ [probeKey(A)]: refusedA }, B, {})).toBeUndefined()
    expect(pickState(ready, shownProbe({ [probeKey(A)]: refusedA }, B, {})).word).toBe('Not tested')
    expect(shownProbe(undefined, null, {})).toBeUndefined()
  })

  it('reads running while this page waits on that pick, and only that pick', () => {
    expect(shownProbe({ [probeKey(A)]: refusedA }, A, { [probeKey(A)]: true })).toEqual({ state: 'running' })
    // A Test of A still running when the pick moved to B says nothing about B.
    expect(shownProbe({}, B, { [probeKey(A)]: true })).toBeUndefined()
    expect(shownProbe({ [probeKey(A)]: refusedA }, A, { [probeKey(A)]: false })).toBe(refusedA)
  })
})

// ── A Test ───────────────────────────────────────────────────────────────────

describe('a Test', () => {
  it("quotes a refusal in the host's own words, word for word", () => {
    // TypeSafe's captured 403 (talaria-decide's typesafe-models-403 fixture).
    expect(
      refusalSentence('TypeSafe', { kind: 'refused', status: 403, message: 'Must supply an API key! Check your request and try again.' }),
    ).toBe('TypeSafe refused (403): Must supply an API key! Check your request and try again.')
    expect(refusalSentence('Lab', { kind: 'declined', message: 'I cannot judge that.' })).toBe('The model declined: I cannot judge that.')
    expect(refusalSentence('Lab', { kind: 'unreachable', message: 'No answer within 4000 ms (the timeout).' })).toBe(
      'No answer within 4000 ms (the timeout).',
    )
  })

  it('lists its primitives in the order they are asked, and only the ones that were', () => {
    expect(testRows(done({ score: yes, noul: yes })).map((r) => [r.primitive, r.label])).toEqual([
      ['noul', 'Yes or no'],
      ['score', 'How much'],
    ])
    expect(testRows(undefined)).toEqual([])
  })
})

describe('the capability sheet', () => {
  const sheet = { primitives: ['noul', 'choice'], fansOut: false, calibration: 'classifier' }
  it("is three layers: unserved by the wire, untested, and what the newest Test measured — never a catalog's no", () => {
    expect(mergeCapabilities(sheet, undefined).map((c) => c.state)).toEqual(['untested', 'untested', 'unserved'])
    expect(mergeCapabilities(sheet, done({ noul: yes, choice: flat })).map((c) => c.state)).toEqual(['yes', 'uncalibrated', 'unserved'])
    const no = mergeCapabilities(sheet, done({ noul: refused }))
    expect(no[0]).toEqual({ primitive: 'noul', label: 'Yes or no', state: 'no', detail: 'logprobs is not supported' })
    const declined = { answered: false as const, kind: 'declined', message: 'I cannot judge that.' }
    expect(mergeCapabilities(sheet, done({ noul: declined }))[0]!.state).toBe('declined')
    // NO ANSWER IS NOT A NO: a timeout, an unreachable host or an unreadable
    // reply measured the host, not what the model can answer.
    for (const kind of ['unreachable', 'unreadable']) {
      const silent = { answered: false as const, kind, message: 'No answer within 1000 ms (the timeout).' }
      const caps = mergeCapabilities(sheet, done({ noul: silent, choice: silent }, { ok: false }))
      expect(caps.map((c) => c.state), kind).toEqual(['unanswered', 'unanswered', 'unserved'])
      expect(caps[0]!.detail).toBe('No answer within 1000 ms (the timeout).')
    }
    // A Test still running measures nothing yet.
    expect(mergeCapabilities(sheet, { state: 'running' }).map((c) => c.state)).toEqual(['untested', 'untested', 'unserved'])
    expect(mergeCapabilities(null, undefined).every((c) => c.state === 'unserved')).toBe(true)
  })
})

// ── The address ──────────────────────────────────────────────────────────────

describe('a link to one host', () => {
  const hosts = [OR, LAB, { ...OR, id: '7' }]
  const at = (href: string) => resolveHostLink(readHostLink(new URL(href, 'http://t').searchParams), hosts)

  it('opens the host it names, nothing for an id the registry does not list, and nothing before it answers', () => {
    expect(at('/models/decision?host=lab-ollama')).toEqual(LAB)
    expect(at('/models/decision?host=nope')).toBeNull()
    expect(at('/models/decision')).toBeNull()
    expect(resolveHostLink('lab-ollama', undefined)).toBeNull()
  })

  it('keeps an id exactly as written, where sv-router would have read a number', () => {
    expect(readHostLink(new URL('/models/decision?host=7', 'http://t').searchParams)).toBe('7')
    expect(at('/models/decision?host=7')?.id).toBe('7')
  })
})

// ── Where it decides ─────────────────────────────────────────────────────────

const site = (over: Partial<Site> = {}): Site => ({
  id: 'ticket-relevance',
  label: 'Ticket gate',
  primitive: 'noul',
  acts: 'Decides whether a ticket message needs an agent.',
  on: false,
  floor: 0.8,
  defaultOn: false,
  defaultFloor: 0.8,
  reads: 'lean',
  floorWhy: '',
  switchLivesAt: null,
  measuredAt: null,
  ...over,
})

const shadow = (over: Partial<SiteShadow> = {}): SiteShadow => ({
  site: 'ticket-relevance',
  compared: 0,
  acted: 0,
  answered: 0,
  agreed: 0,
  judgments: 0,
  calibrated: 0,
  models: [],
  tokensIn: 0,
  metered: 0,
  p50Ms: null,
  p99Ms: null,
  meanCertaintyWhenDisagreed: null,
  provider: null,
  newest: null,
  ...over,
})

const two = [
  { model: 'jev-1.14', judgments: 3 },
  { model: 'jev-1.13', judgments: 2 },
]

describe('pct', () => {
  it('rounds to a whole percent, and says nothing over nothing', () => {
    expect(pct(1, 3)).toBe('33%')
    expect(pct(2, 3)).toBe('67%')
    expect(pct(3, 3)).toBe('100%')
    expect(pct(0, 4)).toBe('0%')
    expect(pct(0, 0)).toBe('—')
  })
})

describe('siteStatus', () => {
  it('says a site switched elsewhere is set elsewhere, whatever its numbers', () => {
    expect(siteStatus(site({ switchLivesAt: 'Guardrails', on: true }), shadow({ models: two, compared: 5 }))).toEqual({
      status: 'idle',
      word: 'Set elsewhere',
    })
  })

  it('puts two models at one site above everything else it switches here', () => {
    expect(siteStatus(site({ on: true }), shadow({ models: two }))).toEqual({ status: 'warn', word: 'Mixed models' })
    expect(siteStatus(site(), shadow({ models: two, compared: 5 }))).toEqual({ status: 'warn', word: 'Mixed models' })
  })

  it('says a site that is on is deciding', () => {
    expect(siteStatus(site({ on: true }), undefined)).toEqual({ status: 'ok', word: 'Deciding' })
    expect(siteStatus(site({ on: true }), shadow({ models: [two[0]!], compared: 5 }))).toEqual({ status: 'ok', word: 'Deciding' })
  })

  it('says an off site with comparisons is comparing, and one without is off', () => {
    expect(siteStatus(site(), shadow({ compared: 1 }))).toEqual({ status: 'idle', word: 'Comparing' })
    expect(siteStatus(site(), shadow())).toEqual({ status: 'idle', word: 'Off' })
    expect(siteStatus(site(), undefined)).toEqual({ status: 'idle', word: 'Off' })
  })
})

describe('siteFacts', () => {
  const labels = (m: SiteShadow) => siteFacts(m).map((f) => f.label)
  const value = (m: SiteShadow, label: string) => siteFacts(m).find((f) => f.label === label)?.value

  it('says nothing for a site with no traffic', () => {
    expect(siteFacts(shadow())).toEqual([])
  })

  it('gives agreement over the answered comparisons, and counts the silent ones apart', () => {
    expect(value(shadow({ compared: 4, answered: 4, agreed: 3 }), 'Agreement')).toBe('75% of 4 answered')
    expect(value(shadow({ compared: 10, answered: 8, agreed: 6 }), 'Agreement')).toBe('75% of 8 answered, silent on 2 of 10')
    expect(value(shadow({ compared: 3, answered: 0 }), 'Agreement')).toBe('— of 0 answered, silent on 3 of 3')
  })

  it('leaves agreement out once a site has only decided alone, rather than reading 100%', () => {
    const alone = shadow({ acted: 1 })
    expect(labels(alone)).not.toContain('Agreement')
    expect(value(alone, 'Decided alone')).toBe('1 turn since it was turned on')
    expect(value(shadow({ acted: 3 }), 'Decided alone')).toBe('3 turns since it was turned on')
  })

  it('gives the speed only when it was measured', () => {
    expect(labels(shadow({ compared: 1, answered: 1 }))).not.toContain('Speed')
    expect(value(shadow({ p50Ms: 120, p99Ms: 900 }), 'Speed')).toBe('120 ms median, 900 ms at the 99th percentile')
    expect(value(shadow({ p50Ms: 120, p99Ms: null }), 'Speed')).toBe('120 ms median, 0 ms at the 99th percentile')
  })

  it('names the model only when exactly one answered', () => {
    expect(siteFacts(shadow({ models: [two[0]!] })).find((f) => f.label === 'Answered by')).toEqual({
      label: 'Answered by',
      value: 'jev-1.14',
      mono: true,
    })
    expect(labels(shadow({ models: two }))).not.toContain('Answered by')
    expect(labels(shadow())).not.toContain('Answered by')
  })

  it('gives the cost over the calls that reported usage, and says how many reported none', () => {
    expect(value(shadow({ compared: 1, answered: 1, metered: 1, tokensIn: 40 }), 'Cost')).toBe('40 input tokens over 1 call')
    expect(value(shadow({ compared: 3, acted: 2, metered: 5, tokensIn: 200 }), 'Cost')).toBe('200 input tokens over 5 calls')
    expect(value(shadow({ compared: 3, acted: 2, metered: 4, tokensIn: 160 }), 'Cost')).toBe(
      '160 input tokens over 4 calls, 1 reported none',
    )
  })

  it('says when a provider reports no usage at all, and says no cost for no traffic', () => {
    expect(value(shadow({ compared: 2 }), 'Cost')).toBe('This provider reports no token usage')
    expect(value(shadow({ acted: 2 }), 'Cost')).toBe('This provider reports no token usage')
    expect(labels(shadow())).not.toContain('Cost')
  })

  it('lists the facts in a fixed order', () => {
    const all = shadow({ compared: 2, answered: 2, agreed: 2, acted: 1, p50Ms: 80, p99Ms: 200, models: [two[0]!], metered: 3, tokensIn: 90 })
    expect(labels(all)).toEqual(['Agreement', 'Speed', 'Decided alone', 'Answered by', 'Cost'])
  })
})

describe('latency words', () => {
  it("says an answer's own request time, and a shared one as shared", () => {
    expect(latencyWords({ latencyMs: 812 })).toBe('812 ms')
    expect(latencyWords({ latencyMs: 20_003, fanned: 1 })).toBe('20,003 ms')
    expect(latencyWords({ latencyMs: 812, fanned: 3 })).toBe('812 ms, one request for 3 answers')
    expect(latencyWords({})).toBeNull()
  })
})
