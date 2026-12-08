<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import Button from '@/components/ui/Button.svelte'
  import DangerLink from '@/components/ui/DangerLink.svelte'
  import Generating from '@/components/ui/Generating.svelte'
  import InfoTip from '@/components/ui/InfoTip.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import Select from '@/components/ui/Select.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import { confirm } from '@/components/ui/confirm.svelte'
  import { patchEndpoint, removeEndpoint, useAvailableModels, type EndpointOpResult } from '@/lib/models'
  import type { LlmEndpoint } from '@/lib/fleet-defs'
  import ModelsModelAdder from './ModelsModelAdder.svelte'
  import ModelsEffortRow from './ModelsEffortRow.svelte'
  import ModelsPrivacyRow from './ModelsPrivacyRow.svelte'
  import ModelName from '@/components/models/ModelName.svelte'
  import ModelPricing from '@/components/models/ModelPricing.svelte'
  import { showsPricing, useUnpriced } from '@/components/models/pricing'
  import SealedKeyField from '@/components/models/SealedKeyField.svelte'
  import { useModelNames } from '@/components/models/model-names.svelte'
  import { cascadeMessage } from './models'

  // The provider's full surface: models (add/remove with catalog search), pricing,
  // class, privacy routing, and removal.
  let {
    ep,
    onClose,
    focusKey = false,
    focusModel = null,
  }: {
    ep: LlmEndpoint
    onClose: () => void
    /** Open with the cursor in the key field. */
    focusKey?: boolean
    /** Open with this model's pricing row in view (`?model=` on a link). */
    focusModel?: string | null
  } = $props()

  const qc = useQueryClient()
  const modelName = useModelNames()
  const availableQuery = useAvailableModels(() => ep.id)
  const available = $derived(availableQuery.data)
  let err = $state<string | null>(null)
  // Registry edits change the gateway catalog too — refresh it so the Member
  // access panel and every model picker see additions/removals immediately.
  const refresh = () =>
    Promise.all([
      qc.invalidateQueries({ queryKey: ['fleet-endpoints'] }),
      qc.invalidateQueries({ queryKey: ['gateway-models'] }),
    ])

  // Clearing is its own word: an empty apiKey is the masked field
  // round-tripping, which the route keeps.
  const removeKey = async () => {
    if (!(await confirm({ title: 'Remove key', message: `Remove the key stored for ${ep.name}?`, confirmLabel: 'Remove key', danger: true }))) return
    await run(patchEndpoint(ep.id, { removeKey: true }))
  }

  const run = async (p: Promise<{ error?: string }>) => {
    err = null
    const r = await p
    if (r.error) err = r.error
    await refresh()
  }
  let cascading = $state(false)
  // Returns the final result so callers can react to it (the provider-removal
  // button closes the modal only when the removal actually succeeded — a
  // refused delete must stay open and show why, or the refusal is invisible).
  const runCascading = async (op: (force: boolean) => Promise<EndpointOpResult>): Promise<EndpointOpResult> => {
    err = null
    let r = await op(false)
    if (r.needsForce && (r.affected || r.decide)) {
      const go = await confirm({
        title: 'Still in use',
        message: cascadeMessage(r),
        confirmLabel: 'Remove everywhere',
        danger: true,
      })
      if (go) {
        cascading = true
        try {
          r = await op(true)
        } finally {
          cascading = false
        }
      }
    }
    if (r.error) err = r.error
    await refresh()
    void qc.invalidateQueries({ queryKey: ['fleet-defs'] })
    // A forced removal can turn decisions off or leave a decision host that
    // borrowed this key needing one of its own. (Only a mounted read refetches.)
    void qc.invalidateQueries({ queryKey: ['decide'] })
    return r
  }

  const addModel = (id: string) => {
    if (!id.trim() || ep.models.includes(id.trim())) return
    void runCascading((force) => patchEndpoint(ep.id, { models: [...ep.models, id.trim()], force }))
  }
  const removeModel = (id: string) =>
    void runCascading((force) => patchEndpoint(ep.id, { models: ep.models.filter((m) => m !== id), force }))
  const removeProvider = async () => {
    if (!(await confirm({ title: 'Remove provider', message: `Remove the ${ep.name} provider?`, confirmLabel: 'Remove', danger: true }))) return
    // Close only when the removal succeeded: a refused delete must stay open
    // and show why, or the refusal is invisible.
    const r = await runCascading((force) => removeEndpoint(ep.id, force))
    if (r.ok && !r.error) onClose()
  }

  // Declaring a ladder is a whole-map write like the pricing edits beside it.
  // A cache refresh rides along: the composer's effort chip reads through the
  // efforts API, which caches for a minute — kicking the query is what makes
  // the picker appear on a surface that already asked.
  const setEfforts = (m: string, levels: string[] | null) => {
    const next = { ...(ep.modelEfforts ?? {}) }
    if (levels) next[m] = levels
    else delete next[m]
    void run(patchEndpoint(ep.id, { modelEfforts: next }))
    void qc.invalidateQueries({ queryKey: ['model-efforts'] })
  }

  // Pricing shows on every cloud provider, and on a self-hosted one while
  // calls it served as Cloud, or a setting, are still under its name: those
  // stay cloud calls, and this dialog is the only place to price them. The
  // dialog is admin-only (Models is), as the overview is.
  const unpricedQuery = useUnpriced(true)
  const pricing = $derived(showsPricing(ep, unpricedQuery.data))

  const heading = 'font-sans text-[13px] font-medium leading-5 text-fg'
