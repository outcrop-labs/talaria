<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Input from '@/components/ui/Input.svelte'
  import QueryState from '@/components/ui/QueryState.svelte'
  import Skeleton from '@/components/ui/Skeleton.svelte'
  import { inlineEditKeys } from '@/components/ui/control'
  import { putJson } from '@/lib/fetch-json'
  import { toastError } from '@/lib/toast.svelte'
  import { useAdminSettings } from './admin'

  // LLM budgets: the rolling-window ceilings the gateway checks before every
  // model call, for the whole organization and for each agent or key. They
  // were the Limits section of Data & security › Security through v0.15.1;
  // the read, the write and what is stored did not change in the move.
  //
  // Blank = unlimited for every cap, and unlimited is the default an upgraded
  // deployment keeps. Edits are string state over the loaded numbers (null =
  // "not touched yet"), the AdminOrgPanel pattern.
  const qc = useQueryClient()
  const query = useAdminSettings()
  const autosave = useAutosave()
  let win = $state<string | null>(null)
  let orgTokens = $state<string | null>(null)
  let orgUsd = $state<string | null>(null)
  let perTokens = $state<string | null>(null)
  let perUsd = $state<string | null>(null)
  const b = $derived(query.data?.llmBudgets)
  const capVal = (v: string | null, loaded: number | null | undefined) =>
    v ?? (typeof loaded === 'number' && loaded > 0 ? String(loaded) : '')
  const winVal = $derived(win ?? String(b?.windowHours ?? 24))
  const orgTokensVal = $derived(capVal(orgTokens, b?.org?.tokens))
  const orgUsdVal = $derived(capVal(orgUsd, b?.org?.usd))
  const perTokensVal = $derived(capVal(perTokens, b?.perAgent?.tokens))
  const perUsdVal = $derived(capVal(perUsd, b?.perAgent?.usd))
  const caps = (tokens: string, usd: string) => ({
    tokens: tokens.trim() === '' ? null : Number(tokens),
    usd: usd.trim() === '' ? null : Number(usd),
  })
  const numeric = (...vals: Array<string | null>) => vals.every((v) => v === null || v.trim() === '' || Number.isFinite(Number(v)))
  const budgetsValid = $derived(numeric(orgTokens, orgUsd, perTokens, perUsd) && Number.isFinite(Number(winVal)) && Number(winVal) >= 1)
  const budgetsDirty = $derived(
    !!b &&
      (orgTokensVal !== capVal(null, b.org?.tokens) ||
        orgUsdVal !== capVal(null, b.org?.usd) ||
        perTokensVal !== capVal(null, b.perAgent?.tokens) ||
        perUsdVal !== capVal(null, b.perAgent?.usd) ||
        Number(winVal) !== b.windowHours),
  )
  // The three rows go out in one write. The row that was left says it saved.
  type BudgetRow = 'window' | 'org' | 'each'
  const commitBudgets = async (row: BudgetRow) => {
    if (!budgetsValid || !budgetsDirty) return
    await saveBudgets(row)
  }
  const saveBudgets = async (row: BudgetRow) => {
    try {
      await putJson<{ ok: true }>('/api/admin/settings', {
        // The panel edits the two shared scopes; per-caller overrides live in
        // the API and must ride along untouched or this save would erase them.
        llmBudgets: {
          windowHours: Number(winVal),
          org: caps(orgTokensVal, orgUsdVal),
          perAgent: caps(perTokensVal, perUsdVal),
          agents: b?.agents ?? {},
        },
      })
    } catch (e) {
      toastError('Save failed', e)
      return
    }
    win = orgTokens = orgUsd = perTokens = perUsd = null
    autosave.flash(row)
    await qc.invalidateQueries({ queryKey: ['admin-settings'] })
  }
</script>

