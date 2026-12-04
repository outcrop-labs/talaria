import { describe, expect, it } from 'vitest'
import {
  checkedAgo,
  envMerge,
  envNameOk,
  lastRunFailed,
  readsWithoutAsking,
  runActive,
  runDetail,
  runLabel,
  runOutcome,
  serverNameProblem,
  updateAvailable,
  type UpkeepRow,
  type UpkeepRunRow,
} from './mcp-upkeep'

const run = (over: Partial<UpkeepRunRow> = {}): UpkeepRunRow => ({
  kind: 'update',
  phase: 'preparing',
  target: 'main@def5678',
  startedAt: 1,
  ...over,
})

const upkeep = (over: Partial<UpkeepRow> = {}): UpkeepRow => ({
  current: 'main@abc1234',
  tracks: 'main of acme/mcp',
  updatable: true,
  autoUpdate: false,
  canRebuild: true,
  ...over,
})

describe('runs', () => {
  it('a run is in flight while it prepares, switches or verifies', () => {
    expect(runActive(run())).toBe(true)
    expect(runActive(run({ phase: 'switching' }))).toBe(true)
    expect(runActive(run({ phase: 'verifying' }))).toBe(true)
    expect(runActive(run({ phase: 'done' }))).toBe(false)
    expect(runActive(run({ phase: 'failed' }))).toBe(false)
    expect(runActive(null)).toBe(false)
  })

  it('names the run by what it does', () => {
    expect(runLabel(run())).toBe('Updating')
    expect(runLabel(run({ kind: 'rebuild' }))).toBe('Rebuilding')
    expect(runLabel(run({ kind: 'rollback' }))).toBe('Rolling back')
  })

  it('says the current version keeps serving while the new one is prepared', () => {
    expect(runDetail(run())).toBe('Getting main@def5678 ready. The current version keeps serving until it is.')
    expect(runDetail(run({ kind: 'rebuild' }))).toBe('Building the image again. The current version keeps serving until it is ready.')
    expect(runDetail(run({ phase: 'switching' }))).toBe('Switching to main@def5678.')
    expect(runDetail(run({ phase: 'verifying' }))).toBe('Starting main@def5678 and listing its tools.')
  })

  it('a finished run says how it ended, with the tool count', () => {
    expect(runOutcome(run())).toBeNull()
    expect(runOutcome(run({ phase: 'done', tools: 9 }))).toEqual({ text: 'Updated to main@def5678, 9 tools.', failed: false })
    expect(runOutcome(run({ phase: 'done', tools: 1, kind: 'rebuild' }))).toEqual({ text: 'Rebuilt, 1 tool.', failed: false })
    expect(runOutcome(run({ phase: 'done', kind: 'rollback', target: 'main@0123abc' }))).toEqual({
      text: 'Rolled back to main@0123abc.',
      failed: false,
    })
  })

  it('a failed start that rolled back says the previous version is back, in the server’s words', () => {
    expect(runOutcome(run({ phase: 'failed', rolledBack: true, error: 'package server exited — it said: ImportError.' }))).toEqual({
      text: 'The update to main@def5678 failed when it started, so the previous version is running again: package server exited — it said: ImportError.',
      failed: true,
    })
    expect(runOutcome(run({ phase: 'failed', error: 'docker build failed' }))).toEqual({
      text: 'The update to main@def5678 failed, and nothing changed: docker build failed.',
      failed: true,
    })
    expect(runOutcome(run({ phase: 'failed', kind: 'rebuild' }))?.text).toBe('The rebuild failed, and nothing changed.')
  })
})

describe('updateAvailable / lastRunFailed', () => {
  it('offers the checked version unless a run is in flight or the server cannot update', () => {
    const avail = { label: 'main@def5678', compareUrl: 'https://github.com/acme/mcp/compare/abc...def' }
    expect(updateAvailable(upkeep({ check: { checkedAt: 1, available: avail } }))).toEqual(avail)
    expect(updateAvailable(upkeep({ check: { checkedAt: 1, available: avail }, run: run() }))).toBeNull()
    expect(updateAvailable(upkeep({ check: { checkedAt: 1, available: avail }, updatable: false }))).toBeNull()
    expect(updateAvailable(upkeep({ check: { checkedAt: 1 } }))).toBeNull()
    expect(updateAvailable(null)).toBeNull()
  })

  it('remembers a failed run until another one starts', () => {
    expect(lastRunFailed(upkeep({ run: run({ phase: 'failed', error: 'x' }) }))).toBe('The update to main@def5678 failed, and nothing changed: x.')
    expect(lastRunFailed(upkeep({ run: run({ phase: 'done' }) }))).toBeNull()
    // A check after the failure retires the chip; one before it does not.
    const failedAt = run({ phase: 'failed', error: 'x', finishedAt: 2_000 })
    expect(lastRunFailed(upkeep({ run: failedAt, check: { checkedAt: 3_000 } }))).toBeNull()
    expect(lastRunFailed(upkeep({ run: failedAt, check: { checkedAt: 1_000 } }))).toContain('failed')
    expect(lastRunFailed(upkeep({ run: run() }))).toBeNull()
  })

  it('says when updates were last checked', () => {
    expect(checkedAgo(upkeep({ check: { checkedAt: 1_700_000_000_000 } }), () => '5 minutes ago')).toBe('Checked 5 minutes ago')
    expect(checkedAgo(upkeep(), () => 'x')).toBeNull()
  })
})

describe('forms', () => {
  it('a server name is the api’s slug', () => {
    expect(serverNameProblem('github-mcp')).toBeNull()
    expect(serverNameProblem('a_b-1')).toBeNull()
    expect(serverNameProblem('')).toBe('Give it a name.')
    expect(serverNameProblem('GitHub')).toMatch(/Lowercase/)
    expect(serverNameProblem('-x')).toMatch(/Lowercase/)
    expect(serverNameProblem('x'.repeat(61))).toBe('At most 60 characters.')
  })

  it('the env merge sets typed values, clears removed names, and keeps blanks', () => {
    expect(envMerge({ TOKEN: 'abc', EMPTY: '  ' }, [{ name: ' EXTRA ', value: 'v' }, { name: '', value: 'x' }], ['OLD', 'TOKEN'])).toEqual({
      TOKEN: 'abc',
      EXTRA: 'v',
      OLD: null,
    })
    expect(envMerge({}, [], [])).toEqual({})
  })

  it('env names are what a container accepts', () => {
    expect(envNameOk('GITHUB_TOKEN')).toBe(true)
    expect(envNameOk('_x1')).toBe(true)
    expect(envNameOk('1X')).toBe(false)
    expect(envNameOk('A-B')).toBe(false)
  })
})

describe('readsWithoutAsking', () => {
  it('reads well-known hosts on arrival', () => {
    for (const l of [
      'https://github.com/acme/mcp',
      'github.com/acme/mcp',
      'acme/mcp',
      'git@github.com:acme/mcp.git',
      'https://gitlab.com/g/p/-/tree/main/x',
      'https://bitbucket.org/a/b',
      'https://codeberg.org/a/b',
    ]) {
      expect(readsWithoutAsking(l), l).toBe(true)
    }
  })

  it('waits for a click before fetching any other address', () => {
    for (const l of ['https://git.internal.example/a/b', 'http://github.com/a/b', 'https://10.0.0.5/a/b', 'git@git.corp:a/b', '', 'not a link at all']) {
      expect(readsWithoutAsking(l), l).toBe(false)
    }
  })
})
