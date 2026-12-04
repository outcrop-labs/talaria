<script lang="ts">
  import NoticeRow from '@/components/admin/NoticeRow.svelte'
  import Disclosure from '@/components/ui/Disclosure.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import { cn } from '@/lib/cn'
  import { latencyWords, refusalSentence, testRows, type Probe, type TestResult } from './decision'

  // ONE TEST, AS THE SERVER KEPT IT. The Test is the server's: it is started
  // with a POST and kept under the GET's `probes`, so a reload mid-Test shows
  // "Testing…" and then this, and a Test cut off by a restart reads
  // Interrupted. A refusal is the host's own words, word for word.
  let {
    probe,
    hostLabel,
    class: className,
  }: {
    /** The kept entry (with its state), or a result the POST just answered. */
    probe: Probe | (TestResult & { state?: undefined }) | undefined
    hostLabel: string
    class?: string
  } = $props()

  const rows = $derived(testRows(probe))
  const phase = $derived(probe?.state ?? 'done')
  const text = 'font-sans text-[13px] leading-5'
  const answerWords = (a: unknown) => (typeof a === 'number' ? a.toFixed(2) : String(a))
</script>

{#if probe}
  <div class={cn('space-y-2', className)} aria-live="polite">
    {#if phase === 'running'}
      <p class={cn(text, 'flex items-center gap-2 text-muted')}><StatusDot status="idle" pulse />Testing…</p>
    {:else if phase === 'interrupted'}
      <NoticeRow status="warn" class="px-0 py-1">Interrupted: the api restarted, or the Test ran past its time. Test again.</NoticeRow>
    {:else}
      {#if probe.refusal && !probe.ok}
        <NoticeRow status="danger" class="px-0 py-1">{refusalSentence(hostLabel, probe.refusal)}</NoticeRow>
      {/if}
      {#if rows.length > 0}
        <ul class="space-y-1">
          {#each rows as r (r.primitive)}
            <li class={cn(text, 'flex flex-wrap items-baseline gap-x-2')}>
              <span class="w-20 shrink-0 text-muted">{r.label}</span>
              {#if r.outcome.answered}
                <StatusDot status={r.outcome.calibrated ? 'ok' : 'warn'} class="translate-y-[-1px]" />
                <span class="text-fg">
                  Answered <span class="font-mono text-xs">{answerWords(r.outcome.answer)}</span>{r.outcome.calibrated
                    ? `, ${Math.round((r.outcome.certainty ?? 0) * 100)}% certain`
                    : ', with no confidence'}
                </span>
                {#if latencyWords(r.outcome)}<span class="tabular-nums text-muted">{latencyWords(r.outcome)}</span>{/if}
                {#if r.outcome.model}<span class="font-mono text-xs text-muted">{r.outcome.model}</span>{/if}
              {:else}
                <StatusDot status="danger" class="translate-y-[-1px]" />
                <span class="min-w-0 text-fg">{refusalSentence(hostLabel, r.outcome)}</span>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
      {#if probe.ok && rows.some((r) => r.outcome.answered && !r.outcome.calibrated)}
        <p class={cn(text, 'text-muted')}>An answer with no confidence never acts: every site that needs one keeps its own path.</p>
      {/if}
      {#if probe.latencyMs !== undefined && probe.ok}
        <p class={cn(text, 'text-muted')}>
          Answered in <span class="tabular-nums">{probe.latencyMs}</span> ms{#if probe.model}{' by '}<span class="font-mono text-xs">{probe.model}</span>{/if}.
        </p>
      {/if}
      <Disclosure title="Raw reply">
        <pre class="overflow-x-auto whitespace-pre-wrap break-all font-mono text-xs text-muted">{JSON.stringify(
            { ok: probe.ok, model: probe.model, latencyMs: probe.latencyMs, outcomes: probe.outcomes, refusal: probe.refusal },
            null,
            2,
          )}</pre>
      </Disclosure>
    {/if}
  </div>
{/if}
