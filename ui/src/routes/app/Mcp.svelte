<script lang="ts">
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsPage from '@/components/settings/SettingsPage.svelte'
  import { useQueryClient } from '@tanstack/svelte-query'
  import { searchParams } from 'sv-router'
  import Button from '@/components/ui/Button.svelte'
  import EmptyState from '@/components/ui/EmptyState.svelte'
  import QueryState from '@/components/ui/QueryState.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import { fly } from '@/lib/motion'
  import { navigate, route } from '@/router'
  import { isUnder, tabFromPath } from '@/lib/route-tabs'
  import { useIsAdmin, useSession } from '@/lib/session'
  import { MCP_TABS } from '@/lib/settings-nav'
  import McpAddServerModal from './McpAddServerModal.svelte'
  import McpConfigureDialog from './McpConfigureDialog.svelte'
  import McpUpdateDialog from './McpUpdateDialog.svelte'
  import { closeServerDialog } from './mcp-dialogs'
  import McpMarketplaceModal from './McpMarketplaceModal.svelte'
  import McpRepoModal from './McpRepoModal.svelte'
  import McpServerCard from './McpServerCard.svelte'
  import { isInternalServer, useMcpServers } from './mcp'

  // Manage → MCP: the org's MCP servers in one registry. Register a server
  // once; decide which agents carry it (optionally a tool subset per agent) and
  // which people may exercise it through agents acting for them (optionally
  // their own tool subset). Per-user servers act with each person's CONNECTED
  // ACCOUNT (Settings → Connections). Enforcement lives in the MCP gateway,
  // not in agent configs.
  // Two populations with different rules, and mixing them made one list where
  // half the rows could be repointed and half could not. Internal servers are
  // this deployment's own — you govern access; external ones are third-party
  // endpoints someone registered, and only those can be added or removed.
  //
  // THE URL IS THE TAB: /mcp (built-in) and /mcp/external.
  //
  // The second tab stays "External", not "Connected": it lists servers that
  // are registered but unreachable or waiting for a sign-in, and "Connected"
  // is also one of the words a row's status uses.
  type McpTab = (typeof MCP_TABS)[number]['id']
  const tab = $derived(tabFromPath(route.pathname, '/mcp', MCP_TABS.map((t) => t.id), 'internal'))
  const goTab = (id: McpTab) => {
    if (id === 'internal') void navigate('/mcp')
    else void navigate('/mcp/:tab', { params: { tab: 'external' } })
  }

  const qc = useQueryClient()
  const serversQuery = useMcpServers()
  const sessionQuery = useSession()
  const isAdmin = $derived(useIsAdmin(sessionQuery.data))
  let adding = $state<null | 'marketplace' | 'custom'>(null)

  // INSTALL FROM A REPOSITORY IS A LINK: /mcp?install=<repository>&ref=<ref>
  // opens "Install from a repository" with the repository filled in and read
  // (McpRepoModal) — so a server can be handed to an admin as one URL. The
  // dialog is open exactly while `install` is in the URL (UI-CONVENTIONS,
  // "Deep links"): the button writes the param, closing removes it, and a
  // read writes back what was read, so the address bar is the share link.
  // It lives on the external tab, where the installed server will appear; a
  // link to /mcp is healed there with a REPLACE.
  const param = (k: string): string | null => {
    const v = searchParams.get(k)
    return v == null ? null : String(v)
  }
  const install = $derived(param('install'))
  const installRef = $derived(param('ref') || null)
  const openRepo = (url: string, ref: string | null, replace = false) => {
    const search: Record<string, string> = { install: url }
    if (ref) search.ref = ref
    void navigate('/mcp/:tab', { params: { tab: 'external' }, search, replace })
  }
  const closeRepo = () => void navigate('/mcp/:tab', { params: { tab: 'external' } })
  $effect(() => {
    if (install != null && tab !== 'external' && isUnder(route.pathname, '/mcp')) openRepo(install, installRef, true)
  })

  // UPDATE AND SETTINGS ARE LINKS TOO: /mcp/external?update=<name> and
  // ?configure=<name> (mcp-dialogs.ts). A package server lists on the
  // external tab, so a link that lands on /mcp is healed there, and one that
  // names no server (removed, renamed) drops its param — both REPLACEs.
  const updateName = $derived(param('update'))
  const configureName = $derived(param('configure'))
  const named = (name: string | null) => (name == null ? undefined : serversQuery.data?.find((s) => s.name === name))
  const updating = $derived(named(updateName))
  const configuring = $derived(named(configureName))
  $effect(() => {
    const kind = updateName != null ? 'update' : configureName != null ? 'configure' : null
    if (!kind || !isUnder(route.pathname, '/mcp')) return
    const name = (kind === 'update' ? updateName : configureName) as string
    if (tab !== 'external') {
      void navigate('/mcp/:tab', { params: { tab: 'external' }, search: { [kind]: name }, replace: true })
      return
    }
    if (serversQuery.data && !named(name)) void navigate('/mcp/:tab', { params: { tab: 'external' }, replace: true })
  })
