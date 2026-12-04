<script lang="ts">
  import Chip from '@/components/ui/Chip.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import {
    UNPRICED_ANCHOR,
    canFix,
    endpointLabel,
    reasonMeta,
    suggestionLabel,
    tokensLine,
    unpricedSource,
    useUnpriced,
    type UnpricedModel,
  } from '@/components/models/pricing'
  import { endpointHref } from '@/components/models/provider-link'
  import { relativeTime } from '@/lib/fleet'
  import { formatTokens } from '@/lib/format'

  // ADMIN ONLY — the caller mounts this for admins; the api refuses anyone
  // else. Every cloud model whose last-30-days usage has no price, and why.
  // The fixes — a manual rate, "included in a plan", a retried lookup — are
  // made on the provider, in its dialog on Models › Language models, beside
  // the rest of its models' pricing. Each row opens that dialog at the model
  // (`/models?endpoint=<name>&model=<id>`): the provider of that name, or,
  // for history under a provider that is gone, Removed providers there.
  //
  // A DECISION HOST'S ROW OPENS NOTHING. Only the charge on the host's own
  // reply prices its calls, so no page can fix it: the row names the host,
  // says why in the api's words, and offers no link that would send an admin
  // somewhere with nothing to do.
  const query = useUnpriced(true)
  const data = $derived(query.data)
  const unpriced = $derived(data?.unpriced ?? [])
  const key = (m: UnpricedModel) => `${m.endpoint}\u0000${m.model}`

  // OLD LINKS LAND HERE (/observability/cost#unpriced): the alert and the docs
  // sent admins to this anchor until pricing moved to Models, and those links
  // stay in alert history. Bring the list into view once it has loaded, and
  // when there is nothing on it, say where pricing is set now.
  let anchor = $state<HTMLElement | null>(null)
  let scrolled = false
  const linked = typeof location !== 'undefined' && location.hash === `#${UNPRICED_ANCHOR}`
  $effect(() => {
    if (scrolled || !anchor || data === undefined || !linked) return
    scrolled = true
    anchor.scrollIntoView({ block: 'start', behavior: 'smooth' })
  })

  const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1)
</script>

<!-- `empty:hidden`: with nothing to show this section is an empty element,
     and it must not take a gap in the tab's column. -->
<section bind:this={anchor} id={UNPRICED_ANCHOR} class="scroll-mt-4 empty:hidden" data-testid="unpriced-panel">
  {#if query.isError && data === undefined}
    <QueryError title="Could not load unpriced models" error={query.error} onRetry={() => void query.refetch()} />
  {:else if data === undefined}
    <SettingsGroup><div class="px-5 py-4"><SkeletonRows /></div></SettingsGroup>
  {:else if unpriced.length > 0}
    <SettingsSection
      title="Unpriced models"
      description="Cloud models used in the last 30 days that have no price, so their spend is missing. Each one is priced on its provider, except a decision host's."
      info="Cloud usage with no provider-reported charge, no published price and no pricing of yours. Open a row to price it on its provider, on Models › Language models: set a price, mark it included in a plan (priced at $0 and labeled), or retry the lookup. Each fix re-prices that model's past calls."
    >
      <SettingsGroup>
        {#each unpriced as m (key(m))}
          {@const reason = reasonMeta(m.reason.code)}
          <div data-testid="unpriced-row">
            <SettingsRow
              openHref={canFix(m) ? endpointHref(m.endpoint, m.model) : undefined}
              openLabel={canFix(m) ? `Price ${m.model} on ${endpointLabel(m.endpoint)}` : undefined}
            >
              {#snippet label()}
                {#if m.model}<span class="font-mono text-xs font-normal" title={m.model}>{m.model}</span>{:else}No model id{/if}
              {/snippet}
              {#snippet meta()}
                <span class="shrink-0 font-mono text-xs text-muted">{unpricedSource(m)}</span>
                <Chip tone={reason.tone}>{sentence(reason.label)}</Chip>
              {/snippet}
              {#snippet hint()}
                <p>
                  {m.reason.text}{#if m.reason.checkedAt}, checked {relativeTime(m.reason.checkedAt)}{/if}
                </p>
                <p class="tabular-nums">{formatTokens(m.tokens)} tokens ({tokensLine(m)}) in {m.generations.toLocaleString('en-US')} {m.generations === 1 ? 'call' : 'calls'}</p>
                {#if m.suggestion}
                  <p>
                    Suggested: the rate of <span class="font-mono text-xs">{m.suggestion.matchedId}</span>, {suggestionLabel(m.suggestion)}
                  </p>
                {/if}
                {#if m.model === ''}
                  <p>A call booked without a model id cannot be priced. These rows leave the 30-day window on their own.</p>
                {/if}
              {/snippet}
            </SettingsRow>
          </div>
        {/each}
      </SettingsGroup>
    </SettingsSection>
  {:else if linked}
    <!-- Only for someone who followed an old link here: everyone else has
         nothing to read about an empty list. -->
    <p class="font-sans text-[13px] leading-5 text-muted">
      Every cloud model used in the last 30 days has a price. Prices are set on each provider, on
      <a href="/models" class="text-accent underline-offset-2 hover:underline">Models › Language models</a>.
    </p>
  {/if}
</section>
