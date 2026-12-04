import { describe, expect, it } from 'vitest'
import {
  catalogLine,
  checkedLine,
  emptyHint,
  healthChecked,
  missingTools,
  serverStatus,
  staleAssignments,
  withoutMissing,
  type StatusInput,
} from './mcp-status'

const row = (over: Partial<StatusInput> = {}): StatusInput => ({
  enabled: true,
  builtin: false,
  appSlug: null,
  package: null,
  pkgStatus: null,
  authMode: 'org',
  oauthEnabled: false,
  orgConnected: null,
  oauthMeta: null,
  probe: null,
  tools: [],
  ...over,
})

describe('serverStatus', () => {
  it('lifecycle first: disabled and package pulls outrank everything', () => {
    expect(serverStatus(row({ enabled: false, probe: { state: 'auth-required', detail: 'x', at: '' } })).kind).toBe('disabled')
    expect(serverStatus(row({ package: {}, pkgStatus: 'pulling' })).kind).toBe('pulling')
    expect(serverStatus(row({ package: {}, pkgStatus: 'error' })).tone).toBe('danger')
  })

  it('a repository build reads as building, and its failure says why', () => {
    expect(serverStatus(row({ package: {}, pkgStatus: 'building' }))).toMatchObject({ kind: 'building', label: 'Building', tone: 'muted' })
    expect(serverStatus(row({ enabled: false, package: {}, pkgStatus: 'building' })).kind).toBe('disabled')
    const why = 'docker build failed: npm ERR! missing script: build'
    expect(serverStatus(row({ package: { pull: { state: 'error', error: why } }, pkgStatus: 'error' })).detail).toBe(why)
    // The build's own failure outranks an older discovery verdict, which
    // says nothing about why the image is missing.
    expect(serverStatus(row({ package: { pull: { error: why } }, pkgStatus: 'error', probe: { state: 'ok', detail: '3 tool(s)', at: '' } })).detail).toBe(why)
    // With no build error stored, discovery's words are all there is.
    expect(serverStatus(row({ package: { pull: {} }, pkgStatus: 'error', probe: { state: 'error', detail: 'exited', at: '' } })).detail).toBe('exited')
  })

  it('an update, rebuild or roll back in flight reads first after the admin’s own switch', () => {
    const run = { kind: 'update' as const, phase: 'preparing' as const, target: 'main@def5678', startedAt: 1 }
    expect(serverStatus(row({ package: {}, pkgStatus: 'ready', upkeep: { run }, tools: [{ name: 'x' }] }))).toMatchObject({
      kind: 'updating',
      label: 'Updating',
      tone: 'muted',
      detail: 'Getting main@def5678 ready. The current version keeps serving until it is.',
    })
    expect(serverStatus(row({ package: {}, pkgStatus: 'building', upkeep: { run: { ...run, kind: 'rebuild' } } })).label).toBe('Rebuilding')
    expect(serverStatus(row({ package: {}, upkeep: { run: { ...run, kind: 'rollback', phase: 'verifying' } } })).label).toBe('Rolling back')
    expect(serverStatus(row({ enabled: false, package: {}, upkeep: { run } })).kind).toBe('disabled')
    // A finished run leaves the ordinary verdict.
    expect(serverStatus(row({ package: {}, pkgStatus: 'ready', upkeep: { run: { ...run, phase: 'done' } }, tools: [{ name: 'x' }] })).kind).toBe('ready')
    expect(serverStatus(row({ package: {}, pkgStatus: 'ready', upkeep: { run: { ...run, phase: 'failed', rolledBack: true } }, tools: [{ name: 'x' }] })).kind).toBe('ready')
  })

  it('an app server whose app cannot serve says so, after the admin’s own switch', () => {
    const why = 'the app failed to build or load: mcp.ts: SyntaxError'
    const off = serverStatus(row({ appSlug: 'crm', appOff: why, probe: { state: 'error', detail: '1 tool; 1 left out', at: '' } }))
    expect(off).toMatchObject({ kind: 'app-off', label: 'App is off', tone: 'muted', detail: why, action: null })
    // The admin's disable is the admin's, and reads first.
    expect(serverStatus(row({ appSlug: 'crm', appOff: why, enabled: false })).kind).toBe('disabled')
    // Serving again: the ordinary verdict.
    expect(serverStatus(row({ appSlug: 'crm', appOff: null, tools: [{ name: 'crm_find' }] })).kind).toBe('ready')
  })

  it('a Google Workspace MCP server has no account of its own: the probe alone speaks', () => {
    expect(serverStatus(row({ authMode: 'google', probe: { state: 'ok', detail: '9 tool(s), 5 read-only allowed', at: '' } }))).toMatchObject({
      kind: 'ready',
      tone: 'success',
      detail: '9 tool(s), 5 read-only allowed',
      action: null,
    })
    expect(serverStatus(row({ authMode: 'google', probe: { state: 'error', detail: 'Google answered HTTP 403', at: '' } })).kind).toBe('error')
    expect(serverStatus(row({ authMode: 'google', enabled: false })).kind).toBe('disabled')
  })

  it('an org OAuth server that nobody connected asks for the connect — or the app first', () => {
    const dcr = serverStatus(row({ oauthEnabled: true, orgConnected: false, oauthMeta: { dcr: true, clientSet: false, dcrRejected: null } }))
    expect(dcr.kind).toBe('needs-connect')
    expect(dcr.action).toBe('connect')
    const github = serverStatus(row({ oauthEnabled: true, orgConnected: false, oauthMeta: { dcr: false, clientSet: false, dcrRejected: null } }))
    expect(github.kind).toBe('needs-oauth-app')
    expect(github.action).toBe('setup-oauth-app')
    const vercel = serverStatus(row({ oauthEnabled: true, orgConnected: false, oauthMeta: { dcr: true, clientSet: false, dcrRejected: 'invalid_redirect_uri' } }))
    expect(vercel.kind).toBe('needs-oauth-app')
    // A saved manual client goes back to plain connect.
    const saved = serverStatus(row({ oauthEnabled: true, orgConnected: false, oauthMeta: { dcr: false, clientSet: true, dcrRejected: null } }))
    expect(saved.kind).toBe('needs-connect')
  })

  it('a 401 from discovery on a header server is "needs credentials", with the probe sentence', () => {
    const s = serverStatus(row({ probe: { state: 'auth-required', detail: 'the server requires authentication (401): set its API key', at: '' } }))
    expect(s.kind).toBe('needs-key')
    expect(s.action).toBe('set-credentials')
    expect(s.detail).toContain('401')
  })

  it('per-user servers never ask the org for a key', () => {
    const s = serverStatus(row({ authMode: 'per-user', probe: { state: 'auth-required', detail: 'x', at: '' } }))
    expect(s.kind).toBe('per-user')
    expect(s.action).toBeNull()
  })

  it('reachability failures are danger with the probe detail', () => {
    expect(serverStatus(row({ probe: { state: 'unreachable', detail: 'fetch failed', at: '' } }))).toMatchObject({ kind: 'unreachable', tone: 'danger', detail: 'fetch failed' })
    expect(serverStatus(row({ probe: { state: 'error', detail: 'upstream 503', at: '' } })).kind).toBe('error')
  })

  it('good news: connected OAuth, a successful probe, or a catalog', () => {
    expect(serverStatus(row({ oauthEnabled: true, orgConnected: true })).kind).toBe('connected')
    expect(serverStatus(row({ probe: { state: 'ok', detail: '12 tool(s)', at: '' } })).kind).toBe('ready')
    expect(serverStatus(row({ tools: [{ name: 'a' }] })).kind).toBe('ready')
    expect(serverStatus(row({ builtin: true })).kind).toBe('ready')
  })

  it('a never-probed external server says so instead of claiming anything', () => {
    const s = serverStatus(row())
    expect(s.kind).toBe('untested')
    expect(s.tone).toBe('muted')
  })

  it('prints a sentence-case word for each verdict a row shows', () => {
    expect(serverStatus(row({ builtin: true })).label).toBe('Ready')
    expect(serverStatus(row({ oauthEnabled: true, orgConnected: true })).label).toBe('Connected')
    expect(serverStatus(row({ probe: { state: 'auth-required', detail: 'x', at: '' } })).label).toBe('Needs credentials')
    expect(serverStatus(row({ authMode: 'per-user' })).label).toBe('Each person signs in')
    expect(serverStatus(row()).label).toBe('Not checked yet')
  })
})

