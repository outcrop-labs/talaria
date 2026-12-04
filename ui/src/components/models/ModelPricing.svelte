<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import SettingsField from '@/components/settings/SettingsField.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsRowMenu from '@/components/settings/SettingsRowMenu.svelte'
  import Button from '@/components/ui/Button.svelte'
  import Chip from '@/components/ui/Chip.svelte'
  import Disclosure from '@/components/ui/Disclosure.svelte'
  import Input from '@/components/ui/Input.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import Toggle from '@/components/ui/Toggle.svelte'
  import type { ContextMenuEntry } from '@/components/ui/context-menu.svelte'
  import { confirm } from '@/components/ui/confirm.svelte'
  import { errorMessage } from '@/lib/fetch-json'
  import { relativeTime } from '@/lib/fleet'
  import { formatTokens } from '@/lib/format'
  import { slide } from '@/lib/motion'
  import { pushToast, toastError } from '@/lib/toast.svelte'
  import ModelName from './ModelName.svelte'
  import { useModelNames } from './model-names.svelte'
  import {
    PRICING_QUERY_KEYS,
    canRetry,
    clearPrice,
    includedBody,
    manualBody,
    pricedAsLabel,
    priceFormOf,
    pricingRows,
    publishedLabel,
    reasonMeta,
    repricedLine,
    retryLookup,
    setPrice,
    settingLabel,
    suggestionBody,
    suggestionLabel,
    tokensLine,
    useUnpriced,
    type AdminPrice,
    type ModelPricingRow,
    type PriceForm,
    type PricingSetting,
    type PublishedPrice,
  } from './pricing'

  // ADMIN ONLY — mounted inside a provider's dialog on Models › Language
  // models (and for a removed provider's usage); the api refuses anyone else.
  // One row per model: what its calls are priced by now, and the three fixes
  // for one nothing prices — a manual rate, "included in a plan" ($0,
  // labelled), or a retried lookup of the published price. Pricing is
  // read-time, so each fix re-prices the model's past calls at once, and the
  // line under the row says how many and at what. The precedence is the
  // api's (talaria-gateway usage.rs, the priced view); nothing here weighs it.
  let {
    endpoint,
    models,
    published = [],
    adminPrices = [],
    live,
    focus = null,
  }: {
    /** The ledger's endpoint text: the provider's name, or '' for usage
     *  booked with none. Every write is keyed by it. */
    endpoint: string
    /** The models the provider lists, in its order. */
    models: readonly string[]
    published?: readonly PublishedPrice[]
    adminPrices?: readonly AdminPrice[]
    /** A configured cloud provider, which a retried lookup can ask. A
     *  removed provider's usage, and a self-hosted one's cloud history, have
     *  none. */
    live: boolean
    /** A model whose row to bring into view: the `?model=` of a link. */
    focus?: string | null
  } = $props()

  const qc = useQueryClient()
  const modelName = useModelNames()
  const query = useUnpriced(true)
  const rows = $derived(pricingRows({ endpoint, models, published, adminPrices, overview: query.data }))
  const refresh = () => Promise.all(PRICING_QUERY_KEYS.map((queryKey) => qc.invalidateQueries({ queryKey: [...queryKey] })))
  const target = (model: string) => ({ endpoint, model })

  // What the last action on a row said — kept until the row is acted on again.
  let notes = $state<Record<string, string>>({})
  let busy = $state<string | null>(null)

  // ── The form: a manual rate, or "included" with a note ─────────────────
  // Inline under its row, one at a time: this list sits in a dialog already.
  // The cache placeholders say what applies when the field is left blank.
  const RATE_FIELDS = [
    ['input', 'Input', '2.00'],
    ['output', 'Output', '8.00'],
    ['cacheWrite', 'Cache write', 'input × 1.25'],
    ['cacheRead', 'Cache read', 'input × 0.1'],
  ] as const
  let editing = $state<{ model: string; mode: 'manual' | 'included' } | null>(null)
  let form = $state<PriceForm>(priceFormOf(null))
  let formError = $state<string | null>(null)

  const edit = (r: ModelPricingRow, mode: 'manual' | 'included') => {
    form = priceFormOf(r.setting?.mode === mode ? r.setting : null)
    formError = null
    editing = { model: r.model, mode }
  }

  const save = async () => {
    if (!editing) return
    const { model, mode } = editing
    let body: Record<string, unknown>
    if (mode === 'manual') {
      const built = manualBody(target(model), form)
      if (!built.ok) {
        formError = built.error
        return
      }
      body = built.body
    } else {
      body = includedBody(target(model), form.note)
    }
    busy = model
    formError = null
    try {
      const r = await setPrice(body)
      const line = repricedLine(r.repriced)
      notes[model] = line
      pushToast({ title: mode === 'manual' ? 'Price saved' : 'Marked included in a plan', body: line, tone: 'success' })
      editing = null
      await refresh()
    } catch (e) {
      formError = errorMessage(e)
    } finally {
      busy = null
    }
  }

  // The switch: included in a plan, or not. Switching on replaces a manual
  // rate (one setting per model), so it says so first; switching off removes
  // the setting, and the model goes back to whatever prices it otherwise.
  const setIncluded = async (r: ModelPricingRow, on: boolean) => {
    if (on && r.setting?.mode === 'manual') {
      const ok = await confirm({
        title: 'Replace the manual rate',
        message: `${r.model} has a manual rate (${settingLabel(r.setting)}). Marking it included in a plan replaces that rate with $0.`,
        confirmLabel: 'Mark included',
      })
      if (!ok) return
    }
    busy = r.model
    try {
      const res = on ? await setPrice(includedBody(target(r.model), r.setting?.note ?? '')) : await clearPrice(target(r.model))
      notes[r.model] = repricedLine(res.repriced)
      await refresh()
    } catch (e) {
      toastError('Could not change plan pricing', e)
    } finally {
      busy = null
    }
  }

  // Accept a suggestion: OpenRouter's rate for the same name, saved as the
  // admin's own manual price (so it is labelled manual, and replaceable).
  const acceptSuggestion = async (r: ModelPricingRow) => {
    const s = r.unpriced?.suggestion
    if (!s) return
    busy = r.model
    try {
      const res = await setPrice(suggestionBody(target(r.model), s))
      notes[r.model] = repricedLine(res.repriced)
      pushToast({ title: 'Suggested price saved', body: notes[r.model], tone: 'success' })
      await refresh()
    } catch (e) {
      toastError('Could not save the suggested price', e)
    } finally {
      busy = null
    }
  }

  const retry = async (r: ModelPricingRow) => {
    busy = r.model
    try {
      const res = await retryLookup(target(r.model))
      notes[r.model] = res.priced
        ? `Found a published price. ${repricedLine(res.repriced)}`
        : `Still no price: ${res.reason?.text ?? 'no reason recorded'}`
      await refresh()
    } catch (e) {
      toastError('Price lookup failed', e)
    } finally {
      busy = null
    }
  }

  const removeManual = async (r: ModelPricingRow) => {
    const ok = await confirm({
      title: 'Remove the manual rate',
      message: `Stop pricing ${r.model} by hand? Its past calls go back to a published price if there is one, and to unpriced if not.`,
      confirmLabel: 'Remove',
      danger: true,
    })
    if (!ok) return
    busy = r.model
    try {
      const res = await clearPrice(target(r.model))
      notes[r.model] = repricedLine(res.repriced)
      await refresh()
    } catch (e) {
      toastError('Could not remove the rate', e)
    } finally {
      busy = null
    }
  }

  // "Set price" is the row's one visible button where a price is missing or
  // only guessed; everything else waits in the kebab.
  const needsPrice = (r: ModelPricingRow) => r.state === 'unpriced' || r.state === 'fuzzy'
  const menu = (r: ModelPricingRow): ContextMenuEntry[] => {
    if (r.state === 'included') {
      return [
        { label: 'Change the note', onSelect: () => edit(r, 'included') },
        { label: 'Set a price instead', onSelect: () => edit(r, 'manual') },
      ]
    }
    return [
      ...(r.unpriced?.suggestion ? [{ label: 'Use the suggested rate', onSelect: () => void acceptSuggestion(r) }] : []),
      ...(needsPrice(r) ? [] : [{ label: r.setting?.mode === 'manual' ? 'Change the rate' : 'Set price', onSelect: () => edit(r, 'manual') }]),
      { label: 'Mark included, with a note', onSelect: () => edit(r, 'included') },
      ...(r.unpriced
        ? [
            {
              label: busy === r.model ? 'Looking up' : live && canRetry(r.unpriced) ? 'Retry lookup' : 'Retry lookup (no cloud provider to ask)',
              disabled: !live || !canRetry(r.unpriced) || busy !== null,
              onSelect: () => void retry(r),
            },
          ]
        : []),
      ...(r.setting?.mode === 'manual' ? [{ label: 'Remove the manual rate', danger: true, onSelect: () => void removeManual(r) }] : []),
    ]
  }

  const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1)
  const calls = (n: number) => `${n.toLocaleString('en-US')} call${n === 1 ? '' : 's'}`
  const rate = (n: number | null | undefined) => (n == null ? '—' : `$${n}`)

  // A link that names a model (`?model=`) brings its row into view, once,
  // as soon as the row exists, and marks it for a moment.
  let list = $state<HTMLElement | null>(null)
  let shown = $state<string | null>(null)
  let lit = $state<string | null>(null)
  $effect(() => {
    if (!focus || shown === focus || !list || !rows.some((r) => r.model === focus)) return
    const el = [...list.querySelectorAll<HTMLElement>('[data-model]')].find((x) => x.dataset.model === focus)
    if (!el) return
    shown = focus
    lit = focus
    el.scrollIntoView({ block: 'center', behavior: 'smooth' })
    // No cleanup: setting `shown` re-runs this effect, and a cleanup would
    // cancel the timer that clears the mark.
    setTimeout(() => (lit = null), 1600)
  })
