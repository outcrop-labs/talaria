<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import NoticeRow from '@/components/admin/NoticeRow.svelte'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSaveBar from '@/components/settings/SettingsSaveBar.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Checkbox from '@/components/ui/Checkbox.svelte'
  import Input from '@/components/ui/Input.svelte'
  import QueryState from '@/components/ui/QueryState.svelte'
  import Skeleton from '@/components/ui/Skeleton.svelte'
  import { inlineEditKeys } from '@/components/ui/control'
  import { useSavedFlash } from '@/components/ui/save-button.svelte'
  import { sameToolsets, toggleToolset, toolsetRows } from '@/components/fleet/toolsets'
  import { budgetSummary } from '@/components/models/budgets'
  import { putJson } from '@/lib/fetch-json'
  import { toastError } from '@/lib/toast.svelte'
  import { useAdminSettings } from './admin'

  const qc = useQueryClient()
  const query = useAdminSettings()
  const data = $derived(query.data)
  const autosave = useAutosave()
  let days = $state('')
  const value = $derived(days !== '' ? days : String(data?.auditRetentionDays ?? ''))
  const save = async () => {
    const n = Number(value)
    if (!Number.isFinite(n)) return
    try {
      await putJson<{ ok: true }>('/api/admin/settings', { auditRetentionDays: n })
    } catch (e) {
      // Leave the typed value in place so the failed edit is retryable.
      toastError('Save failed', e)
      return
    }
    days = ''
    autosave.flash('audit')
    await qc.invalidateQueries({ queryKey: ['admin-settings'] })
  }

  let floor = $state<string | null>(null)
  const floorVal = $derived(floor ?? String(data?.cronMinIntervalMinutes ?? 5))
  const saveFloor = async () => {
    const n = Number(floorVal)
    if (!Number.isFinite(n) || n < 0) return
    try {
      await putJson<{ ok: true }>('/api/admin/settings', { cronMinIntervalMinutes: n })
    } catch (e) {
      toastError('Save failed', e)
      return
    }
    floor = null
    autosave.flash('schedule')
    await qc.invalidateQueries({ queryKey: ['admin-settings'] })
  }

  // ── Agent toolsets: the org-wide floor ─────────────────────────────────────
  // The same grid grammar as the agent editor (a box is the toolset being
  // AVAILABLE; clearing one closes it), over the same logic in
  // components/fleet/toolsets.ts, so the two surfaces cannot disagree about
  // the sign. Here the stored list is the floor itself: what is closed for
  // every agent. Two kinds of row are locked and say why: the pair Talaria
  // replaces with its own tools, and names the api's environment pins.
  // Explicit Save, not autosave: this is a governance control that lands on
  // every agent at once — saving rewrites every agent's configuration (it
  // restarts nobody), and each running agent reads the floor on its next turn.
  const vocab = $derived(data?.toolsets)
  const envClosed = $derived(vocab?.env ?? [])
  const locked = $derived([...(vocab?.builtin ?? []), ...envClosed])
  // null = untouched, showing the stored floor. A list = the pending edit.
  let floorEdit = $state<string[] | null>(null)
  let floorSaving = $state(false)
  const toolsetFlash = useSavedFlash()
  const closedShown = $derived(floorEdit ?? data?.mandatoryDisabledToolsets ?? [])
  const floorRows = $derived(vocab ? toolsetRows(vocab.governed, locked, closedShown, envClosed) : [])
  const floorDirty = $derived(floorEdit !== null && !sameToolsets(floorEdit, data?.mandatoryDisabledToolsets ?? []))
  const setFloor = (name: string, on: boolean) => {
    // Only the builtin pair is stripped from what gets stored. An env-pinned
    // name stays in the row if it is there (its box is disabled, so this
    // cannot add or remove it), so lifting the env pin later leaves the
    // stored floor exactly as the admin last saved it.
    floorEdit = toggleToolset(closedShown, name, on, vocab?.builtin ?? [])
  }
  const saveToolsetFloor = async () => {
    if (!floorEdit) return
    floorSaving = true
    try {
      await putJson<{ ok: true }>('/api/admin/settings', { mandatoryDisabledToolsets: floorEdit })
    } catch (e) {
      // The pending boxes stay, so a refused name can be fixed rather than
      // re-ticked.
      toastError('Save failed', e)
      return
    } finally {
      floorSaving = false
    }
    floorEdit = null
    toolsetFlash.flash()
    // The agent editor locks its rows off the roster's floor, so it must see
    // this too.
    await Promise.all([qc.invalidateQueries({ queryKey: ['admin-settings'] }), qc.invalidateQueries({ queryKey: ['fleet-defs'] })])
  }
</script>

