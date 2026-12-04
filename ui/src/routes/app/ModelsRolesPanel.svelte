<script lang="ts">
  import { createQuery, useQueryClient } from '@tanstack/svelte-query'
  import { searchParams } from 'sv-router'
  import EmptyState from '@/components/ui/EmptyState.svelte'
  import LibraryPane from '@/components/ui/LibraryPane.svelte'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import { getJson, putJson } from '@/lib/fetch-json'
  import { anyFailed, anyPending } from '@/components/ui/query-state'
  import { toastError } from '@/lib/toast.svelte'
  import CategoryDetail from '@/components/models/CategoryDetail.svelte'
  import { useModelNames } from '@/components/models/model-names.svelte'
  import { jobsOf, pickJob } from '@/components/models/jobs'
  import { slotState, type ModelRoleRow, type PlatformAgentRow, type RoleIssue, type Slot, type SlotNote } from '@/components/models/slot'

  // ── Roles & workers — which model runs what ────────────────────────────────
  // Two catalogs, one question. The old Platform tab answered it for
  // Talaria's own named workers in a stacked panel while this tab answered it
  // for activity classes in a library — two layouts for one act, so the
  // workers joined the library. Both PUT endpoints survive unchanged; this
  // pane only merges the ASK (and dispatches each save back to the route that
  // owns its validation).
  type ModelRolesData = {
    roles: ModelRoleRow[]
    assignments: Record<string, string>
    models: string[]
    issues: RoleIssue[]
    /** Per-role reasoning-effort preference (null = the model's own default). */
    efforts: Record<string, string | null>
  }
  type PlatformAgentsData = {
    agents: PlatformAgentRow[]
    assignments: Record<string, string>
    models: string[]
    /** Per-agent reasoning-effort preference (null = the model's default). */
    efforts: Record<string, string | null>
  }

  const qc = useQueryClient()
  const rolesQuery = createQuery(() => ({
    queryKey: ['model-roles'],
    queryFn: (): Promise<ModelRolesData> => getJson<ModelRolesData>('/api/admin/model-roles'),
  }))
  const agentsQuery = createQuery(() => ({
    queryKey: ['platform-agents'],
    queryFn: (): Promise<PlatformAgentsData> => getJson<PlatformAgentsData>('/api/admin/platform-agents'),
  }))

  // Both catalogs into one list of slots, each with a kind-prefixed id.
  const slots = $derived.by(() => {
    const out: Slot[] = []
    for (const r of rolesQuery.data?.roles ?? []) out.push({ kind: 'role', id: `role:${r.role}`, row: r })
    for (const a of agentsQuery.data?.agents ?? []) out.push({ kind: 'agent', id: `agent:${a.id}`, row: a })
    return out
  })
  const assignmentOf = (s: Slot) =>
    s.kind === 'role' ? rolesQuery.data?.assignments[s.row.role] : agentsQuery.data?.assignments[s.row.id]
  const effortOf = (s: Slot) =>
    (s.kind === 'role'
      ? rolesQuery.data?.efforts?.[s.row.role]
      : agentsQuery.data?.efforts?.[s.row.id]) ?? null

  // A line under one slot's own, for a job something else can also do.
  // The ticket gate's question is one of the decision model's sites.
  const SLOT_NOTES: Record<string, SlotNote> = {
    'agent:ticket-relevance': {
      text: 'The decision model can also answer this',
      link: 'Decision models › Where it decides',
      href: '/models/decision?site=ticket-relevance',
    },
  }

  // The menu is the categories: components/models/jobs.ts files every slot
  // of both catalogs under one, and its ids are addresses —
  // `/models/roles?job=<id>` opens one.
  const categories = $derived(jobsOf(slots))

  // Which job is open is worked out on every pass, never stored once: a
  // click, else `?job=`, else the first — and nothing is settled until both
  // reads have answered, because Judging holds only workers and is not in the
  // menu while the roles' read alone has landed (pickJob says why).
  let clicked = $state<string | null>(null)
  const selected = $derived.by(() => {
    const id = pickJob(
      categories.map((c) => c.id),
      { clicked, asked: searchParams.get('job'), settled: !anyPending(rolesQuery, agentsQuery) },
    )
    return categories.find((c) => c.id === id) ?? null
  })

  // One act, two endpoints: each route treats absent fields as "leave it
  // alone", so a model save and an effort save are the same PUT either way.
  // The refetch is what surfaces the unfit warning for a pick just made —
  // nothing blocks or reverts; the admin is told and the choice stands.
  const autosave = useAutosave()
  const save = async (slot: Slot, patch: { model?: string | null; effort?: string | null }) => {
    try {
      await putJson<{ ok: true }>(
        slot.kind === 'role' ? '/api/admin/model-roles' : '/api/admin/platform-agents',
        slot.kind === 'role' ? { role: slot.row.role, ...patch } : { id: slot.row.id, ...patch },
      )
    } catch (e) {
      toastError('Could not save that setting', e)
      return
    }
    autosave.flash()
    await qc.invalidateQueries({ queryKey: ['model-roles'] })
    await qc.invalidateQueries({ queryKey: ['platform-agents'] })
  }

  // The row's second line: the models the job's settings run on, each named
  // once, so the whole fleet still reads from the menu without clicking in.
  // A model the catalog names reads by that name, and one it does not is its id.
  const modelName = useModelNames()
  const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1)
  const sublineOf = (c: { slots: Slot[] }) => {
    const parts = new Map<string, { text: string; id: boolean }>()
    for (const s of c.slots) {
      const assigned = assignmentOf(s)
      const state = slotState(s, assigned)
      if (parts.has(state)) continue
      const name = state === assigned ? modelName(assigned) : sentence(state)
      parts.set(state, { text: name ?? state, id: !name })
    }
    return [...parts].map(([key, part]) => ({ key, ...part }))
  }

  // Both reads green or neither has data — one load-failed state for the
  // pane, not two competing banners.
  const loadFailed = $derived(anyFailed(rolesQuery, agentsQuery))
