// The Decision models tab against the api it reads, and the wiring that has
// to hold for its behaviour to: the v2 wire (and no v1 field) on GET
// /api/admin/decide, the light read behind the overview tile, a Test the
// server owns, `?host=` links (the Secrets page's among them) opening the
// host's dialog from the page rather than from a card, and a refusal quoted
// word for word. The Rust sources are read the way provider-link.test.ts
// reads its consts.
import { readFileSync } from 'node:fs'
import { render } from 'svelte/server'
import { describe, expect, it } from 'vitest'
import DecisionCapabilities from './DecisionCapabilities.svelte'
import DecisionTestResult from './DecisionTestResult.svelte'
import { probeKey, readHostLink, resolveHostLink, type DecideData, type PickView } from './decision'

const api = (file: string) => readFileSync(new URL(`../../../../../api/crates/${file}`, import.meta.url), 'utf8')
const ui = (file: string) => readFileSync(new URL(file, import.meta.url), 'utf8')
/** The members of the first `json!({ … })` after `marker` in a Rust source. */
const jsonKeys = (src: string, marker: string): string[] => {
  const from = src.indexOf(marker)
  if (from < 0) throw new Error(`${marker} is not in the source`)
  const body = src.slice(src.indexOf('json!({', from) + 'json!('.length)
  // To the brace that closes the object, so only its own top-level members count.
  let depth = 0
  let end = 0
  for (; end < body.length; end++) {
    if (body[end] === '{') depth++
    else if (body[end] === '}' && --depth === 0) break
  }
  return [...body.slice(0, end).matchAll(/^\s{8}"([A-Za-z]+)":/gm)].map((m) => m[1]!)
}