{#snippet unit(word: string, width = 'w-14')}
  <span class="{width} shrink-0 font-sans text-[13px] leading-5 text-muted">{word}</span>
{/snippet}

<!-- What is left of the old Limits section once LLM budgets moved to Models ›
     Access & limits: two instance-wide settings with nothing else in common,
     so the title names both. -->
<SettingsSection
  title="Schedules and audit"
  description="How often an agent's schedule may fire, and how long the audit log keeps its record."
>
  <SettingsGroup>
    <!-- An empty retention box reads as "0 = keep forever". Saving from there
         would silently change the org's audit policy, so a failed read must
         never reach the form — QueryState's error branch owns that. -->
    <QueryState query={query} errorTitle="Could not load your settings" errorVariant="compact">
      {#snippet skeleton()}
        {#each ['Fastest schedule', 'Audit log'] as label (label)}
          <SettingsRow {label}><Skeleton class="h-9 w-[164px]" /></SettingsRow>
        {/each}
      {/snippet}
      {#snippet children(data)}
        <SettingsRow
          label="Fastest schedule"
          hint="The shortest gap allowed between an agent's scheduled runs. 0 means no limit."
          saved={autosave.saved('schedule')}
        >
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="0"
              aria-label="Fastest schedule in minutes"
              value={floorVal}
              oninput={(e) => (floor = e.currentTarget.value)}
              onblur={() => floor !== null && Number(floor) !== data.cronMinIntervalMinutes && void saveFloor()}
              onkeydown={inlineEditKeys(() => (floor = null))}
              class="w-[100px]"
            />
            {@render unit('minutes')}
          </span>
        </SettingsRow>
        <SettingsRow label="Audit log" hint="How many days of history to keep. 0 keeps it forever." saved={autosave.saved('audit')}>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              aria-label="Audit log retention in days"
              {value}
              oninput={(e) => (days = e.currentTarget.value)}
              onblur={() => days !== '' && Number(days) !== data.auditRetentionDays && void save()}
              onkeydown={inlineEditKeys(() => (days = ''))}
              class="w-[100px]"
            />
            {@render unit('days')}
          </span>
        </SettingsRow>
      {/snippet}
    </QueryState>
  </SettingsGroup>
</SettingsSection>

<!-- FOR ONE RELEASE ONLY: LLM budgets were set here, as the Limits section,
     through v0.15.1, and an operator who looks for them here is told where
     they went and what they are set to. It ships in the first release after
     v0.15.1; remove it in the release after that one. -->
{#if data}
  <SettingsGroup>
    <NoticeRow status="idle">
      LLM budgets are now on <a href="/models/access" class="text-accent hover:underline">Models › Access & limits</a>.
      {budgetSummary(data.llmBudgets)}
    </NoticeRow>
  </SettingsGroup>
{/if}

{#if floorRows.length}
  <SettingsSection
    title="Agent tools"
    description="The tool groups any agent may use, and one turned off here is off for every agent."
    info="A group turned off here shows as locked in each agent's own editor. Talaria's own to-do and clarify tools replace two built-in ones, so those two stay off. Saving restarts nobody: each running agent picks up the change on its next turn."
  >
    <SettingsGroup>
      <div class="grid grid-cols-2 gap-x-6 gap-y-3 px-5 py-4 sm:grid-cols-3 md:grid-cols-4">
        {#each floorRows as r (r.name)}
          <Checkbox
            checked={r.on}
            disabled={r.forced || floorSaving}
            onChange={(on) => setFloor(r.name, on)}
            label={r.name}
            title={r.orgClosed
              ? `${r.name} is kept off by TALARIA_MANDATORY_DISABLED_TOOLSETS in the server environment`
              : r.forced
                ? `Talaria's own ${r.name} tool is the one a person sees, so the built-in one stays off for every agent`
                : r.on
                  ? `${r.name} is available to agents. Clear it to turn it off for all of them`
                  : `${r.name} is off for every agent`}
            class={r.on ? 'gap-2 font-mono text-fg' : 'gap-2 font-mono'}
          />
        {/each}
      </div>
      {#if envClosed.length}
        <NoticeRow status="idle">
          Kept off by the server environment: <span class="font-mono text-xs text-fg">{envClosed.join(', ')}</span>
        </NoticeRow>
      {/if}
      <SettingsSaveBar
        label="Save tools"
        reason="Saving changes what every agent can use from its next turn."
        dirty={floorDirty}
        saving={floorSaving}
        saved={toolsetFlash.saved}
        onSave={() => void saveToolsetFloor()}
        onDiscard={() => (floorEdit = null)}
      />
    </SettingsGroup>
  </SettingsSection>
{/if}
