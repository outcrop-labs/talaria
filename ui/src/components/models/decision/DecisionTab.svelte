<script lang="ts">
  import { createQueries, useQueryClient } from '@tanstack/svelte-query'
  import { searchParams } from 'sv-router'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Button from '@/components/ui/Button.svelte'
  import EmptyState from '@/components/ui/EmptyState.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import { getJson } from '@/lib/fetch-json'
  import { useEndpoints } from '@/lib/models'
  import { toastError } from '@/lib/toast.svelte'
  import DecisionAddHostModal from './DecisionAddHostModal.svelte'
  import DecisionHostCard from './DecisionHostCard.svelte'
  import DecisionHostModal from './DecisionHostModal.svelte'
  import DecisionModelSection from './DecisionModelSection.svelte'
  import DecisionSitesSection from './DecisionSitesSection.svelte'
  import { DECIDE_KEY, hostModelsKey, useDecide } from './decision-queries'
  import { hostGroups, presetOf, readHostLink, resolveHostLink, type CatalogReply } from './decision'

  // MODELS › DECISION MODELS: the pick, the hosts it is picked from (grouped
  // Self-hosted / Cloud / From Language models, like providers on Language
  // models), and the census of where it decides.
  //
  // THE ADDRESS IS THE SELECTION. `?host=<id>` opens that host's dialog (the
  // Secrets page links a host's key there), closing clears it and Back opens
  // it again, and an id the registry does not list opens nothing — the
  // pattern of `?provider=` on Language models (provider-link.ts). The dialog
  // is this page's, not a card's: an edit that moves a host to the other
  // group tears its card down, and the dialog stays open on the host.
  let {
    adding,
    onAdd,
    onAddClose,
  }: {
    /** The page header's Add host is open. */
    adding: boolean
    onAdd: () => void
    onAddClose: () => void
  } = $props()

  const qc = useQueryClient()
  const query = useDecide()
  const data = $derived(query.data)
  const endpointsQuery = useEndpoints(true)

  // EACH HOST'S MODELS. The GET carries every catalog the server has cached;
  // a host never read yet is read once here (the server keeps it a day), and
  // Your language models is read always — it asks nothing live.
  const hostQueries = createQueries(() => ({
    queries: (data?.hosts ?? []).map((h) => ({
      queryKey: hostModelsKey(h.id),
      queryFn: () => getJson<CatalogReply>(`/api/admin/decide/hosts/${encodeURIComponent(h.id)}/models`),
      staleTime: 60_000,
      enabled: h.builtin || !data?.catalogs[h.id],
    })),
  }))
  const catalogs = $derived(
    Object.fromEntries((data?.hosts ?? []).map((h, i) => [h.id, hostQueries[i]?.data ?? data?.catalogs[h.id]])),
  )

  const groups = $derived(data ? hostGroups(data.hosts, data.presets) : [])
  const added = $derived((data?.hosts ?? []).filter((h) => !h.builtin).length)

  const openId = $derived(readHostLink(searchParams.toURLSearchParams()))
  const openHost = $derived(resolveHostLink(openId, data?.hosts))
  let focusKey = $state(false)
  const manage = (id: string, focus: 'manage' | 'key') => {
    focusKey = focus === 'key'
    searchParams.set('host', id)
  }
  const closeHost = () => {
    focusKey = false
    searchParams.delete('host')
  }
  const refreshCatalog = async (id: string) => {
    try {
      const fresh = await getJson<CatalogReply>(`/api/admin/decide/hosts/${encodeURIComponent(id)}/models?refresh=1`)
      qc.setQueryData(hostModelsKey(id), fresh)
      await qc.invalidateQueries({ queryKey: DECIDE_KEY })
    } catch (e) {
      toastError('Could not read the catalog', e)
    }
  }
</script>

{#if query.isPending}
  <SettingsGroup>
    <div class="px-5 py-4"><SkeletonRows rows={3} /></div>
  </SettingsGroup>
{:else if !data}
  <QueryError error={query.error} title="Could not load the decision models" onRetry={() => void query.refetch()} />
{:else}
  <DecisionModelSection {data} {catalogs} endpoints={endpointsQuery.data ?? []} />

  {#if added === 0}
    <EmptyState icon="▤" title="No decision hosts yet" hint="Add a host to pick a decision model from its catalog, or pick one of your language models below.">
      {#snippet action()}
        <Button size="sm" variant="outline" onclick={onAdd}>Add host</Button>
      {/snippet}
    </EmptyState>
  {/if}
  <div class="space-y-8">
    {#each groups as group (group.title)}
      {#if group.hosts.length > 0}
        <SettingsSection title={group.title}>
          <SettingsGroup data-cards>
            {#each group.hosts as h (h.id)}
              <DecisionHostCard
                host={h}
                preset={presetOf(data.presets, h.preset)}
                catalog={catalogs[h.id]}
                onManage={(focus) => manage(h.id, focus)}
                onRefresh={() => void refreshCatalog(h.id)}
              />
            {/each}
          </SettingsGroup>
        </SettingsSection>
      {/if}
    {/each}
  </div>

  <DecisionSitesSection {data} />

  {#if adding}
    <DecisionAddHostModal
      open={adding}
      presets={data.presets}
      wires={data.wires}
      onClose={onAddClose}
      onAdded={(id) => manage(id, 'manage')}
    />
  {/if}
  {#if openHost}
    <DecisionHostModal host={openHost} {data} endpoints={endpointsQuery.data ?? []} {focusKey} onClose={closeHost} />
  {/if}
{/if}
