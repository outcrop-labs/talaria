<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import SettingsField from '@/components/settings/SettingsField.svelte'
  import Button from '@/components/ui/Button.svelte'
  import Combobox from '@/components/ui/Combobox.svelte'
  import Input from '@/components/ui/Input.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import Select from '@/components/ui/Select.svelte'
  import Toggle from '@/components/ui/Toggle.svelte'
  import { markIcon } from '@/components/fleet/provider-mark-icon'
  import { errorMessage } from '@/lib/fetch-json'
  import { addHost, refreshDecide, useLenders, type NewHost } from './decision-queries'
  import { addablePresets, lenderUrl, markProvider, wireLabel, wirePath, type Preset } from './decision'

  // ADD A DECISION HOST, shaped like Add provider: a preset, a name, its URL
  // where it takes one, and its key — sealed here, or borrowed from a provider
  // on Language models that already calls this host. No preset is
  // preselected and none is recommended; adding a host never turns decisions
  // on. Its dialog opens at once, as a new provider's does, so its models are
  // read from its catalog before anything is picked.
  let {
    open,
    presets,
    wires,
    onClose,
    onAdded,
  }: {
    open: boolean
    presets: Preset[]
    wires: string[]
    onClose: () => void
    onAdded: (id: string) => void
  } = $props()

  const qc = useQueryClient()
  const choices = $derived(addablePresets(presets))
  let presetId = $state<string | null>(null)
  const preset = $derived(choices.find((p) => p.id === presetId))
  let label = $state('')
  let url = $state('')
  let wire = $state('')
  let path = $state('')
  let apiKey = $state('')
  // null: the default — borrow when a provider on Language models can lend.
  // Typing a key is a choice not to: the lenders can answer after a key was
  // pasted (a URL preset waits for the URL to settle), and a typed key is
  // never dropped for a borrowed one the person did not choose.
  let borrow = $state<boolean | null>(null)
  let lender = $state<string | null>(null)
  let busy = $state(false)
  let err = $state<string | null>(null)

  const pickPreset = (id: string) => {
    if (id === presetId) return
    presetId = id
    const p = choices.find((x) => x.id === id)
    url = p?.defaultUrl ?? ''
    wire = ''
    path = ''
    // A key belongs to the provider it was typed for.
    apiKey = ''
    borrow = null
    lender = null
    err = null
  }

  // Who may lend a key: asked of the api by the preset's own rule, against
  // the URL as typed once it settles.
  let settledUrl = $state<string | null>(null)
  $effect(() => {
    const next = preset?.needsUrl ? lenderUrl(url) : null
    const t = setTimeout(() => (settledUrl = next), 300)
    return () => clearTimeout(t)
  })
  const lendersQuery = useLenders(
    () => (preset && preset.borrows && preset.key !== 'none' ? preset.id : ''),
    () => settledUrl,
  )
  const lenders = $derived(lendersQuery.data?.lenders ?? [])
  const borrowing = $derived(lenders.length > 0 && (borrow ?? true))
  const lendFrom = $derived(lenders.find((l) => l.id === lender) ?? lenders[0])

  const create = async () => {
    if (!preset) return
    err = null
    busy = true
    const body: NewHost = { preset: preset.id }
    if (label.trim()) body.label = label.trim()
    if (preset.needsUrl) body.url = url.trim()
    if (preset.needsWire) {
      body.wire = wire
      if (path.trim()) body.path = path.trim()
    }
    if (borrowing && lendFrom) body.keyFrom = lendFrom.id
    else if (apiKey.trim()) body.apiKey = apiKey.trim()
    try {
      const r = await addHost(body)
      await refreshDecide(qc)
      onClose()
      onAdded(r.host.id)
    } catch (e) {
      err = errorMessage(e)
    } finally {
      busy = false
    }
  }
</script>

<Modal {open} {onClose} title="Add host">
  <div class="space-y-5">
    <SettingsField label="Host">
      <Combobox
        size="sm"
        options={choices.map((p) => ({ value: p.id, label: p.label, sub: p.sub, icon: markIcon(markProvider(p), p.label) }))}
        selected={presetId ? [presetId] : []}
        onChange={([id]) => id && pickPreset(id)}
        placeholder="Pick a host"
      />
    </SettingsField>
    {#if preset}
      <SettingsField label="Name" for="decide-host-name">
        <Input id="decide-host-name" size="sm" bind:value={label} placeholder={preset.label} />
      </SettingsField>
      {#if preset.needsUrl}
        <SettingsField label="Base URL" for="decide-host-url" hint="A host on your own network counts as self-hosted.">
          <Input id="decide-host-url" size="sm" class="font-mono" bind:value={url} placeholder={preset.defaultUrl ?? 'https://host'} />
        </SettingsField>
      {/if}
      {#if preset.needsWire}
        <SettingsField label="Wire" for="decide-host-wire" hint="The request format your endpoint speaks.">
          <Select id="decide-host-wire" size="sm" bind:value={wire}>
            <option value="">Choose a wire</option>
            {#each wires as w (w)}<option value={w}>{wireLabel(w)}</option>{/each}
          </Select>
        </SettingsField>
        {#if wire}
          <details class="group">
            <summary class="cursor-pointer list-none font-sans text-[13px] font-medium leading-5 text-muted transition-colors hover:text-fg">
              <span class="mr-1 inline-block transition-transform group-open:rotate-90">›</span>Use another path
            </summary>
            <SettingsField class="mt-3" label="Path" for="decide-host-path" hint="Appended to the base URL.">
              <Input id="decide-host-path" size="sm" class="font-mono" bind:value={path} placeholder={wirePath(presets, wire)} />
            </SettingsField>
          </details>
        {/if}
      {/if}
      {#if preset.key !== 'none'}
        {#if lenders.length > 0}
          <SettingsField label="API key">
            <Toggle
              checked={borrowing}
              onChange={(on) => (borrow = on)}
              label={lenders.length === 1
                ? `Use the key saved for ${lenders[0]!.name} on Language models`
                : 'Use a key saved on Language models'}
            />
            {#if borrowing && lenders.length > 1}
              <Select size="sm" value={lendFrom?.id ?? ''} onchange={(e) => (lender = e.currentTarget.value)} aria-label="Provider to borrow the key from">
                {#each lenders as l (l.id)}<option value={l.id}>{l.name}</option>{/each}
              </Select>
            {/if}
          </SettingsField>
        {/if}
        {#if !borrowing}
          <SettingsField
            label={lenders.length > 0 ? 'Key for this host' : 'API key'}
            for="decide-host-key"
            hint={preset.key === 'optional' ? 'Optional. Stored encrypted; it is never shown again.' : 'Stored encrypted. It is never shown again.'}
          >
            <Input
              id="decide-host-key"
              size="sm"
              type="password"
              bind:value={apiKey}
              oninput={() => (borrow ??= false)}
              placeholder="Paste the host's key"
              autocomplete="off"
            />
          </SettingsField>
        {/if}
      {/if}
    {/if}
    {#if err}<div class="font-sans text-[13px] leading-5 text-danger" role="alert">{err}</div>{/if}
  </div>
  {#snippet footer()}
    <div class="flex justify-end gap-2">
      <Button variant="ghost" size="sm" onclick={onClose}>Cancel</Button>
      <Button size="sm" onclick={() => void create()} disabled={busy || !preset || (preset.needsWire && !wire)}>
        {busy ? 'Adding' : 'Add host'}
      </Button>
    </div>
  {/snippet}
</Modal>
