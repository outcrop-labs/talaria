<script lang="ts">
  import { searchParams } from 'sv-router'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsPage from '@/components/settings/SettingsPage.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import { navigate, route } from '@/router'
  import { tabFromPath } from '@/lib/route-tabs'
  import Button from '@/components/ui/Button.svelte'
  import EmptyState from '@/components/ui/EmptyState.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import { fly } from '@/lib/motion'
  import { useSession } from '@/lib/session'
  import { useEndpoints } from '@/lib/models'
  import DecisionTab from '@/components/models/decision/DecisionTab.svelte'
  import { removedLedgers, unpricedCount, useUnpriced } from '@/components/models/pricing'
  import { readProviderLink, resolveProviderLink } from '@/components/models/provider-link'
  import RetrievalModelsTab from '@/components/models/retrieval/RetrievalModelsTab.svelte'
  import ModelsAddProviderModal from './ModelsAddProviderModal.svelte'
  import ModelsBudgetsPanel from './ModelsBudgetsPanel.svelte'
  import ModelsEndpointCard from './ModelsEndpointCard.svelte'
  import ModelsEndpointModal from './ModelsEndpointModal.svelte'
  import ModelsFitnessPanel from './ModelsFitnessPanel.svelte'
  import ModelsMemberAccessPanel from './ModelsMemberAccessPanel.svelte'
  import ModelsRemovedPricingModal from './ModelsRemovedPricingModal.svelte'
  import ModelsRemovedProviders from './ModelsRemovedProviders.svelte'
  import ModelsRolesPanel from './ModelsRolesPanel.svelte'
  import { MODEL_TABS, type ModelsTab } from './models'

  const session = useSession()
  const isAdmin = $derived(session.data?.role === 'admin')
  const endpointsQuery = useEndpoints(() => isAdmin)
  const endpoints = $derived(endpointsQuery.data ?? [])
  // /models/roles deep-links a tab.
  // THE URL IS THE TAB — /models and /models/<tab>. lib/route-tabs.ts holds
  // the shared fallback rule.
  const tab = $derived(tabFromPath(route.pathname, '/models', MODEL_TABS.map((t) => t.id), 'models'))
  // Decision models' Add host. The tab owns the host dialogs; the header's
  // primary only opens the add flow.
  let addingHost = $state(false)
  const setTab = (t: ModelsTab) => {
    addingHost = false
    if (t === 'models') void navigate('/models')
    else void navigate('/models/:tab', { params: { tab: t } })
  }
  let adding = $state(false)
  // The provider dialog a row (or a just-added provider) opened. It lives here,
  // not in the row: Hosting moves a row to the other group, which tears the
  // row down, and the dialog stays open on the provider it was changing. A
  // just-added provider jumps straight in so models get picked from its live
  // catalog (endpoints start with none). `manageKey` puts the cursor in the
  // key field.
  let manageId = $state<string | null>(null)
  let manageKey = $state(false)
  const manage = (id: string, focus: 'manage' | 'key') => {
    manageId = id
    manageKey = focus === 'key'
  }
  const managing = $derived(manageId ? endpoints.find((e) => e.id === manageId) : undefined)

  const groups = $derived([
    { title: 'Self-hosted', endpoints: endpoints.filter((e) => e.class === 'local') },
    { title: 'Cloud', endpoints: endpoints.filter((e) => e.class === 'cloud') },
  ])

  // Pricing lives on each provider. What the last 30 days left unpriced is
  // counted on the provider's row, and history under a provider that is gone
  // is listed under Removed providers — the "Unpriced cloud usage" alert
  // lands on this tab.
  const unpricedQuery = useUnpriced(() => isAdmin && tab === 'models')
  const removed = $derived(endpointsQuery.data ? removedLedgers(endpoints.map((e) => e.name), unpricedQuery.data) : [])

  // THE ADDRESS IS THE SELECTION for a link into one provider:
  // `?provider=<id>`, or `?endpoint=<ledger name>` from a usage row, with
  // `&model=<id>` for the pricing row to show (components/models/
  // provider-link.ts). Read raw: sv-router would make a numeric id a number.
  // Closing the dialog clears the link, and Back opens it again.
  const linked = $derived(
    tab === 'models' ? resolveProviderLink(readProviderLink(searchParams.toURLSearchParams()), endpointsQuery.data) : null,
  )
  const linkedModel = $derived(readProviderLink(searchParams.toURLSearchParams()).model)
  const closeLink = () => void navigate('/models')
  const openRemoved = (endpoint: string) => searchParams.set('endpoint', endpoint)