describe('serverStatus — the health pass verdicts', () => {
  const reconnect = { state: 'reconnect' as const, detail: 'the provider rejected the refresh of the connected account', at: '' }

  it('an org OAuth grant the provider refused reads needs sign-in, in the attention colour, with Connect as the action', () => {
    const s = serverStatus(row({ oauthEnabled: true, orgConnected: false, probe: reconnect }))
    expect(s).toMatchObject({ kind: 'reconnect', label: 'Needs sign-in', tone: 'warning', action: 'connect' })
    expect(s.detail).toContain('rejected the refresh')
  })

  it('reconnect outranks the OAuth-app setup prompt: the app existed, the grant is what went', () => {
    const s = serverStatus(row({ oauthEnabled: true, orgConnected: false, oauthMeta: { dcr: false, clientSet: false, dcrRejected: null }, probe: reconnect }))
    expect(s.kind).toBe('reconnect')
  })

  it('a stale reconnect probe after a fresh sign-in reads connected', () => {
    expect(serverStatus(row({ oauthEnabled: true, orgConnected: true, probe: reconnect })).kind).toBe('connected')
  })

  it('disabled still outranks reconnect', () => {
    expect(serverStatus(row({ enabled: false, oauthEnabled: true, orgConnected: false, probe: reconnect })).kind).toBe('disabled')
  })

  it('a per-user server the health pass could not reach says so instead of "per-user accounts"', () => {
    expect(serverStatus(row({ authMode: 'per-user', probe: { state: 'unreachable', detail: 'fetch failed', at: '' } }))).toMatchObject({
      kind: 'unreachable',
      tone: 'danger',
      detail: 'fetch failed',
    })
    expect(serverStatus(row({ authMode: 'per-user', probe: { state: 'error', detail: 'upstream 502', at: '' } }))).toMatchObject({ kind: 'error', tone: 'danger' })
  })

  it('a reachable per-user server stays per-user', () => {
    expect(serverStatus(row({ authMode: 'per-user', probe: { state: 'ok', detail: 'reachable', at: '' } })).kind).toBe('per-user')
  })

  it('a probe that carries stale assignments is still ready — the drift is the tab’s warning, not the server’s', () => {
    const s = serverStatus(row({ probe: { state: 'ok', detail: '2 tool(s)', at: '', staleAssignments: [{ agent: 'm', missing: ['x'] }] } }))
    expect(s.kind).toBe('ready')
  })
})