{#snippet unit(word: string, width = 'w-14')}
  <span class="{width} shrink-0 font-sans text-[13px] leading-5 text-muted">{word}</span>
{/snippet}

<!-- "LLM budgets" is the gateway's own word: its 429 says a caller "has
     reached its LLM budget" and names this tab (talaria-gateway budget.rs,
     BUDGETS_AT). -->
<!-- Decision calls are metered, not capped (the owner's call): the gateway's
     budget read leaves them out (talaria-gateway usage.rs, spend_since), and
     the description says so in one line. -->
<SettingsSection
  title="LLM budgets"
  description="Ceilings that apply to every agent, API key and built-in feature. Decision calls are recorded under Observability › Cost as Decisions and are not counted against these budgets."
  info="A call is refused once the spend recorded in the window reaches a limit, and it resumes as older spend ages out. A dollar limit ignores models with no price set, which Language models flags on each provider. A token limit counts every token those calls use."
>
  <SettingsGroup>
    <!-- A failed read must never reach the form: blank boxes read as "no
         limit", and saving from there would lift every ceiling. QueryState's
         error branch owns that. -->
    <QueryState {query} errorTitle="Could not load your LLM budgets" errorVariant="compact">
      {#snippet skeleton()}
        {#each ['Spending window', 'Whole organization', 'Each agent or key'] as label (label)}
          <SettingsRow {label}><Skeleton class="h-9 w-[164px]" /></SettingsRow>
        {/each}
      {/snippet}
      {#snippet children()}
        <SettingsRow label="Spending window" hint="How many hours of spend each limit counts." saved={autosave.saved('window')}>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="1"
              aria-label="Spending window in hours"
              value={winVal}
              oninput={(e) => (win = e.currentTarget.value)}
              onblur={() => void commitBudgets('window')}
              onkeydown={inlineEditKeys(() => (win = null))}
              class="w-[100px]"
            />
            {@render unit('hours')}
          </span>
        </SettingsRow>
        <SettingsRow label="Whole organization" hint="In tokens, in dollars, or both, and empty means no limit." saved={autosave.saved('org')}>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="0"
              aria-label="Organization token limit"
              placeholder="No limit"
              value={orgTokensVal}
              oninput={(e) => (orgTokens = e.currentTarget.value)}
              onblur={() => void commitBudgets('org')}
              onkeydown={inlineEditKeys(() => (orgTokens = null))}
              class="w-[136px]"
            />
            {@render unit('tokens', 'w-12')}
          </span>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="0"
              aria-label="Organization dollar limit"
              placeholder="No limit"
              value={orgUsdVal}
              oninput={(e) => (orgUsd = e.currentTarget.value)}
              onblur={() => void commitBudgets('org')}
              onkeydown={inlineEditKeys(() => (orgUsd = null))}
              class="w-[100px]"
            />
            {@render unit('dollars')}
          </span>
        </SettingsRow>
        <SettingsRow label="Each agent or key" hint="The same limits, counted for one agent or API key at a time." saved={autosave.saved('each')}>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="0"
              aria-label="Token limit for each agent or key"
              placeholder="No limit"
              value={perTokensVal}
              oninput={(e) => (perTokens = e.currentTarget.value)}
              onblur={() => void commitBudgets('each')}
              onkeydown={inlineEditKeys(() => (perTokens = null))}
              class="w-[136px]"
            />
            {@render unit('tokens', 'w-12')}
          </span>
          <span class="flex items-center gap-2">
            <Input
              size="sm"
              type="number"
              min="0"
              aria-label="Dollar limit for each agent or key"
              placeholder="No limit"
              value={perUsdVal}
              oninput={(e) => (perUsd = e.currentTarget.value)}
              onblur={() => void commitBudgets('each')}
              onkeydown={inlineEditKeys(() => (perUsd = null))}
              class="w-[100px]"
            />
            {@render unit('dollars')}
          </span>
        </SettingsRow>
      {/snippet}
    </QueryState>
  </SettingsGroup>
</SettingsSection>
