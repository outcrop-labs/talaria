// Models › Roles: the job menu, and which job the pane opens on.
//
// Runtime-dependency-free, like components/models/fitness.ts, so vitest's
// node environment can load it; ModelsRolesPanel.svelte holds the two reads.
import type { Slot } from './slot'

export interface JobCategory {
  id: string
  label: string
  blurb: string
  info?: string
}

/** A category with the slots of both catalogs that file under it. */
export interface Job extends JobCategory {
  slots: Slot[]
}

// THE MENU IS THE CATEGORIES. Every setting in both catalogs files under
// exactly one, and a category's members mostly share the fallback chain
// its blurb names — Chores rides the Utility chain (Utility at its head),
// Writing is the Muse family — so the grouping doubles as the resolution
// map. Judging is filed by what its two workers do, not their chain: the
// judge falls back to pl-main and the ticket gate to Utility, as each row's
// Auto says. Anything a later build adds to either catalog
// without a home here lands in Other rather than silently vanishing from
// the menu.
//
// The ids are addresses: `/models/roles?job=<id>` opens one, which is how
// Agent policy › Oversight's judge-model line lands on Judging.
export const JOB_CATEGORIES: ReadonlyArray<JobCategory & { ids: readonly string[] }> = [
  {
    id: 'research',
    label: 'Research',
    blurb: 'The search stages behind every research run.',
    info: 'A stage fetches through a web-search tool the harness supplies, or through a model that browses on its own. Without either, a run has nothing to fetch with.',
    ids: ['role:research-recon', 'role:research-brief', 'role:research-expedition'],
  },
  {
    id: 'workbench',
    label: 'Coding',
    blurb: 'Agents pick how much effort a coding task gets. These pick the model that runs it.',
    ids: ['role:code-light', 'role:code-standard', 'role:code-heavy'],
  },
  {
    id: 'chores',
    label: 'Chores',
    blurb: 'Background upkeep: blurbs, titles, summaries and digests.',
    info: 'Everything here falls back to Utility, so Utility is the one pick that moves them all.',
    ids: ['role:utility', 'agent:blurb-writer', 'agent:titler', 'agent:summarizer', 'agent:librarian'],
  },
  {
    id: 'writing',
    label: 'Writing',
    blurb: 'Drafting and distilling. Each follows the model of the person asking, then Utility.',
    ids: ['agent:muse', 'agent:distiller', 'agent:concluder', 'agent:briefer'],
  },
  {
    id: 'judging',
    label: 'Judging',
    blurb: 'Checks what agents report on a ticket against what was asked, and which ticket messages are theirs to answer.',
    ids: ['agent:judge', 'agent:ticket-relevance'],
  },
  {
    id: 'eyes',
    label: 'Vision',
    blurb: 'Reads images for agents whose own model cannot.',
    ids: ['role:vision'],
  },
  {
    id: 'reserved',
    label: 'Reserved',
    blurb: 'For a feature that has not shipped. A pick takes effect the day it does.',
    ids: ['role:image-generation'],
  },
]

/** The menu over the slots read so far. A category none of them files under
 *  is left out, so a job whose catalog has not answered yet is not listed. */
export function jobsOf(slots: readonly Slot[]): Job[] {
  const known = new Set(JOB_CATEGORIES.flatMap((c) => c.ids))
  const out: Job[] = JOB_CATEGORIES.map(({ ids, ...c }) => ({ ...c, slots: slots.filter((s) => ids.includes(s.id)) })).filter(
    (c) => c.slots.length > 0,
  )
  const other = slots.filter((s) => !known.has(s.id))
  if (other.length) out.push({ id: 'other', label: 'Other', blurb: 'Settings added since this page was last arranged.', slots: other })
  return out
}

/** Which job the pane shows, worked out afresh from what is known now. A
 *  fixed menu, not a user library, so it opens ON a job rather than on a
 *  nothing-selected zero state: the one clicked, else the one `?job=` names,
 *  else the first.
 *
 *  Nothing is settled while either catalog is still on its first read. Judging
 *  holds only workers, so it is not in the menu until the workers' read lands,
 *  and the roles' read often lands first (the Manage overview caches it). An
 *  address that names a job not here yet therefore opens nothing until both
 *  reads are in, rather than opening the first job in its place; and with no
 *  address, the first job is not chosen from half a menu either.
 *
 *  `asked` is sv-router's parsed query value, which can be a number or a
 *  boolean, so it is compared as a string; an id no job has opens the first. */
export function pickJob(
  ids: readonly string[],
  at: { clicked: string | null; asked: unknown; settled: boolean },
): string | null {
  if (at.clicked != null && ids.includes(at.clicked)) return at.clicked
  const asked = at.asked == null ? null : String(at.asked)
  if (asked != null && ids.includes(asked)) return asked
  if (!at.settled) return null
  return ids[0] ?? null
}