describe('checkedLine', () => {
  const rel = () => '5 minutes ago'
  it('says when the server was last asked, or nothing', () => {
    expect(checkedLine({ state: 'ok', detail: '', at: '2026-10-16T10:00:00.000Z' }, rel)).toBe('Checked 5 minutes ago')
    expect(checkedLine({ state: 'unreachable', detail: '', at: '2026-10-16T10:00:00.000Z' }, rel)).toBe('Checked 5 minutes ago')
    expect(checkedLine(null, rel)).toBeNull()
    expect(checkedLine({ state: 'ok', detail: '', at: '' }, rel)).toBeNull()
  })
})

describe('healthChecked', () => {
  const origin = (over: Partial<Parameters<typeof healthChecked>[0]> = {}) => ({
    builtin: false,
    appSlug: null,
    url: 'https://mcp.deepwiki.com/mcp',
    package: null,
    ...over,
  })
  it('asks remotes and oci-http packages', () => {
    expect(healthChecked(origin())).toBe(true)
    expect(healthChecked(origin({ url: 'http://10.0.0.1/mcp' }))).toBe(true)
    expect(healthChecked(origin({ url: 'talaria-pkg://x', package: { transport: 'http' } }))).toBe(true)
  })
  it('leaves stdio packages and the deployment\'s own servers alone', () => {
    expect(healthChecked(origin({ url: 'talaria-pkg://x', package: { transport: 'stdio' } }))).toBe(false)
    expect(healthChecked(origin({ builtin: true }))).toBe(false)
    expect(healthChecked(origin({ appSlug: 'crm' }))).toBe(false)
    expect(healthChecked(origin({ url: 'talaria-workbench://core' }))).toBe(false)
  })
})

