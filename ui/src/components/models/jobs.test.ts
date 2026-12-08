// Models › Roles opens on the job its address names, whichever of its two
// reads answers first. Judging holds only workers, so the menu has no
// Judging until the workers' read lands — and the roles' read often lands
// first, because the Manage overview's Models tile caches it.
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { JOB_CATEGORIES, jobsOf, pickJob } from './jobs'
import type { ModelRoleRow, PlatformAgentRow, Slot } from './slot'

const role = (id: string): Slot => ({
  kind: 'role',
  id: `role:${id}`,
  row: { role: id, label: id, hint: '', wired: true, requires: [] } satisfies ModelRoleRow,
})
const agent = (id: string): Slot => ({
  kind: 'agent',
  id: `agent:${id}`,
  row: { id, label: id, job: '', skills: [], auto: 'utility', assignable: true } satisfies PlatformAgentRow,
})

// The two catalogs as /api/admin/model-roles and /api/admin/platform-agents
// send them.
const ROLES = [
  'research-recon',
  'research-brief',
  'research-expedition',
  'code-light',
  'code-standard',
  'code-heavy',
  'utility',
  'vision',
  'image-generation',
].map(role)
const AGENTS = [
  'blurb-writer',
  'titler',
  'summarizer',
  'librarian',
  'muse',
  'distiller',
  'concluder',
  'briefer',
  'judge',
  'ticket-relevance',
].map(agent)

/** The pane's pass: the menu over what has landed, and the job it opens. */
const open = (slots: Slot[], at: { clicked?: string | null; asked: unknown; settled: boolean }) =>
  pickJob(
    jobsOf(slots).map((c) => c.id),
    { ...at, clicked: at.clicked ?? null },
  )

describe('which job Models › Roles opens', () => {
  it('opens Judging for ?job=judging when the roles answer before the workers', () => {
    // Only the roles have landed: no Judging in the menu yet, and the first
    // job is not opened in its place.
    expect(jobsOf(ROLES).map((c) => c.id)).not.toContain('judging')
    expect(open(ROLES, { asked: 'judging', settled: false })).toBeNull()
    // The workers land: the same address now opens Judging.
    expect(open([...ROLES, ...AGENTS], { asked: 'judging', settled: true })).toBe('judging')
  })

  it('opens Judging for ?job=judging when the workers answer first', () => {
    expect(open(AGENTS, { asked: 'judging', settled: false })).toBe('judging')
    expect(open([...ROLES, ...AGENTS], { asked: 'judging', settled: true })).toBe('judging')
  })

  it('opens the first job with no address, chosen from the whole menu', () => {
    // The workers alone would make Chores the first job; nothing opens until
    // the roles are in and Research is.
    expect(open(AGENTS, { asked: null, settled: false })).toBeNull()
    expect(open([...ROLES, ...AGENTS], { asked: null, settled: true })).toBe('research')
  })

  it('opens the first job for an address no job has, once both reads are in', () => {
    // sv-router parses query values: `?job=` is '', `?job=true` is true,
    // `?job=7` is 7.
    for (const asked of ['nope', '', true, 7]) {
      expect(open(ROLES, { asked, settled: false })).toBeNull()
      expect(open([...ROLES, ...AGENTS], { asked, settled: true })).toBe('research')
    }
  })

  it('opens the first job when the workers read failed, as no Judging will come', () => {
    // A failed read is not pending: settled, with only the roles' slots.
    expect(open(ROLES, { asked: 'judging', settled: true })).toBe('research')
  })

  it('follows a click over the address', () => {
    expect(open([...ROLES, ...AGENTS], { clicked: 'workbench', asked: 'judging', settled: true })).toBe('workbench')
  })

  it('files the judge and the ticket gate under Judging, and an unknown slot under Other', () => {
    const jobs = jobsOf([...ROLES, ...AGENTS, agent('new-worker')])
    expect(jobs.find((c) => c.id === 'judging')?.slots.map((s) => s.id)).toEqual(['agent:judge', 'agent:ticket-relevance'])
    expect(jobs.find((c) => c.id === 'other')?.slots.map((s) => s.id)).toEqual(['agent:new-worker'])
    // Every slot of both catalogs files under a named job, not Other.
    expect(jobsOf([...ROLES, ...AGENTS]).map((c) => c.id)).not.toContain('other')
  })

  it("lands Quality review's judge-model link on the job that holds the judge", () => {
    const src = readFileSync(new URL('../../routes/app/AdminJudgePanel.svelte', import.meta.url), 'utf8')
    const m = /href="\/models\/roles\?job=([^"]+)"/.exec(src)
    if (!m) throw new Error('AdminJudgePanel.svelte has no /models/roles?job= link')
    const job = JOB_CATEGORIES.find((c) => c.id === m[1])
    expect(job?.label).toBe('Judging')
    expect(job?.ids).toContain('agent:judge')
  })
})