</script>

{#snippet model(id: string)}
  <ModelName {id} name={modelName(id)} />
{/snippet}

<Modal open {onClose} title={ep.name} width="max-w-2xl">
  <div class="space-y-7">
    <dl class="grid grid-cols-[7rem_minmax(0,1fr)] items-center gap-x-4 gap-y-2 font-sans text-[13px] leading-5">
      <dt class="text-muted">Hosting</dt>
      <dd>
        {#if ep.provider === 'custom'}
          <Select value={ep.class} size="sm" onchange={(e) => void run(patchEndpoint(ep.id, { class: e.currentTarget.value as 'local' | 'cloud' }))}>
            <option value="local">Self-hosted</option>
            <option value="cloud">Cloud</option>
          </Select>
        {:else}
          <span class="text-fg">{ep.class === 'local' ? 'Self-hosted' : 'Cloud'}</span>
        {/if}
      </dd>
      {#if ep.baseUrl}
        <dt class="text-muted">Base URL</dt>
        <dd class="truncate font-mono text-xs text-muted">{ep.baseUrl}</dd>
      {/if}
    </dl>

    <SealedKeyField
      id="endpoint-key"
      hasKey={ep.hasKey ?? false}
      autofocus={focusKey}
      onSave={(apiKey) => run(patchEndpoint(ep.id, { apiKey }))}
      onRemove={removeKey}
    >
      {#snippet missing()}
        <StatusDot status={ep.apiKeyEnv ? 'idle' : ep.class === 'cloud' ? 'warn' : 'idle'} />
        {#if ep.apiKeyEnv}
          No key stored. Using <span class="font-mono text-xs">${ep.apiKeyEnv}</span>
        {:else if ep.class === 'cloud'}
          Needs a key
        {:else}
          No key stored. A self-hosted server usually needs none.
        {/if}
      {/snippet}
    </SealedKeyField>

    <section>
      <h3 class={heading}>Models</h3>
      <p class="mb-2 font-sans text-[13px] leading-5 text-muted">What your agents can use from this provider.</p>
      <SettingsGroup>
        {#each ep.models as m (m)}
          <SettingsRow>
            {#snippet label()}{@render model(m)}{/snippet}
            <DangerLink onClick={() => removeModel(m)}>Remove</DangerLink>
          </SettingsRow>
        {/each}
        <div class="px-5 py-4">
          <ModelsModelAdder catalog={available?.models ?? []} existing={ep.models} onAdd={addModel} />
          {#if available?.note}
            <p class="mt-2 font-sans text-[13px] leading-5 text-muted">The provider catalog is unavailable: {available.note}</p>
          {/if}
        </div>
      </SettingsGroup>
    </section>

    <!-- Reasoning-effort ladders. Rendered for EVERY endpoint class — a
         self-host is the case that needs it most: minimal OpenAI-compatible
         servers publish no per-model parameters at all, so without a
         declaration the composer never offers the dial for models that take
         one. The provider's own ladder (when it publishes one) rides along
         with the live catalog the modal already fetched. -->
    {#if ep.models.length > 0}
      <section>
        <div class="flex items-center gap-2">
          <h3 class={heading}>Reasoning effort</h3>
          <InfoTip
            text="Levels the model accepts, sent as written (for example low, medium, high). A declaration stands in where the provider's catalog publishes none, and replaces it where it does."
          />
        </div>
        <p class="mb-2 font-sans text-[13px] leading-5 text-muted">Declare the levels a model takes when its provider lists none.</p>
        <SettingsGroup>
          {#each ep.models as m (m)}
            <ModelsEffortRow
              model={m}
              modelName={modelName(m)}
              catalogEfforts={available?.catalog?.find((c) => c.id === m)?.efforts ?? null}
              declared={ep.modelEfforts?.[m]}
              onDeclare={(levels) => setEfforts(m, levels)}
            />
          {/each}
        </SettingsGroup>
      </section>
    {/if}

    <!-- Pricing is set here, on the provider whose calls it prices: a manual
         rate, included in a plan, or a retried lookup, per model. Cost lists
         what is unpriced and links here (`?endpoint=<name>&model=<id>`).
         Self-hosted calls are $0 and never priced, so a self-hosted provider
         lists only what it booked as Cloud, with no lookup to retry (the
         lookup asks cloud providers only). -->
    {#if pricing}
      <section>
        <div class="flex items-center gap-2">
          <h3 class={heading}>Pricing</h3>
          <InfoTip
            text="Spend uses the provider's reported charge first. Then a model included in a plan is $0, then the published price (OpenRouter's per-endpoint price when the call names the endpoint that served it), then your manual rate, then a close match. Published prices are read-only."
          />
        </div>
        <p class="mb-2 font-sans text-[13px] leading-5 text-muted">
          {#if ep.class === 'cloud'}
            Per 1M tokens. Set a price for a model nothing prices, or mark one included in a plan.
          {:else}
            Self-hosted calls are $0. What is listed here was booked while this provider was Cloud, and is priced as cloud usage.
          {/if}
        </p>
        <ModelPricing
          endpoint={ep.name}
          models={ep.class === 'cloud' ? ep.models : []}
          published={ep.providerPrices ?? []}
          adminPrices={ep.adminPrices ?? []}
          live={ep.class === 'cloud'}
          focus={focusModel}
        />
      </section>
    {/if}

    {#if ep.class === 'cloud'}
      <section>
        <h3 class={`mb-2 ${heading}`}>Privacy</h3>
        <SettingsGroup><ModelsPrivacyRow {ep} {run} /></SettingsGroup>
      </section>
    {/if}
  </div>

  {#snippet footer()}
    <!-- The outcome of a removal belongs beside the control that asked for
         it, and the body may be scrolled anywhere when it lands. -->
    {#if cascading}
      <Generating class="mb-3" site="models/endpoint-remove" label="Removing from every agent: new agent versions, a re-render, and a restart for each one that is running" lines={2} />
    {/if}
    {#if err}<div class="mb-3 font-sans text-[13px] leading-5 text-danger" role="alert">{err}</div>{/if}
    <div class="flex items-center gap-2">
      <DangerLink onClick={() => void removeProvider()}>Remove provider</DangerLink>
      <span class="ml-auto"></span>
      <Button variant="outline" size="sm" onclick={onClose}>Done</Button>
    </div>
  {/snippet}
</Modal>
