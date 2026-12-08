// Keeping an installed MCP package current: the words the card, the Manage
// dialog and the update dialog use for an update, a rebuild or a roll back,
// and the small rules the forms share. The api owns every run (its state
// rides on the server row as `upkeep`); this module only reads it. In lib/
// (not routes/) so vitest can pin the sentences.

/** One run, as the server row reports it. */
export interface UpkeepRunRow {
  kind: 'update' | 'rebuild' | 'rollback'
  phase: 'preparing' | 'switching' | 'verifying' | 'done' | 'failed'
  /** What the run moves to: "main@def5678", "2.3.0". */
  target: string
  startedAt: number
  finishedAt?: number | null
  error?: string | null
  tools?: number | null
  /** A failed start that put the previous version back. */
  rolledBack?: boolean | null
}

/** The row's `upkeep`: computed by the api for every package server. */
export interface UpkeepRow {
  /** What runs now: "main@abc1234", "v1.2.0", "2.2.2", "ghcr.io/x/y:1.0". */
  current: string
  /** What updates follow: "main of owner/repo", "npm @scope/x". */
  tracks: string
  updatable: boolean
  /** Why there are no updates to offer, when `updatable` is false. */
  why?: string | null
  check?: {
    checkedAt: number
    available?: { label: string; compareUrl?: string | null } | null
    error?: string | null
  } | null
  run?: UpkeepRunRow | null
  /** The version a roll back returns to. */
  previous?: string | null
  autoUpdate: boolean
  canRebuild: boolean
}

const ACTIVE = new Set<UpkeepRunRow['phase']>(['preparing', 'switching', 'verifying'])

/** A run still in flight: the api is building, switching or starting it. */
export const runActive = (run: UpkeepRunRow | null | undefined): run is UpkeepRunRow => !!run && ACTIVE.has(run.phase)

/** The status word for a run in flight. */
export function runLabel(run: UpkeepRunRow): string {
  return run.kind === 'rebuild' ? 'Rebuilding' : run.kind === 'rollback' ? 'Rolling back' : 'Updating'
}

/** The sentence behind a run in flight, by phase. The current version keeps
 *  serving until the switch, which is the thing worth saying while it builds. */
export function runDetail(run: UpkeepRunRow): string {
  switch (run.phase) {
    case 'preparing':
      if (run.kind === 'rollback') return `Getting ${run.target} ready. The current version keeps serving until it is.`
      if (run.kind === 'rebuild') return `Building the image again. The current version keeps serving until it is ready.`
      return `Getting ${run.target} ready. The current version keeps serving until it is.`
    case 'switching':
      return `Switching to ${run.target}.`
    case 'verifying':
      return `Starting ${run.target} and listing its tools.`
    default:
      return ''
  }
}

const tools = (n: number | null | undefined) => (n == null ? '' : `, ${n} tool${n === 1 ? '' : 's'}`)

/** How a finished run ended, in one sentence; null while it runs. */
export function runOutcome(run: UpkeepRunRow | null | undefined): { text: string; failed: boolean } | null {
  // The phase itself, not runActive: its guard would narrow a finished run to never.
  if (!run || ACTIVE.has(run.phase)) return null
  const why = run.error?.trim().replace(/\.$/, '')
  if (run.phase === 'done') {
    if (run.kind === 'rebuild') return { text: `Rebuilt${tools(run.tools)}.`, failed: false }
    if (run.kind === 'rollback') return { text: `Rolled back to ${run.target}${tools(run.tools)}.`, failed: false }
    return { text: `Updated to ${run.target}${tools(run.tools)}.`, failed: false }
  }
  const what = run.kind === 'rebuild' ? 'The rebuild' : run.kind === 'rollback' ? `Rolling back to ${run.target}` : `The update to ${run.target}`
  if (run.rolledBack) {
    return {
      text: `${what} failed when it started, so the previous version is running again${why ? `: ${why}` : ''}.`,
      failed: true,
    }
  }
  return { text: `${what} failed, and nothing changed${why ? `: ${why}` : ''}.`, failed: true }
}

/** The version the row can move to now — none while a run is in flight. */
export function updateAvailable(u: UpkeepRow | null | undefined): { label: string; compareUrl?: string | null } | null {
  if (!u || !u.updatable || runActive(u.run)) return null
  return u.check?.available ?? null
}

/** A failed run the card should still mention: the last run failed, no run
 *  has started since, and no check has run since either — the bell notice is
 *  the lasting record, so a later check (every six hours) retires the chip
 *  and the card goes back to saying what is available. */
export function lastRunFailed(u: UpkeepRow | null | undefined): string | null {
  const out = runOutcome(u?.run)
  if (!out?.failed) return null
  const finished = u?.run?.finishedAt
  const checked = u?.check?.checkedAt
  if (finished != null && checked != null && checked > finished) return null
  return out.text
}

/** A server name the api takes: `^[a-z0-9][a-z0-9_-]*$`, at most 60. Null
 *  when it is fine, else the sentence to show under the field. */
export function serverNameProblem(name: string): string | null {
  const n = name.trim()
  if (!n) return 'Give it a name.'
  if (n.length > 60) return 'At most 60 characters.'
  if (!/^[a-z0-9][a-z0-9_-]*$/.test(n)) return 'Lowercase letters, digits, - and _ only, starting with a letter or digit.'
  return null
}

/** Hosts whose repository links a shared install link may read without a
 *  click. Any other host is read only when the admin asks: reading makes this
 *  server fetch the address. */
const WELL_KNOWN = new Set(['github.com', 'www.github.com', 'gitlab.com', 'bitbucket.org', 'codeberg.org'])

export function readsWithoutAsking(link: string): boolean {
  const l = link.trim()
  if (!l) return false
  // owner/repo is GitHub's shorthand.
  if (/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(l)) return true
  const scp = /^git@([^:/]+):/.exec(l)
  if (scp) return WELL_KNOWN.has((scp[1] ?? '').toLowerCase())
  try {
    const u = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(l) ? l : `https://${l}`)
    return u.protocol === 'https:' && WELL_KNOWN.has(u.hostname.toLowerCase())
  } catch {
    return false
  }
}

/** The env merge the configure form writes: typed values set a variable,
 *  removed names (that nothing re-sets) clear it, and blank fields keep what
 *  is stored. Names are trimmed; empty names are ignored. */
export function envMerge(
  values: Record<string, string>,
  rows: Array<{ name: string; value: string }>,
  removed: string[],
): Record<string, string | null> {
  const out: Record<string, string | null> = {}
  for (const [k, v] of Object.entries(values)) if (k.trim() && v.trim()) out[k.trim()] = v
  for (const r of rows) if (r.name.trim() && r.value.trim()) out[r.name.trim()] = r.value
  for (const k of removed) if (!(k in out)) out[k] = null
  return out
}

/** An env variable name a container accepts. */
export const envNameOk = (name: string) => /^[A-Za-z_][A-Za-z0-9_]*$/.test(name.trim())

/** "Checked 5 minutes ago" for the last update check, or null. */
export function checkedAgo(u: UpkeepRow | null | undefined, relative: (iso: string) => string): string | null {
  const at = u?.check?.checkedAt
  return at ? `Checked ${relative(new Date(at).toISOString())}` : null
}
