<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsRowAction from '@/components/settings/SettingsRowAction.svelte'
  import SettingsRowMenu from '@/components/settings/SettingsRowMenu.svelte'
  import Chip from '@/components/ui/Chip.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import WaitingMark from '@/components/ui/WaitingMark.svelte'
  import { confirm } from '@/components/ui/confirm.svelte'
  import type { ContextMenuEntry } from '@/components/ui/context-menu.svelte'
  import { cn } from '@/lib/cn'
  import { delJson, errorMessage } from '@/lib/fetch-json'
  import { useSession } from '@/lib/session'
  import McpServerModal from './McpServerModal.svelte'
  import McpCredentialsModal from './McpCredentialsModal.svelte'
  import McpOauthAppSetup from './McpOauthAppSetup.svelte'
  import McpServerMark from './McpServerMark.svelte'
  import { openServerDialog } from './mcp-dialogs'
  import { checkNow, rebuild, rollBack, type ActionAnswer } from './mcp-upkeep-actions'
  import {
    STATUS_DOT,
    connectPopup,
    healthChecked,
    isInternalServer,
    lastRunFailed,
    patchServer,
    runActive,
    updateAvailable,
    serverDomain,
    ownMark,
    serverMarkDomains,
    serverStatus,
    staleAssignments,
    type McpServerRow,
  } from './mcp'

  /** One registered server as a row of the list: what it is, what it is for,
   *  how much it is used and its status. Clicking the row opens Manage: the
   *  tool list, the last check, the calls and the access table are one level
   *  down, in that dialog. Fix shows only when the status names something
   *  to fix (sign in, set credentials, check again). The status is
   *  `serverStatus`'s verdict over the row: lifecycle, then auth, then what
   *  the last discovery found. */
  let { server: s }: { server: McpServerRow } = $props()

  const qc = useQueryClient()
  const session = useSession()
  let error = $state<string | null>(null)
  let checking = $state(false)
  let manageOpen = $state(false)
  let credentialsOpen = $state(false)
  let oauthOpen = $state(false)
  /** What an upkeep action answered (a check's "2.3.0 is available"). */
  let note = $state<string | null>(null)
  const refresh = () => qc.invalidateQueries({ queryKey: ['mcp-servers'] })
  const admin = $derived(session.data?.role === 'admin')
  // Keeping a package current is an admin's: the routes refuse anyone else.
  const upkeep = $derived(s.package ? (s.upkeep ?? null) : null)
  const running = $derived(runActive(upkeep?.run))
  const next = $derived(updateAvailable(upkeep))
  const failedRun = $derived(lastRunFailed(upkeep))
  const act = async (f: () => Promise<ActionAnswer | null>) => {
    error = null
    note = null
    const out = await f()
    if (out?.error) error = out.error
    else if (out?.note) note = out.note
    await refresh()
  }

  const patch = async (body: unknown) => {
    error = null
    const e = await patchServer(s.id, body)
    if (e) error = e
    await refresh()
  }
  const ask = (body: unknown) => {
    checking = true
    void patch(body).finally(() => (checking = false))
  }

  const domain = $derived(serverDomain(s.url))
  // The provider an OAuth server signs in with is the one publisher domain a
  // registry row carries (the marketplace entry's own is not stored).
  const OwnMark = $derived(ownMark(s))
  const markDomains = $derived(serverMarkDomains(s))
  // The Workbench is granted by each agent's Developer Agent switch, not from
  // here. The api refuses assignment and access rows for it.
  const isWorkbench = $derived(s.name === 'workbench')
  const verdict = $derived(serverStatus(s))
  // Assignments whose tool subset names a tool the catalog no longer offers;
  // each agent's Tools section offers the one-click fix.
  const stale = $derived(staleAssignments(s.assignments, s.tools))

  const count = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`
  const agentsLine = $derived(
    isWorkbench
      ? 'Developer Agents'
      : s.allAgents || s.builtin
        ? 'Every agent'
        : s.assignments.length
          ? count(s.assignments.length, 'agent')
          : 'No agents yet',
  )
  const use = $derived(`${s.tools.length ? count(s.tools.length, 'tool') : 'No tools yet'} · ${agentsLine}`)

  // The one thing the row asks for, when its status asks for something. A
  // server the health pass does not ask (the deployment's own, a stdio
  // package) has no "check again" to offer. `name` is the kebab's item and
  // the Manage dialog's action, and `short` is the same action on the row's
  // button, where the row's own title already says whose it is.
  type Fix = { name: string; short: string; title?: string; run: () => void; inManage?: true }
  const fix = $derived.by((): Fix | null => {
    if (!s.enabled) return null
    if (verdict.action === 'connect') {
      return verdict.kind === 'reconnect'
        ? {
            name: 'Reconnect org account',
            short: 'Reconnect',
            title: 'The provider refused to refresh the org account. Sign in again so agents can use it',
            run: () => void connectPopup(s.id, 'org'),
          }
        : {
            name: 'Connect org account',
            short: 'Connect',
            title: 'This server signs in with OAuth. Connect the org account so agents can use it',
            run: () => void connectPopup(s.id, 'org'),
          }
    }
    if (verdict.action === 'set-credentials') {
      return { name: 'Set credentials', short: 'Set credentials', title: verdict.detail ?? undefined, run: () => (credentialsOpen = true) }
    }
    if (verdict.action === 'setup-oauth-app' && s.oauthMeta) {
      return { name: 'Set up OAuth app', short: 'Set up', title: verdict.detail ?? undefined, run: () => (oauthOpen = true) }
    }
    // A build or pull that failed has one way forward: try it again.
    if (verdict.kind === 'image-failed' && admin && upkeep?.canRebuild) {
      return {
        name: s.package?.build ? 'Retry the build' : 'Retry',
        short: 'Retry',
        title: verdict.detail ?? undefined,
        run: () => void act(() => rebuild(s)),
      }
    }
    if (healthChecked(s) && (verdict.kind === 'unreachable' || verdict.kind === 'error' || verdict.kind === 'untested')) {
      return {
        name: 'Check now',
        short: 'Check now',
        title: 'Ask the server again now: the handshake, its tool list, and whether the credentials still work',
        run: () => ask({ refreshTools: true }),
        inManage: true,
      }
    }
    return null
  })

  // Drops the org's OAuth tokens; the gateway answers for the server
  // in-house again and the carriers re-list on its notice, without a restart.
  const disconnectOrg = async () => {
    const ok = await confirm({
      title: 'Disconnect org account',
      message: `Disconnect the org's ${s.label} account? Within a few minutes, without a restart, agents that carry "${s.label}" can no longer use its tools: each call answers that the account isn't connected, until someone connects it again.`,
      confirmLabel: 'Disconnect',
      danger: true,
    })
    if (!ok) return
    error = null
    try {
      await delJson<{ ok: true; disconnected: boolean }>(`/api/mcp/servers/${s.id}/oauth`)
    } catch (e) {
      error = errorMessage(e)
    }
    await refresh()
  }

  const remove = async () => {
    const ok = await confirm({
      title: 'Remove tool server',
      message: `Remove "${s.label}" org-wide? Every agent that carries it loses it within about a minute, without a restart.`,
      confirmLabel: 'Remove',
    })
    if (!ok) return
    try {
      await delJson<{ ok: true }>(`/api/mcp/servers/${s.id}`)
    } catch (e) {
      error = errorMessage(e)
      return
    }
    await refresh()
  }

  // The Manage dialog offers what the kebab does. Its own "Check now" already
  // is that fix, and any other gives way to the dialog the fix opens.
  const manageFix = $derived.by((): Fix | undefined => {
    const fixing = fix
    if (!fixing || fixing.inManage) return undefined
    return {
      ...fixing,
      run: () => {
        manageOpen = false
        fixing.run()
      },
    }
  })

  const external = $derived(!isInternalServer(s))
  // The deployment's own servers are governed, never edited: Manage is all
  // their menu holds. What the row's state needs comes second, under its own
  // name, and an item of the same name further down gives way to it.
  const menu = (): ContextMenuEntry[] => {
    const fixing = fix
    const rest = s.builtin ? [] : settingsMenu()
    return [
      { label: 'Manage', onSelect: () => (manageOpen = true) },
      ...(fixing ? [{ label: fixing.name, disabled: checking, onSelect: fixing.run }] : []),
      ...rest.filter((item) => typeof item === 'string' || item.label !== fixing?.name),
    ]
  }
  // A package server's upkeep, admins only: the update the check found (or
  // a change of what a repository install follows), the check itself,
  // rebuild, roll back, its settings, and whether updates apply themselves.
  const upkeepMenu = (): ContextMenuEntry[] => {
    if (!admin || !s.package) return []
    const u = upkeep
    const source = s.package.source
    return [
      ...(next
        ? [{ label: `Update to ${next.label}`, disabled: running, onSelect: () => openServerDialog('update', s.name) }]
        : source
          ? [{ label: 'Change version', disabled: running, onSelect: () => openServerDialog('update', s.name) }]
          : []),
      ...(u?.updatable ? [{ label: 'Check for updates', disabled: running, onSelect: () => void act(() => checkNow(s)) }] : []),
      ...(u?.canRebuild && verdict.kind !== 'image-failed'
        ? [{ label: s.package.build ? 'Rebuild image' : 'Fetch again', disabled: running, onSelect: () => void act(() => rebuild(s)) }]
        : []),
      ...(u?.previous ? [{ label: `Roll back to ${u.previous}`, disabled: running, onSelect: () => void act(() => rollBack(s)) }] : []),
      { label: 'Settings', onSelect: () => openServerDialog('configure', s.name) },
      ...(u?.updatable ? [{ label: 'Update automatically', checked: u.autoUpdate, onSelect: () => void patch({ autoUpdate: !u.autoUpdate }) }] : []),
      'sep' as const,
    ]
  }
  const settingsMenu = (): ContextMenuEntry[] => [
    ...upkeepMenu(),
    ...(external && !s.package && s.authMode === 'org'
      ? [{ label: s.headerKeys?.length ? 'Edit credentials' : 'Set credentials', onSelect: () => (credentialsOpen = true) }]
      : []),
    ...(external && !s.package && s.authMode !== 'google'
      ? [{ label: 'Detect sign-in method again', onSelect: () => ask({ redetectAuth: true, refreshTools: true }) }]
      : []),
    ...(s.oauthEnabled && s.oauthMeta?.clientSet ? [{ label: 'OAuth app settings', onSelect: () => (oauthOpen = true) }] : []),
    { label: s.enabled ? 'Disable server' : 'Enable server', onSelect: () => void patch({ enabled: !s.enabled }) },
    // A Google Workspace MCP server's mode is the pack's.
    ...(s.authMode === 'google'
      ? []
      : [
          {
            label: s.authMode === 'org' ? 'Switch to per-user sign-in' : 'Switch to one org account',
            onSelect: () => void patch({ authMode: s.authMode === 'org' ? 'per-user' : 'org' }),
          },
        ]),
    ...(s.oauthEnabled && s.authMode === 'org' && s.orgConnected
      ? [{ label: 'Reconnect org account', onSelect: () => void connectPopup(s.id, 'org') }]
      : []),
    // The org's connection is the workspace's credential: admins only, and
    // the route refuses anyone else whatever this menu shows.
    ...(s.oauthEnabled && s.orgConnected && session.data?.role === 'admin'
      ? [{ label: 'Disconnect org account', danger: true, onSelect: () => void disconnectOrg() }]
      : []),
    'sep',
    { label: 'Remove server', danger: true, onSelect: () => void remove() },
  ]
</script>

{#snippet purpose()}
  <span class="block truncate">{s.description || domain}</span>
{/snippet}

<div data-mcp-server={s.name}>
  <!-- py-3: at this height ten servers end on the first screen, as the roster's list does. -->
  <SettingsRow
    label={s.label}
    hint={s.description || domain ? purpose : undefined}
    onOpen={() => (manageOpen = true)}
    openLabel={`Manage ${s.label}`}
    class={cn('py-3', (!s.enabled || s.appOff) && 'opacity-60')}
  >
    {#snippet lead()}
      {#if OwnMark}
        {@const Mark = OwnMark}
        <McpServerMark title={s.label}><Mark size={16} /></McpServerMark>
      {:else}
        <McpServerMark title={s.label} domain={markDomains} />
      {/if}
    {/snippet}
    {#snippet meta()}
      <!-- -my-px: a 22px chip must not make its row 2px taller than a row without one. -->
      {#if s.appSlug}
        <Chip class="-my-px" title={`Published by the "${s.appSlug}" app. Its tools run inside this deployment, and it follows the app on the Apps page.`}>App</Chip>
      {:else if s.package}
        <Chip class="-my-px" title={`Runs as a hardened container from a ${s.package.kind.toUpperCase()} package. One org credential, sealed at rest and spoken only to the container.`}>
          Package
        </Chip>
      {/if}
      {#if s.authMode === 'google'}
        <Chip
          class="-my-px"
          tone="warn"
          title="Google Workspace MCP, Developer Preview (Organization, General). Each agent acts with its own Google account. Read-only tools run, and every other call waits for a person to approve it."
        >
          Google preview
        </Chip>
      {/if}
      <!-- Where the status already reads "Each person signs in", the chip would say it twice. -->
      {#if s.authMode === 'per-user' && !s.builtin && verdict.kind !== 'per-user'}
        <Chip class="-my-px" title="Each person connects their own account. Until they do, their assistant is told where to connect.">Per user</Chip>
      {/if}
      {#if stale.length && s.enabled}
        <Chip class="-my-px" tone="warn" title={`${count(stale.length, 'agent')} named tools this server no longer offers. Manage shows which.`}>Tools changed</Chip>
      {/if}
      {#if next}
        <Chip class="-my-px" tone="accent" title={`${next.label} is available. It runs ${upkeep?.current} and follows ${upkeep?.tracks}.`}>Update available</Chip>
      {:else if failedRun && !running}
        <Chip class="-my-px" tone="warn" title={failedRun}>Update failed</Chip>
      {/if}
    {/snippet}
    {#snippet status()}
      <!-- A fixed width, so the dot after it starts at one place down the list. -->
      <span class="hidden w-40 truncate lg:block">{use}</span>
      <span class="flex items-center gap-2" title={verdict.detail ?? undefined}>
        {#if checking}
          <WaitingMark site="mcp/server-refresh" size={12} />Checking
        {:else}
          <StatusDot status={STATUS_DOT[verdict.tone]} />{verdict.label}
        {/if}
      </span>
    {/snippet}

    {#if fix}
      <SettingsRowAction label={`${fix.name}: ${s.label}`} title={fix.title} disabled={checking} onclick={fix.run}>{fix.short}</SettingsRowAction>
    {:else if next && admin}
      <SettingsRowAction label={`Update ${s.label} to ${next.label}`} title={`${next.label} is available`} onclick={() => openServerDialog('update', s.name)}>
        Update
      </SettingsRowAction>
    {/if}
    <SettingsRowMenu label={`Actions for ${s.label}`} items={menu} />
  </SettingsRow>
  {#if error}<div class="px-5 pb-4 font-sans text-[13px] leading-5 text-danger" role="alert">{error}</div>{/if}
  {#if note && !error}<div class="px-5 pb-4 font-sans text-[13px] leading-5 text-muted" role="status">{note}</div>{/if}

  {#if manageOpen}
    <McpServerModal
      server={s}
      fix={manageFix}
      onClose={() => (manageOpen = false)}
      onRemove={s.builtin ? undefined : () => void remove()}
      onUpdate={() => {
        manageOpen = false
        openServerDialog('update', s.name)
      }}
      onConfigure={() => {
        manageOpen = false
        openServerDialog('configure', s.name)
      }}
    />
  {/if}
  {#if credentialsOpen}<McpCredentialsModal server={s} onClose={() => (credentialsOpen = false)} />{/if}
  {#if oauthOpen && s.oauthMeta}
    <McpOauthAppSetup
      serverId={s.id}
      serverLabel={s.label}
      meta={s.oauthMeta}
      onSaved={() => {
        oauthOpen = false
        void refresh()
      }}
      onClose={() => (oauthOpen = false)}
    />
  {/if}
</div>
