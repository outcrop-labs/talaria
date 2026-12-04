<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import NoticeRow from '@/components/admin/NoticeRow.svelte'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Button from '@/components/ui/Button.svelte'
  import Input from '@/components/ui/Input.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import type { LlmEndpoint } from '@/lib/fleet-defs'
  import { slide } from '@/lib/motion'
  import { toastError } from '@/lib/toast.svelte'
  import DecisionCapabilities from './DecisionCapabilities.svelte'
  import DecisionModelPicker from './DecisionModelPicker.svelte'
  import DecisionTestResult from './DecisionTestResult.svelte'
  import { refreshDecide, setPick, testHost } from './decision-queries'
  import {
    egressNotice,
    hostSheet,
    pickEndpoint,
    pickState,
    presetOf,
    probeKey,
    shownProbe,
    type CachedCatalog,
    type CatalogReply,
    type DecideData,
    type Pick,
  } from './decision'

  // THE PICK: which one model answers Talaria's typed questions, what it can
  // answer, how long it may take, and where its text goes. Off by default and
  // nothing recommended. Picking autosaves; Test is the server's, kept and
  // shown here so a reload mid-Test reads "Testing…" and then the result.
  let {
    data,
    catalogs,
    endpoints,
  }: {
    data: DecideData
    catalogs: Record<string, CachedCatalog | CatalogReply | undefined>
    endpoints: LlmEndpoint[]
  } = $props()

  const qc = useQueryClient()
  const autosave = useAutosave()
  const pick = $derived(data.use)
  const host = $derived(pick ? data.hosts.find((h) => h.id === pick.host) : undefined)
  const preset = $derived(host ? presetOf(data.presets, host.preset) : undefined)
  const sheet = $derived(host ? hostSheet(host, preset, data.presets) : null)
  const endpoint = $derived(pickEndpoint(pick, endpoints))
  // THE SERVER'S RESULT, AND ONLY IT. A Test this page started reads
  // Testing… until the GET after it lands (keyed by the pick it tested, so a
  // pick changed meanwhile shows its own), then the kept entry — polled while
  // it runs, so a reload mid-Test reads the same. A host edit that makes the
  // server forget its Tests leaves nothing behind here to show.
  let pending = $state<Record<string, boolean>>({})
  const probe = $derived(shownProbe(data.probes, pick, pending))
  // Running here or on the server (a reload mid-Test): one Test at a time.
  const testing = $derived(probe?.state === 'running')
  const now = $derived(pickState(data.useStatus, probe))
  const egress = $derived(egressNotice(host, preset, endpoint ? { name: endpoint.name, class: endpoint.class } : null))

  const choose = async (next: Pick | null) => {
    try {
      await setPick({ use: next })
    } catch (e) {
      toastError('Could not set the decision model', e)
      return
    }
    await refreshDecide(qc)
    autosave.flash('pick')
  }
  const setTimeoutMs = async (raw: string) => {
    const v = raw.trim()
    const next = v === '' ? null : Number(v)
    if (next === data.timeoutMs || (next !== null && !Number.isFinite(next))) return
    try {
      await setPick({ timeoutMs: next })
    } catch (e) {
      toastError('Could not set the time budget', e)
      return
    }
    await refreshDecide(qc)
    autosave.flash('timeout')
  }
  const test = async () => {
    if (!pick) return
    const tested = pick
    const k = probeKey(tested)
    pending = { ...pending, [k]: true }
    const started = setTimeout(() => void qc.invalidateQueries({ queryKey: ['decide'] }), 400)
    try {
      await testHost(tested.host, tested.model, tested.endpoint)
    } catch (e) {
      toastError('Could not start the Test', e)
    } finally {
      clearTimeout(started)
      await refreshDecide(qc)
      pending = { ...pending, [k]: false }
    }
  }
</script>

<SettingsSection
  title="Decision model"
  description="The model that answers Talaria's own yes-or-no, pick-one and how-much questions. Off until you pick one."
  info="A decision model answers a typed question with a probability, instead of writing prose that code has to read back. Pick one from any host below: a hosted decision API, a classifier on your own hardware, a model you already added on Language models, or an endpoint of your own. Talaria ships no default and recommends no model. A pick applies at once; sites use it only where they are switched on under Where it decides."
>
  {#snippet action()}
    {#if pick}
      <Button size="sm" variant="outline" onclick={() => void test()} disabled={testing || data.useStatus.state !== 'ready'}>
        {testing ? 'Testing…' : 'Test'}
      </Button>
    {/if}
  {/snippet}
  <SettingsGroup>
    <SettingsRow label="Decision model" saved={autosave.saved('pick')}>
      {#snippet status()}<StatusDot status={now.status} title={now.note} />{now.word}{/snippet}
      <DecisionModelPicker
        presets={data.presets}
        hosts={data.hosts}
        {catalogs}
        probes={data.probes}
        value={pick}
        onChange={(next) => void choose(next)}
        class="w-[320px] max-w-full"
      />
    </SettingsRow>
    {#if now.note && data.useStatus.state !== 'ready'}
      <div transition:slide={{ duration: 150 }}><NoticeRow status="warn">{now.note}</NoticeRow></div>
    {/if}
    {#if pick && sheet}
      <SettingsRow label="What it answers" hint={host ? `On ${host.label}` : undefined}>
        <DecisionCapabilities {sheet} {probe} />
      </SettingsRow>
    {/if}
    <SettingsRow
      label="Time budget"
      hint={`Past this, a site runs its own path instead of waiting. Empty: ${data.defaultTimeoutMs.toLocaleString()} ms.`}
      saved={autosave.saved('timeout')}
    >
      <Input
        size="sm"
        type="number"
        min="250"
        max="60000"
        aria-label="Time budget in milliseconds"
        value={data.timeoutMs === null ? '' : String(data.timeoutMs)}
        placeholder={String(data.defaultTimeoutMs)}
        onblur={(e) => void setTimeoutMs(e.currentTarget.value)}
        class="w-28 tabular-nums"
      />
      <span class="font-sans text-[13px] leading-5 text-muted">ms</span>
    </SettingsRow>
    {#if egress}
      <NoticeRow status="warn">{egress}</NoticeRow>
    {/if}
    {#if probe && pick}
      <div transition:slide={{ duration: 150 }} class="px-5 py-3.5">
        <DecisionTestResult {probe} hostLabel={host?.label ?? pick.host} />
      </div>
    {/if}
  </SettingsGroup>
</SettingsSection>