</script>

{#snippet modelLabel(id: string)}
  <ModelName {id} name={modelName(id)} />
{/snippet}

<!-- What an admin's setting prices in the window, once the overview says. -->
{#snippet settingUse(s: PricingSetting)}
  {#if s.rowsPriced !== undefined}
    <p class="tabular-nums">
      {#if s.shadowed}
        The provider's own charge or a published price covers these calls now, so this setting prices none of them.
      {:else if s.rowsPriced > 0}
        Prices {calls(s.rowsPriced)} ({formatTokens(s.tokensPriced ?? 0)} tokens) in the last 30 days.
      {/if}
      {#if s.setBy}Set by {s.setBy}{s.updatedAt ? `, ${relativeTime(s.updatedAt)}` : ''}.{/if}
    </p>
  {/if}
{/snippet}

<div class="space-y-3">
  {#if query.isError && query.data === undefined}
    <!-- The rows still show from the registry; what the last 30 days left
         unpriced is the part that did not load. -->
    <QueryError variant="compact" title="Could not load unpriced usage" error={query.error} onRetry={() => void query.refetch()} />
  {/if}
  {#if rows.length === 0 && query.data === undefined && !query.isError}
    <!-- With no listed models every row comes from the overview (a removed
         provider's dialog), and "nothing to price" before it answers would be
         a claim made from a read that has not landed. -->
    <SettingsGroup><div class="px-5 py-4"><SkeletonRows rows={2} /></div></SettingsGroup>
  {:else if rows.length === 0}
    <p class="font-sans text-[13px] leading-5 text-muted">No models to price yet.</p>
  {:else}
    <div bind:this={list}>
      <SettingsGroup data-testid="model-pricing">
        {#each rows as r (r.model)}
          {@const reason = r.unpriced ? reasonMeta(r.unpriced.reason.code) : null}
          <div data-model={r.model} data-state={r.state} class={['transition-colors duration-300', lit === r.model && 'bg-hover']}>
            <SettingsRow>
              {#snippet label()}{@render modelLabel(r.model)}{/snippet}
              {#snippet meta()}
                {#if r.state === 'included'}<Chip tone="accent">Included</Chip>
                {:else if r.state === 'unpriced' && reason}<Chip tone={reason.tone}>{sentence(reason.label)}</Chip>
                {:else if r.state === 'published'}<Chip>Published</Chip>
                {:else if r.state === 'manual'}<Chip>Manual</Chip>
                {:else if r.state === 'fuzzy'}<Chip tone="warn">Close match</Chip>{/if}
                <!-- Only on a provider that has a list: under a removed one, every row is off it. -->
                {#if live && !r.listed}<Chip title="Booked or priced under this provider, which no longer lists the model">Not listed</Chip>{/if}
              {/snippet}
              {#snippet hint()}
                {#if r.state === 'included' && r.setting}
                  <p>{settingLabel(r.setting)}{#if r.setting.note} · {r.setting.note}{/if}</p>
                {:else if r.state === 'unpriced' && r.unpriced}
                  <p>
                    {r.unpriced.reason.text}{#if r.unpriced.reason.checkedAt}, checked {relativeTime(r.unpriced.reason.checkedAt)}{/if}
                  </p>
                  <p class="tabular-nums">
                    {formatTokens(r.unpriced.tokens)} tokens ({tokensLine(r.unpriced)}) in {calls(r.unpriced.generations)}, last 30 days
                  </p>
                  {#if r.unpriced.suggestion}
                    <p>
                      Suggested: the rate of <span class="font-mono text-xs">{r.unpriced.suggestion.matchedId}</span>, {suggestionLabel(r.unpriced.suggestion)}
                    </p>
                  {/if}
                {:else if r.state === 'published' && r.published}
                  <p class="tabular-nums">
                    {publishedLabel(r.published)} · {r.published.source}{#if r.publishedCount > 1}, and {r.publishedCount - 1} more by endpoint{/if}
                  </p>
                  {#if r.setting?.mode === 'manual'}
                    <p>Your manual rate ({settingLabel(r.setting)}) is not used: a published price wins over it.</p>
                  {/if}
                {:else if r.state === 'manual' && r.setting}
                  <p class="tabular-nums">{settingLabel(r.setting)}{#if r.setting.note} · {r.setting.note}{/if}</p>
                  {#if r.closeMatch}<p>Used instead of the close match, <span class="font-mono text-xs">{r.closeMatch}</span>.</p>{/if}
                {:else if r.state === 'fuzzy'}
                  <!-- From the window's fuzzy row when there are calls, else from
                       the published rate alone: either names what it matched. -->
                  <p class="tabular-nums">
                    {r.closeMatch ? sentence(pricedAsLabel(r.closeMatch)) : 'Priced by a close match'}{#if r.published} · {publishedLabel(r.published)}{/if}
                  </p>
                  {#if r.fuzzy}
                    <p class="tabular-nums">{formatTokens(r.fuzzy.tokens)} tokens in {calls(r.fuzzy.generations)}, last 30 days</p>
                  {/if}
                {:else}
                  <p>No published price. A call is priced by the provider's own charge when it sends one.</p>
                {/if}
                {#if (r.state === 'included' || r.state === 'manual') && r.setting}{@render settingUse(r.setting)}{/if}
                {#if notes[r.model]}
                  <p transition:slide={{ duration: 150 }} class="text-fg">{notes[r.model]}</p>
                {/if}
              {/snippet}
              {#if needsPrice(r) && editing?.model !== r.model}
                <Button size="sm" variant="outline" disabled={busy !== null} onclick={() => edit(r, 'manual')}>Set price</Button>
              {/if}
              <Toggle
                checked={r.state === 'included'}
                disabled={busy !== null}
                title={`${r.model} is included in a plan`}
                onChange={(on) => void setIncluded(r, on)}
              />
              <SettingsRowMenu label={`More ways to price ${r.model}`} items={() => menu(r)} />
            </SettingsRow>
            {#if editing && editing.model === r.model}
              {@const mode = editing.mode}
              <div transition:slide={{ duration: 150 }} class="space-y-4 border-t border-line-subtle px-5 py-4" data-testid="price-form">
                {#if mode === 'manual'}
                  <p class="font-sans text-[13px] leading-5 text-muted">
                    Dollars per 1M tokens. A published price or the provider's own charge takes over when one arrives.
                    {#if r.setting?.mode === 'included'}This replaces Included in a plan.{/if}
                  </p>
                  <div class="grid grid-cols-2 gap-x-3 gap-y-4 sm:grid-cols-4">
                    {#each RATE_FIELDS as [field, label, placeholder] (field)}
                      <SettingsField {label} for={`pricing-${field}`}>
                        <Input id={`pricing-${field}`} size="sm" inputmode="decimal" bind:value={form[field]} {placeholder} class="tabular-nums" />
                      </SettingsField>
                    {/each}
                  </div>
                {:else}
                  <p class="font-sans text-[13px] leading-5 text-muted">
                    Calls to this model are priced at $0 and labeled as included, for a flat-rate plan or a free tier. The provider's own
                    charge still wins when it sends one.{#if r.setting?.mode === 'manual'} This replaces the manual rate.{/if}
                  </p>
                {/if}
                <SettingsField label="Note" for="pricing-note">
                  <Input
                    id="pricing-note"
                    size="sm"
                    bind:value={form.note}
                    placeholder={mode === 'included' ? 'Z.ai Coding Plan' : 'From the provider’s pricing page'}
                    maxlength={200}
                  />
                </SettingsField>
                {#if formError}
                  <div class="font-sans text-[13px] leading-5 text-danger" role="alert" data-testid="price-form-error">{formError}</div>
                {/if}
                <div class="flex justify-end gap-2">
                  <Button variant="ghost" size="sm" onclick={() => (editing = null)}>Cancel</Button>
                  <Button size="sm" onclick={() => void save()} disabled={busy !== null}>
                    {busy === r.model ? 'Saving' : mode === 'included' ? 'Mark included' : 'Save price'}
                  </Button>
                </div>
              </div>
            {/if}
          </div>
        {/each}
      </SettingsGroup>
    </div>
  {/if}

  {#if published.length > 0}
    <!-- Every published rate, variants included: the row above names the
         model-level one, and OpenRouter publishes one per serving endpoint. -->
    <Disclosure variant="card" title={`Every published price (${published.length})`}>
      <div class="-mx-5 -my-4 overflow-x-auto">
        <table class="w-full border-collapse text-left">
          <thead>
            <tr class="border-b border-line font-sans text-xs leading-4 text-muted">
              <th class="px-5 py-2 font-medium">Model</th>
              <th class="px-3 py-2 text-right font-medium">Input</th>
              <th class="px-3 py-2 text-right font-medium">Output</th>
              <th class="px-3 py-2 text-right font-medium">Cache read</th>
              <th class="py-2 pl-3 pr-5 font-medium">Source</th>
            </tr>
          </thead>
          <tbody>
            {#each published as row (`${row.model}:${row.variant}`)}
              <tr class="h-10 border-b border-line-subtle last:border-0">
                <td class="px-5 font-sans text-[13px] text-fg" title={row.model}>
                  {#if modelName(row.model)}{modelName(row.model)}{:else}<span class="font-mono text-xs">{row.model}</span>{/if}{row.variant ? ` · ${row.variant}` : ''}
                </td>
                <td class="px-3 text-right font-sans text-[13px] tabular-nums text-fg">{rate(row.in)}</td>
                <td class="px-3 text-right font-sans text-[13px] tabular-nums text-fg">{rate(row.out)}</td>
                <td class="px-3 text-right font-sans text-[13px] tabular-nums text-muted">{rate(row.cacheRead)}</td>
                <td class="whitespace-nowrap pl-3 pr-5 font-sans text-[13px] text-muted" title={`Fetched ${row.fetchedAt}`}>{row.source}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </Disclosure>
  {/if}
</div>
