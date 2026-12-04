<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import FactsList from '@/components/admin/FactsList.svelte'
  import NoticeRow from '@/components/admin/NoticeRow.svelte'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import SettingsField from '@/components/settings/SettingsField.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import Button from '@/components/ui/Button.svelte'
  import Chip from '@/components/ui/Chip.svelte'
  import DangerLink from '@/components/ui/DangerLink.svelte'
  import Input from '@/components/ui/Input.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import Select from '@/components/ui/Select.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import Toggle from '@/components/ui/Toggle.svelte'
  import { confirm } from '@/components/ui/confirm.svelte'
  import ModelName from '@/components/models/ModelName.svelte'
  import SealedKeyField from '@/components/models/SealedKeyField.svelte'
  import { useModelNames } from '@/components/models/model-names.svelte'
  import { errorMessage, getJson } from '@/lib/fetch-json'
  import type { LlmEndpoint } from '@/lib/fleet-defs'
  import { toastError } from '@/lib/toast.svelte'
  import DecisionCapabilities from './DecisionCapabilities.svelte'
  import DecisionTestResult from './DecisionTestResult.svelte'
  import {
    hostModelsKey,
    patchHost,
    refreshDecide,
    removeHost,
    setPick,
    testHost,
    useDecideHostModels,
    useLenders,
    type HostPatch,
  } from './decision-queries'
  import {
    encodePick,
    hostFacts,
    hostSheet,
    hostWire,
    lenderUrl,
    presetOf,
    probeKey,
    resolvedPick,
    rowPick,
    samePick,
    servesOne,
    shownProbe,
    teiLine,
    wireLabel,
    type CatalogModel,
    type CatalogReply,
    type DecideData,
    type DecideHost,
    type Pick,
    type Probe,
  } from './decision'

  // ONE HOST, shaped like a provider's dialog on Language models and saved as
  // it goes: what the host is (the facts its preset declares), its key (its
  // own, sealed here, or borrowed from a provider on Language models), and
  // its models, read from its own catalog — each with Use, which makes it
  // the decision model, and Test, which the server runs and keeps. A host
  // serves more than its catalog says, so any id can be used or tested.
  let {
    host,
    data,
    endpoints,
    focusKey = false,
    onClose,
  }: {
    host: DecideHost
    data: DecideData
    /** Language models' endpoints, to read a pick saved before hosts. */
    endpoints: LlmEndpoint[]
    /** Open with the cursor in the key field ("Add key" on the card). */
    focusKey?: boolean
    onClose: () => void
  } = $props()

  const qc = useQueryClient()
  const autosave = useAutosave()
  const modelName = useModelNames()
  const preset = $derived(presetOf(data.presets, host.preset))
  const sheet = $derived(hostSheet(host, preset, data.presets))
  const wire = $derived(hostWire(host, preset))
  const facts = $derived(hostFacts(host, preset, sheet))
  const modelsQuery = useDecideHostModels(() => host.id)
  const catalog = $derived(modelsQuery.data)
  let refreshing = $state(false)
  let err = $state<string | null>(null)

  const refresh = async () => {
    refreshing = true
    try {
      const fresh = await getJson<CatalogReply>(`/api/admin/decide/hosts/${encodeURIComponent(host.id)}/models?refresh=1`)
      qc.setQueryData(hostModelsKey(host.id), fresh)
      void qc.invalidateQueries({ queryKey: ['decide'] })
    } catch (e) {
      toastError('Could not read the catalog', e)
    } finally {
      refreshing = false
    }
  }

  // ── Saving the host ──────────────────────────────────────────────────────
  const save = async (patch: HostPatch, key: string) => {
    err = null
    try {
      await patchHost(host.id, patch)
    } catch (e) {
      err = errorMessage(e)
      return false
    }
    await refreshDecide(qc)
    autosave.flash(key)
    return true
  }
  const saveText = (field: 'label' | 'url' | 'path', value: string, was: string) => {
    const v = value.trim()
    if (v === was || (field !== 'path' && !v)) return
    void save(field === 'path' ? { path: v || null } : { [field]: v }, field)
  }
  const removeKey = async () => {
    if (!(await confirm({ title: 'Remove key', message: `Remove the key stored for ${host.label}?`, confirmLabel: 'Remove key', danger: true }))) return
    await save({ removeKey: true }, 'key')
  }

  // Who may lend this host a key, by its preset's rule at its own address.
  const lendersQuery = useLenders(
    () => (preset?.borrows && preset.key !== 'none' ? host.preset : ''),
    () => (preset?.needsUrl ? lenderUrl(host.url ?? '') : null),
  )
  const lenders = $derived(lendersQuery.data?.lenders ?? [])
  let lendFrom = $state<string | null>(null)
  const borrowWith = $derived(lenders.find((l) => l.id === lendFrom) ?? lenders[0])

  // ── Using and testing a model ────────────────────────────────────────────
  const use = async (pick: Pick) => {
    try {
      await setPick({ use: pick })
    } catch (e) {
      toastError('Could not set the decision model', e)
      return
    }
    await refreshDecide(qc)
    autosave.flash(`use:${encodePick(pick)}`)
  }
  // The Test is the server's, and so is its result: this only waits for it.
  // A row reads Testing… until the GET after the POST lands, then whatever
  // the server kept — nothing kept in the browser beside it, so a host edit
  // that makes the server forget its Tests clears them here too.
  let pending = $state<Record<string, boolean>>({})
  const test = async (pick: Pick) => {
    const k = probeKey(pick)
    pending = { ...pending, [k]: true }
    const started = setTimeout(() => void qc.invalidateQueries({ queryKey: ['decide'] }), 400)
    try {
      await testHost(pick.host, pick.model, pick.endpoint)
    } catch (e) {
      toastError('Could not start the Test', e)
    } finally {
      clearTimeout(started)
      await refreshDecide(qc)
      pending = { ...pending, [k]: false }
    }
  }
  const probeOf = (pick: Pick): Probe | undefined => shownProbe(data.probes, pick, pending)
  // A pick saved before hosts (`endpoint:model`, no endpoint) names a row on
  // Your language models: that row is the decision model, and until the row
  // has a Test of its own it shows the one kept under the saved pick.
  const usePick = $derived(resolvedPick(data.use, endpoints))
  const savedBeforeHosts = $derived(!!data.use && usePick !== data.use)

  let other = $state('')
  const otherPick = $derived<Pick>({ host: host.id, model: other.trim() })

  const removeThisHost = async () => {
    if (!(await confirm({ title: 'Remove host', message: `Remove the ${host.label} host and its key?`, confirmLabel: 'Remove', danger: true }))) return
    let r = await removeHost(host.id)
    if (r.needsForce) {
      const go = await confirm({
        title: 'Still in use',
        message: `${host.label} runs the decision model. Decisions turn off: every site runs its own path.`,
        confirmLabel: 'Remove and turn decisions off',
        danger: true,
      })
      if (!go) return
      r = await removeHost(host.id, true)
    }
    if (r.error) {
      err = r.error
      return
    }
    await refreshDecide(qc)
    onClose()
  }

  const models = $derived(catalog?.models ?? [])
  const heading = 'font-sans text-[13px] font-medium leading-5 text-fg'
  const text = 'font-sans text-[13px] leading-5 text-muted'