describe('missing tools', () => {
  const tools = [{ name: 'read_wiki_structure' }, { name: 'ask_question' }]

  it('missingTools is the subset minus the catalog, deduped, in order', () => {
    expect(missingTools(['bogus', 'ask_question', 'gone', 'bogus'], tools)).toEqual(['bogus', 'gone'])
    expect(missingTools(['ask_question'], tools)).toEqual([])
  })

  it('no subset, or no catalog, means nothing is missing', () => {
    expect(missingTools(null, tools)).toEqual([])
    expect(missingTools(['anything'], [])).toEqual([])
    expect(missingTools([], tools)).toEqual([])
  })

  it('staleAssignments lists only the assignments that lost a tool', () => {
    expect(
      staleAssignments(
        [
          { agentModel: 'all', tools: null },
          { agentModel: 'fine', tools: ['ask_question'] },
          { agentModel: 'stale', tools: ['ask_question', 'bogus'] },
        ],
        tools,
      ),
    ).toEqual([{ agentModel: 'stale', missing: ['bogus'] }])
  })

  it('withoutMissing keeps the rest, and answers null when nothing would remain', () => {
    expect(withoutMissing(['ask_question', 'bogus'], ['bogus'])).toEqual(['ask_question'])
    expect(withoutMissing(['bogus'], ['bogus'])).toBeNull()
    expect(withoutMissing(['a', 'b'], [])).toEqual(['a', 'b'])
  })
})

describe('catalogLine / emptyHint', () => {
  const rel = () => '5 minutes ago'
  it('tells the three phases apart', () => {
    expect(catalogLine({ count: 0, syncedAt: null, syncing: false, phase: 'empty', error: null }, rel)).toBe('Catalog not synced yet')
    expect(catalogLine({ count: 0, syncedAt: null, syncing: true, phase: 'empty', error: null }, rel)).toContain('syncing')
    expect(catalogLine({ count: 1200, syncedAt: null, syncing: true, phase: 'syncing', error: null }, rel)).toBe('Catalog syncing — 1,200 servers so far')
    expect(catalogLine({ count: 21340, syncedAt: 1, syncing: false, phase: 'ready', error: null }, rel)).toBe('21,340 servers · synced 5 minutes ago')
    expect(catalogLine({ count: 21340, syncedAt: 1, syncing: false, phase: 'ready', error: 'registry 503' }, rel)).toContain('last sync failed')
    expect(catalogLine(undefined, rel)).toBe('')
  })

  it('an empty result reads differently before the first sync and after it', () => {
    expect(emptyHint({ count: 0, syncedAt: null, syncing: false, phase: 'empty', error: null }, 'github').title).toBe('Catalog not synced yet')
    expect(emptyHint({ count: 5, syncedAt: null, syncing: true, phase: 'syncing', error: null }, 'github').title).toBe('No match yet')
    expect(emptyHint({ count: 20000, syncedAt: 1, syncing: false, phase: 'ready', error: null }, 'github').title).toBe('No servers match “github”')
    expect(emptyHint(undefined, '').title).toBe('No servers')
  })
})