</script>

{#if session.data && !isAdmin}
  <EmptyState icon="▤" title="Admins only" />
{:else}
  <SettingsPage
    title="Models"
    blurb="Every model this instance runs, and the settings that steer them."
    tabs={MODEL_TABS}
    {tab}
    onTab={setTab}
    staggerItems="[data-cards] > *"
  >
        {#snippet actions()}
          {#if tab === 'models'}
            <Button size="sm" onclick={() => (adding = true)}>
              Add provider
            </Button>
          {:else if tab === 'decision'}
            <Button size="sm" onclick={() => (addingHost = true)}>
              Add host
            </Button>
          {/if}
        {/snippet}

      <!-- Tab-pane grammar: rise in on switch, no exit. On MOUNT the pane is a
           section whose items cascade: endpoint cards (the [data-cards] hook)
           rise 30ms apart while the frame fades. The selector deliberately
           misses skeletons and the other tabs' panels — those must not
           animate row-by-row. -->
      {#key tab}
      <div in:fly={{ y: 6, duration: 200 }} class="space-y-6" data-stagger-items="[data-cards] > *">
      {#if tab === 'models'}
        {#if endpointsQuery.isPending}
          <SettingsGroup>
            <div class="px-5 py-4"><SkeletonRows rows={3} /></div>
          </SettingsGroup>
        {:else if !endpointsQuery.data}
          <!-- The registry read failed. "No model backends yet — Add a
               provider" invites an admin to re-add providers that already
               exist (and re-enter their keys) because the list 500'd. Same
               guard the Member access panel below already uses. -->
          <QueryError
            error={endpointsQuery.error}
            title="Could not load your providers"
            onRetry={() => void endpointsQuery.refetch()}
          />
        {:else if endpoints.length === 0}
          <EmptyState
            icon="▤"
            title="No providers yet"
            hint="Add a provider, or import your stack on the Agents page."
          >
            {#snippet action()}
              <Button size="sm" variant="outline" onclick={() => (adding = true)}>Add provider</Button>
            {/snippet}
          </EmptyState>
        {:else}
          <!-- data-cards: the hook the page's stagger selector targets, so
               provider rows cascade on entrance and skeletons do not. -->
          <div class="space-y-8">
            {#each groups as group (group.title)}
              {#if group.endpoints.length > 0}
                <SettingsSection title={group.title}>
                  <SettingsGroup data-cards>
                    {#each group.endpoints as e (e.id)}
                      <ModelsEndpointCard ep={e} unpriced={unpricedCount(e.name, unpricedQuery.data)} onManage={(focus) => manage(e.id, focus)} />
                    {/each}
                  </SettingsGroup>
                </SettingsSection>
              {/if}
            {/each}
          </div>
        {/if}
        {#if endpointsQuery.data}<ModelsRemovedProviders {removed} onOpen={openRemoved} />{/if}
      {/if}
      <!-- The pick, the hosts it is picked from, and where it decides —
           spaced like the Language models groups. -->
      {#if tab === 'decision'}
        <div class="space-y-8">
          <DecisionTab adding={addingHost} onAdd={() => (addingHost = true)} onAddClose={() => (addingHost = false)} />
        </div>
      {/if}
      {#if tab === 'retrieval'}<div class="space-y-8"><RetrievalModelsTab /></div>{/if}
      {#if tab === 'roles'}<ModelsRolesPanel />{/if}
      {#if tab === 'fitness'}<ModelsFitnessPanel />{/if}
      <!-- Who may pick which model, then how much model calls may spend. -->
      {#if tab === 'access'}
        <div class="space-y-8">
          <ModelsMemberAccessPanel />
          <ModelsBudgetsPanel />
        </div>
      {/if}
      </div>
      {/key}

      {#if adding}<ModelsAddProviderModal open={adding} onClose={() => (adding = false)} onAdded={(id) => manage(id, 'manage')} />{/if}
      {#if managing}<ModelsEndpointModal ep={managing} focusKey={manageKey} onClose={() => (manageId = null)} />{/if}
      {#if linked?.kind === 'provider'}
        <ModelsEndpointModal ep={linked.ep} focusModel={linkedModel} onClose={closeLink} />
      {:else if linked?.kind === 'removed'}
        <ModelsRemovedPricingModal endpoint={linked.endpoint} focusModel={linkedModel} onClose={closeLink} />
      {/if}
  </SettingsPage>
{/if}