</script>

{#snippet modelRow(row: CatalogModel, pick: Pick)}
  {@const inUse = samePick(usePick, pick)}
  {@const probe = probeOf(pick) ?? (inUse && savedBeforeHosts && data.use ? probeOf(data.use) : undefined)}
  {@const tei = teiLine(row)}
  <SettingsRow saved={autosave.saved(`use:${encodePick(pick)}`)} wrap>
    {#snippet label()}<ModelName id={row.id} name={row.name ?? modelName(row.id) ?? undefined} />{/snippet}
    {#snippet hint()}
      <div class="space-y-1">
        {#if host.builtin && row.endpointName}<div>{row.endpointName}</div>{/if}
        {#if row.description}<div>{row.description}</div>{/if}
        {#if row.route}<div>Decides at <span class="font-mono text-xs">{row.route}</span>, as the catalog states</div>{/if}
        {#if tei}
          <div>
            Serves <span class="font-mono text-xs">{tei.serves}</span>{#if tei.labels.length}{' · labels '}<span class="font-mono text-xs">{tei.labels.join(', ')}</span>{/if}.
            {tei.reads ? 'The classifier wire reads these labels.' : 'The classifier wire does not read these labels, so every answer would come back unreadable.'}
          </div>
        {/if}
        <DecisionCapabilities {sheet} {probe} {row} class="pt-0.5" />
        {#if probe}<DecisionTestResult {probe} hostLabel={host.label} class="pt-1" />{/if}
      </div>
    {/snippet}
    {#snippet status()}{#if inUse}<StatusDot status="ok" />Decision model{/if}{/snippet}
    <Button size="sm" variant="outline" onclick={() => void test(pick)} disabled={probe?.state === 'running'} aria-label={`Test ${row.id}`}>
      {probe?.state === 'running' ? 'Testing…' : 'Test'}
    </Button>
    {#if !inUse}
      <Button size="sm" variant="outline" onclick={() => void use(pick)} aria-label={`Use ${row.id}`}>Use</Button>
    {/if}
  </SettingsRow>
{/snippet}

<Modal open {onClose} title={host.label} width="max-w-2xl">
  <div class="space-y-7">
    <FactsList {facts} class="p-0" />

    {#if !host.builtin}
      <section class="space-y-4">
        <SettingsField label="Name" for="decide-host-label">
          <Input
            id="decide-host-label"
            size="sm"
            value={host.label}
            onblur={(e) => saveText('label', e.currentTarget.value, host.label)}
          />
        </SettingsField>
        {#if preset?.needsUrl}
          <SettingsField label="Base URL" for="decide-host-url" hint="Moving it to another address drops a key saved for this one.">
            <Input
              id="decide-host-url"
              size="sm"
              class="font-mono"
              value={host.url ?? ''}
              onblur={(e) => saveText('url', e.currentTarget.value, host.url ?? '')}
            />
          </SettingsField>
        {/if}
        {#if preset?.needsWire}
          <SettingsField label="Wire" for="decide-host-wire">
            <Select
              id="decide-host-wire"
              size="sm"
              value={host.wire ?? ''}
              onchange={(e) => e.currentTarget.value && void save({ wire: e.currentTarget.value }, 'wire')}
            >
              {#if !host.wire}<option value="">Choose a wire</option>{/if}
              {#each data.wires as w (w)}<option value={w}>{wireLabel(w)}</option>{/each}
            </Select>
          </SettingsField>
          <SettingsField label="Path" for="decide-host-path" hint="Empty: the wire's usual path.">
            <Input
              id="decide-host-path"
              size="sm"
              class="font-mono"
              value={host.path ?? ''}
              onblur={(e) => saveText('path', e.currentTarget.value, host.path ?? '')}
            />
          </SettingsField>
        {/if}
      </section>

      {#if preset && preset.key !== 'none'}
        <section class="space-y-3">
          {#if host.keyFrom}
            <SettingsField label="API key">
              <div class="flex items-center gap-2 font-sans text-[13px] leading-5 text-muted">
                <StatusDot status={host.status.state} />
                {#if host.keyFrom.exists}
                  Borrowed from <a href={`/models?provider=${encodeURIComponent(host.keyFrom.id)}`} class="text-accent hover:underline">{host.keyFrom.name}</a> on Language models
                {:else}
                  The provider this key was borrowed from is gone
                {/if}
                <DangerLink class="ml-auto" onClick={() => void save({ keyFrom: null }, 'key')}>Stop borrowing</DangerLink>
              </div>
            </SettingsField>
            {#if host.status.word === 'Needs a key'}
              <!-- The borrow cannot be honoured: a key saved here replaces it. -->
              <SealedKeyField
                id="decide-host-key"
                label="Key for this host"
                hasKey={false}
                autofocus={focusKey}
                onSave={(apiKey) => save({ apiKey }, 'key')}
                onRemove={removeKey}
              />
            {/if}
          {:else}
            {#if lenders.length > 0 && !host.hasKey}
              <div class="flex flex-wrap items-center gap-3">
                <Toggle
                  checked={false}
                  onChange={(on) => on && borrowWith && void save({ keyFrom: borrowWith.id }, 'key')}
                  label={lenders.length === 1
                    ? `Use the key saved for ${lenders[0]!.name} on Language models`
                    : 'Use a key saved on Language models'}
                />
                {#if lenders.length > 1}
                  <Select size="sm" value={borrowWith?.id ?? ''} onchange={(e) => (lendFrom = e.currentTarget.value)} aria-label="Provider to borrow the key from">
                    {#each lenders as l (l.id)}<option value={l.id}>{l.name}</option>{/each}
                  </Select>
                {/if}
              </div>
            {/if}
            <SealedKeyField
              id="decide-host-key"
              hasKey={host.hasKey}
              autofocus={focusKey}
              onSave={(apiKey) => save({ apiKey }, 'key')}
              onRemove={removeKey}
            >
              {#snippet missing()}
                <StatusDot status={host.status.state} />{host.status.word}
              {/snippet}
            </SealedKeyField>
          {/if}
          {#if host.legacyKey}
            <NoticeRow status="warn" class="px-0 py-1">This key was saved before each host kept its own. Replace it if it is not this host's key.</NoticeRow>
          {/if}
          {#if host.status.note}
            <NoticeRow status="warn" class="px-0 py-1">{host.status.note}</NoticeRow>
          {/if}
        </section>
      {/if}
    {:else}
      <p class={text}>Every model chosen on a provider on Language models, asked through chat and scored from its logprobs. Each provider's key is set there.</p>
    {/if}

    <section>
      <div class="flex items-center gap-2">
        <h3 class={heading}>Models</h3>
        {#if preset?.catalog && !preset.catalog.observed}
          <Chip title="This host's catalog reader was written from its documentation; no reply of its own was observed.">Docs-sourced</Chip>
        {/if}
        {#if !host.builtin}
          <Button size="sm" variant="ghost" class="ml-auto" onclick={() => void refresh()} disabled={refreshing}>
            {refreshing ? 'Reading' : 'Refresh catalog'}
          </Button>
        {/if}
      </div>
      <p class="mb-2 {text}">
        {#if host.builtin}
          Chat models scored from logprobs. A model whose endpoint refused logprobs, or that answered with none, gives sites nothing to act on.
        {:else if servesOne(preset, wire)}
          The one model this classifier was started with, as its <span class="font-mono text-xs">/info</span> names it. It takes no model id: the host itself is the pick.
        {:else if catalog?.source === 'documented'}
          Documented list{#if catalog.fallbackSource}{' ('}<a href={catalog.fallbackSource} target="_blank" rel="noreferrer" class="text-accent hover:underline">source</a>{')'}{/if}. This host publishes no decision catalog we could read.
        {:else}
          What this host lists as decision models. Use one, or test it first.{#if catalog?.reader && preset?.needsWire}{' '}Read from <span class="font-mono text-xs">{catalog.reader}</span>.{/if}
        {/if}
      </p>
      {#if catalog?.note}
        <NoticeRow status="warn" class="px-0 py-1">The catalog is unavailable: {catalog.note}</NoticeRow>
      {/if}
      {#if catalog?.caveat}
        <NoticeRow status="idle" class="px-0 py-1">{catalog.caveat}</NoticeRow>
      {/if}
      <SettingsGroup>
        {#if modelsQuery.isPending}
          <div class="px-5 py-4"><SkeletonRows rows={2} /></div>
        {:else if modelsQuery.isError}
          <NoticeRow status="danger">Could not read this host's models: {errorMessage(modelsQuery.error)}</NoticeRow>
        {:else}
          {#each models as row (`${row.endpoint ?? ''}|${row.id}`)}
            {@render modelRow(row, rowPick(host, preset, row))}
          {:else}
            <div class="px-5 py-4 {text}">
              {host.builtin
                ? 'No models are chosen on Language models yet.'
                : servesOne(preset, wire)
                  ? 'Its /info named no model. Pick the host itself as the decision model, and Test it there.'
                  : 'This host lists no decision models.'}
            </div>
          {/each}
        {/if}
        {#if !host.builtin && !servesOne(preset, wire)}
          <div class="space-y-2 px-5 py-4">
            <div class="flex items-center gap-2">
              <Input
                size="sm"
                bind:value={other}
                aria-label="Use another id"
                placeholder="Use another id: hosts serve more than their catalogs list"
                class="flex-1 font-mono placeholder:font-sans"
              />
              <Button size="md" variant="outline" disabled={!other.trim() || probeOf(otherPick)?.state === 'running'} onclick={() => void test(otherPick)}>Test</Button>
              <Button size="md" variant="outline" disabled={!other.trim()} onclick={() => void use(otherPick)}>Use</Button>
            </div>
            {#if other.trim()}
              <DecisionTestResult probe={probeOf(otherPick)} hostLabel={host.label} />
            {/if}
          </div>
        {/if}
      </SettingsGroup>
    </section>
  </div>

  {#snippet footer()}
    {#if err}<div class="mb-3 font-sans text-[13px] leading-5 text-danger" role="alert">{err}</div>{/if}
    <div class="flex items-center gap-2">
      {#if !host.builtin}<DangerLink onClick={() => void removeThisHost()}>Remove host</DangerLink>{/if}
      <span class="ml-auto"></span>
      <Button variant="outline" size="sm" onclick={onClose}>Done</Button>
    </div>
  {/snippet}
</Modal>