</script>

<!-- The window height left under the page header and the tab strip, so the
     pane ends where the page's bottom padding begins. -->
<div class="h-[calc(100vh-15.75rem)] min-h-[26rem]">
  <LibraryPane
    title="Jobs"
    groups={[{ items: categories }]}
    idOf={(c: (typeof categories)[number]) => c.id}
    labelOf={(c: (typeof categories)[number]) => c.label}
    selectedId={selected?.id ?? null}
    onSelect={(c: (typeof categories)[number]) => (clicked = c.id)}
    pending={anyPending(rolesQuery, agentsQuery)}
    notice={loadFailed
      ? {
          error: rolesQuery.error ?? agentsQuery.error,
          title: 'Could not load the model jobs',
          onRetry: () => {
            void rolesQuery.refetch()
            void agentsQuery.refetch()
          },
          variant: 'compact',
        }
      : null}
    listWidth="w-72"
    class="h-full"
  >
    {#snippet row(c: (typeof categories)[number])}
      <span class="block truncate font-medium leading-5 text-fg">{c.label}</span>
      <span class="block truncate font-sans text-xs leading-4 text-muted">
        {#each sublineOf(c) as part, i (part.key)}{i > 0 ? ' · ' : ''}<span class={part.id ? 'font-mono' : undefined}>{part.text}</span>{/each}
      </span>
    {/snippet}

    {#snippet empty()}
      <EmptyState
        icon="▤"
        title="Nothing selected"
        hint={loadFailed ? 'The model jobs could not be loaded. Retry on the left.' : 'Pick a job on the left to set its models.'}
      />
    {/snippet}

    {#snippet detail()}
      {#if selected}
        {#key selected.id}
          <CategoryDetail
            label={selected.label}
            blurb={selected.blurb}
            info={selected.info}
            slots={selected.slots}
            models={rolesQuery.data?.models ?? agentsQuery.data?.models ?? []}
            issues={rolesQuery.data?.issues ?? []}
            notes={SLOT_NOTES}
            {assignmentOf}
            {effortOf}
            onSave={(slot, patch) => void save(slot, patch)}
          />
        {/key}
      {/if}
    {/snippet}
  </LibraryPane>
</div>