describe('GET /api/admin/decide, as the tab reads it', () => {
  const route = api('talaria-routes-admin/src/admin/admin_decide.rs')

  it('carries every member DecideData names, and none of the v1 panel’s', () => {
    const keys = jsonKeys(route, 'pub async fn get(')
    const wanted: Array<keyof DecideData> = [
      'presets',
      'wires',
      'hosts',
      'use',
      'useStatus',
      'timeoutMs',
      'defaultTimeoutMs',
      'catalogs',
      'probes',
      'shadow',
      'sites',
      'speechRooms',
    ]
    expect(keys.sort()).toEqual([...wanted].sort())
    for (const v1 of ['providers', 'config', 'configured']) expect(keys).not.toContain(v1)
  })

  it('answers ?view=pick with the pick in words and nothing else — what the overview tile reads', () => {
    const keys = jsonKeys(route, 'pub(crate) fn pick_view(')
    const wanted: Array<keyof PickView> = ['use', 'useStatus', 'hostLabel', 'endpointName']
    expect(keys.sort()).toEqual([...wanted].sort())
    expect(route).toContain('q.get("view").map(String::as_str) == Some("pick")')
  })

  it('takes no v1 body: the PUT is the pick and the budget, and the only POST is the ledger rows', () => {
    expect(route).not.toContain('apply_legacy_patch')
    expect(route).not.toContain('DecidePatch')
    expect(route).toContain('enum_member(obj, "action", &["rows"])')
  })

  it("keys a kept Test the way the tab looks it up", () => {
    expect(api('talaria-decide/src/probe.rs')).toMatch(/pub fn probe_key\(pick: &Pick\) -> String \{\s*format!\(\s*"\{\}\|\{\}\|\{\}",\s*pick\.host,\s*pick\.endpoint\.as_deref\(\)\.unwrap_or\(""\),\s*pick\.model\.as_deref\(\)\.unwrap_or\(""\)/)
    expect(probeKey({ host: 'h', model: 'm' })).toBe('h||m')
  })
})

describe('every surface reads and writes the v2 wire', () => {
  const files = [
    './DecisionTab.svelte',
    './DecisionModelSection.svelte',
    './DecisionHostModal.svelte',
    './DecisionAddHostModal.svelte',
    './DecisionSitesSection.svelte',
    './DecisionSiteModal.svelte',
    './decision-queries.ts',
    '../../manage/ModelsTile.svelte',
  ]
  it('never sends a v1 Test, catalog read or provider body', () => {
    for (const f of files) {
      const src = ui(f)
      expect(src, f).not.toMatch(/action: '(test|models)'/)
      expect(src, f).not.toMatch(/\bprovider: e\.currentTarget/)
      expect(src, f).not.toContain('DecisionPanel')
    }
  })

  it("the overview tile reads the light pick view, never the census's GET", () => {
    const tile = ui('../../manage/ModelsTile.svelte')
    expect(tile).toContain('useDecidePick(')
    expect(tile).not.toContain('useDecide(')
    expect(ui('./decision-queries.ts')).toContain("getJson<PickView>('/api/admin/decide?view=pick')")
  })

  it('starts a Test on the server and reads its progress back from the kept result', () => {
    const q = ui('./decision-queries.ts')
    expect(q).toContain('/test`')
    // Polled while one runs, so a reload mid-Test shows Testing… and then the result.
    expect(q).toMatch(/refetchInterval:[\s\S]*p\.state === 'running'\) \? 1500 : false/)
    for (const f of ['./DecisionModelSection.svelte', './DecisionHostModal.svelte']) {
      const src = ui(f)
      expect(src, f).toContain('testHost(')
      expect(src, f).toContain('shownProbe(data.probes, ')
    }
  })

  it("shows only what the server kept: no Test result is kept in the browser beside it", () => {
    // The server forgets a host's Tests when its URL, wire, path or key
    // changes; a copy here would outlive that and show an answer measured at
    // the old address — or under another pick — as current.
    const route = api('talaria-routes-admin/src/admin/admin_decide_hosts_id.rs')
    expect(route).toMatch(/if url\.is_some\(\) \|\| wire\.is_some\(\) \|\| path\.is_some\(\) \|\| key_changed \{[\s\S]{0,200}probe::forget_host/)
    for (const f of ['./DecisionModelSection.svelte', './DecisionHostModal.svelte']) {
      const src = ui(f)
      // What the POST answers is awaited, never stored.
      expect(src, f).toMatch(/^\s*await testHost\(/m)
      expect(src, f).not.toMatch(/=\s*await testHost\(/)
      expect(src, f).not.toMatch(/\bTestResult\b/)
      // Waiting is keyed by the pick it tested, and ends only once the GET
      // after it has landed.
      const test = src.slice(src.indexOf('const test = async'))
      const settle = test.slice(test.indexOf('} finally {'))
      expect(test.indexOf('pending = { ...pending, [k]: true }'), f).toBeGreaterThan(0)
      expect(settle.indexOf('await refreshDecide(qc)'), f).toBeGreaterThan(0)
      expect(settle.indexOf('await refreshDecide(qc)'), f).toBeLessThan(settle.indexOf('pending = { ...pending, [k]: false }'))
    }
  })
})

describe('a pick saved before hosts', () => {
  it("marks its own row on Your language models as the decision model, with the Test kept under the saved pick", () => {
    // The saved pick has no endpoint; the dialog's rows do. Compared as
    // saved, the row of the model that answers would offer Use and read Not
    // tested.
    const modal = ui('./DecisionHostModal.svelte')
    expect(modal).toContain('const usePick = $derived(resolvedPick(data.use, endpoints))')
    expect(modal).toContain('{@const inUse = samePick(usePick, pick)}')
    expect(modal).not.toContain('samePick(data.use, pick)')
    expect(modal).toMatch(/\{@const probe = probeOf\(pick\) \?\? \(inUse && savedBeforeHosts && data\.use \? probeOf\(data\.use\) : undefined\)\}/)
    expect(ui('./DecisionTab.svelte')).toContain('<DecisionHostModal host={openHost} {data} endpoints={endpointsQuery.data ?? []}')
  })
})

describe('adding a host', () => {
  it('keeps a typed key when the lenders answer after it, and forgets it on another preset', () => {
    const modal = ui('./DecisionAddHostModal.svelte')
    // Typing a key decides against borrowing, so a lender that turns up
    // later does not swap the key for a borrowed one.
    const field = modal.slice(modal.indexOf('id="decide-host-key"'))
    expect(field.slice(0, field.indexOf('/>'))).toContain('oninput={() => (borrow ??= false)}')
    expect(modal).toContain('const borrowing = $derived(lenders.length > 0 && (borrow ?? true))')
    const pickPreset = modal.slice(modal.indexOf('const pickPreset'), modal.indexOf('// Who may lend a key'))
    expect(pickPreset).toContain("apiKey = ''")
  })
})

describe('a link to one host', () => {
  it('is the address the Secrets page gives a host key, and it opens that host', () => {
    expect(api('talaria-secret-health/src/lib.rs')).toContain('format!("/models/decision?host={host}")')
    const id = 'lab-ollama'
    const params = new URL(`/models/decision?host=${id}`, 'http://t').searchParams
    expect(resolveHostLink(readHostLink(params), [{ id }])).toEqual({ id })
  })

  it("opens the host's dialog from the page, closes by clearing the address, and no card owns it", () => {
    const tab = ui('./DecisionTab.svelte')
    expect(tab).toContain('readHostLink(searchParams.toURLSearchParams())')
    expect(tab).toContain('resolveHostLink(openId, data?.hosts)')
    expect(tab).toContain("searchParams.set('host', id)")
    expect(tab).toContain("searchParams.delete('host')")
    expect(tab).toContain('<DecisionHostModal')
    expect(ui('./DecisionHostCard.svelte')).not.toContain('DecisionHostModal')
    // A just-added host opens straight away, as a new provider does.
    expect(tab).toContain("onAdded={(id) => manage(id, 'manage')}")
  })

  it('is the Models page’s tab, with Add host as its header primary', () => {
    const page = ui('../../../routes/app/Models.svelte')
    expect(page).toContain('<DecisionTab')
    expect(page).toMatch(/tab === 'decision'[\s\S]{0,120}Add host/)
  })
})

describe('a removal names what it turns off', () => {
  it('a host in use is a 409 the dialog confirms, then forces', () => {
    const modal = ui('./DecisionHostModal.svelte')
    const remove = modal.slice(modal.indexOf('const removeThisHost'))
    expect(remove.indexOf('removeHost(host.id)')).toBeLessThan(remove.indexOf('r.needsForce'))
    expect(remove).toContain('Decisions turn off: every site runs its own path.')
    expect(remove.indexOf('r.needsForce')).toBeLessThan(remove.indexOf('removeHost(host.id, true)'))
  })

  it("a key is removed with removeKey, after asking — never an empty apiKey", () => {
    const modal = ui('./DecisionHostModal.svelte')
    expect(modal).toContain('save({ removeKey: true }')
    expect(modal).not.toMatch(/apiKey:\s*''/)
  })
})

// ── What a Test shows, rendered ──────────────────────────────────────────────

const html = (probe: unknown, hostLabel = 'TypeSafe') =>
  render(DecisionTestResult, { props: { probe, hostLabel } as never }).body

describe('a Test, rendered', () => {
  it('reads Testing… while the server runs it, and Interrupted when the api restarted under it', () => {
    expect(html({ state: 'running' })).toContain('Testing…')
    expect(html({ state: 'interrupted' })).toContain('Interrupted')
    expect(html(undefined)).not.toContain('Testing')
  })

  it("quotes the host's refusal word for word", () => {
    const body = html({
      state: 'done',
      ok: false,
      outcomes: {},
      refusal: { kind: 'refused', status: 403, message: 'Must supply an API key! Check your request and try again.' },
    })
    expect(body).toContain('TypeSafe refused (403): Must supply an API key! Check your request and try again.')
  })

  it('shows each primitive that answered, and says when an answer carried no confidence', () => {
    const body = html({
      state: 'done',
      ok: true,
      latencyMs: 120,
      outcomes: {
        noul: { answered: true, calibrated: true, answer: 0.96, certainty: 0.92, latencyMs: 120 },
        choice: { answered: true, calibrated: false, answer: 'billing' },
      },
    })
    expect(body).toContain('Yes or no')
    expect(body).toContain('92% certain')
    expect(body).toContain('Pick one')
    expect(body).toContain('with no confidence')
    expect(body).toContain('Raw reply')
  })

  it("shows each answer's own request time, and says when one request answered several", () => {
    // The chat wire: three requests, each its own time — never the whole
    // Test's on every answer (a 20 s model read "60009 ms" three times).
    const chat = html({
      state: 'done',
      ok: true,
      latencyMs: 60_009,
      outcomes: {
        noul: { answered: true, calibrated: true, answer: 0.96, certainty: 0.92, latencyMs: 20_003, fanned: 1 },
        choice: { answered: true, calibrated: true, answer: 'billing', certainty: 0.9, latencyMs: 20_001, fanned: 1 },
      },
    })
    expect(chat).toContain('20,003 ms')
    expect(chat).toContain('20,001 ms')
    expect(chat).not.toContain('one request for')
    // System One: one request, three answers, its time on each, said so.
    const fanned = html({
      state: 'done',
      ok: true,
      latencyMs: 812,
      outcomes: { noul: { answered: true, calibrated: true, answer: 0.96, certainty: 0.92, latencyMs: 812, fanned: 3 } },
    })
    expect(fanned).toContain('812 ms, one request for 3 answers')
  })

  it('reads the outcome members the Test route writes', () => {
    const probe = api('talaria-decide/src/probe.rs')
    for (const k of ['answered', 'calibrated', 'answer', 'certainty', 'latencyMs', 'fanned', 'model']) {
      expect(jsonKeys(probe, 'fn answered(')).toContain(k)
    }
  })
})

describe('the capability sheet, rendered', () => {
  const sheet = { primitives: ['noul', 'choice'], fansOut: false, calibration: 'classifier' }
  const caps = (probe: unknown) => render(DecisionCapabilities, { props: { sheet, probe } as never }).body

  it('says untested rather than no, and leaves out what the wire cannot carry', () => {
    const body = caps(undefined)
    expect(body).toContain('Yes or no, untested')
    expect(body).toContain('Pick one, untested')
    expect(body).not.toContain('How much')
  })

  it('says refused only for a refusal: a Test that timed out got no answer', () => {
    const silent = { answered: false, kind: 'unreachable', message: 'No answer within 1000 ms (the timeout).' }
    const timedOut = caps({ state: 'done', ok: false, outcomes: { noul: silent, choice: silent }, refusal: silent })
    expect(timedOut).toContain('Yes or no, no answer')
    expect(timedOut).not.toContain('refused')
    const refused = { answered: false, kind: 'refused', status: 403, message: 'Must supply an API key!' }
    expect(caps({ state: 'done', ok: false, outcomes: { noul: refused } })).toContain('Yes or no, refused')
  })
})