</script>

<!-- The OAuth popup announces completion — refresh connection states live. -->
<svelte:window
  onmessage={(e) => {
    if (e.origin === window.location.origin && (e.data as { type?: string })?.type === 'talaria:mcp-oauth-done') {
      void qc.invalidateQueries({ queryKey: ['mcp-servers'] })
    }
  }}
/>

<SettingsPage
  title="Tools"
  blurb="What your agents can call, served by Model Context Protocol (MCP) servers."
  tabs={MCP_TABS}
  {tab}
  onTab={goTab}
>
      {#snippet actions()}
        <!-- Adding only ever means adding an EXTERNAL server: the internal ones
             arrive with the deployment and cannot be registered by hand. -->
        {#if tab === 'external'}
          <Button size="sm" variant="ghost" onclick={() => (adding = 'custom')}>Custom server</Button>
          <!-- A repository install runs third-party code on this deployment:
               admins only, as the api's package install is. -->
          {#if isAdmin}<Button size="sm" variant="ghost" onclick={() => openRepo('', null)}>From a repository</Button>{/if}
          <Button size="sm" onclick={() => (adding = 'marketplace')}>Browse marketplace</Button>
        {/if}
      {/snippet}

    <!-- EMPTY is asked per TAB rather than of the registry: a deployment with
         only its own toolkit is not an empty registry, but the external tab is
         genuinely empty and should say so — and say the useful thing, which is
         how to add one. -->
    {#key tab}
    <div in:fly={{ y: 6, duration: 200 }}>
      <QueryState
        query={serversQuery}
        errorTitle="Could not load your tool servers"
        isEmpty={(rows) => rows.filter((s) => isInternalServer(s) === (tab === 'internal')).length === 0}
      >
        {#snippet skeleton()}
          <SettingsGroup>
            <div class="px-5 py-4"><SkeletonRows rows={4} /></div>
          </SettingsGroup>
        {/snippet}
        {#snippet empty()}
          {#if tab === 'external'}
            <EmptyState
              icon="⌁"
              title="No servers added yet"
              hint="Add a tool server from the marketplace, or your own by its address."
            >
              {#snippet action()}
                <Button size="sm" variant="outline" onclick={() => (adding = 'marketplace')}>Browse marketplace</Button>
              {/snippet}
            </EmptyState>
          {:else}
            <!-- Reachable only if the toolkit row failed to seed, which is a
                 real fault rather than a normal state — so it does not offer an
                 action it cannot deliver. -->
            <EmptyState
              icon="⌁"
              title="Built-in tools are unavailable"
              hint="Talaria's own tools should always be listed here. If this lasts, check the app logs."
            />
          {/if}
        {/snippet}
        {#snippet children(servers)}
          <div class="space-y-3">
            <p class="font-sans text-[13px] leading-5 text-muted">
              {tab === 'internal'
                ? 'Tools that come with Talaria, where every agent has them and you choose who may use each one.'
                : 'Tool servers from other companies or your own, each opening to the agents and people who use it.'}
            </p>
            <SettingsGroup>
              {#each servers.filter((s) => isInternalServer(s) === (tab === 'internal')) as s (s.id)}
                <McpServerCard server={s} />
              {/each}
            </SettingsGroup>
          </div>
        {/snippet}
      </QueryState>
    </div>
    {/key}

    {#if adding === 'marketplace'}<McpMarketplaceModal onClose={() => (adding = null)} onCustom={() => (adding = 'custom')} />{/if}
    {#if adding === 'custom'}<McpAddServerModal onClose={() => (adding = null)} />{/if}
    {#if install != null && tab === 'external'}
      <McpRepoModal url={install} gitRef={installRef} onClose={closeRepo} onResolved={(url, ref) => openRepo(url, ref, true)} />
    {/if}
    {#if updating && tab === 'external'}
      {#key updating.id}<McpUpdateDialog server={updating} onClose={closeServerDialog} />{/key}
    {/if}
    {#if configuring && tab === 'external'}
      {#key configuring.id}<McpConfigureDialog server={configuring} onClose={closeServerDialog} />{/key}
    {/if}
</SettingsPage>
