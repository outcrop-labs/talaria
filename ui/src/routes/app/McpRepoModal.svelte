<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import Button from '@/components/ui/Button.svelte'
  import CopyButton from '@/components/ui/CopyButton.svelte'
  import Input from '@/components/ui/Input.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import WaitingMark from '@/components/ui/WaitingMark.svelte'
  import { errorMessage } from '@/lib/fetch-json'
  import { useIsAdmin, useSession } from '@/lib/session'
  import McpCredentialsModal from './McpCredentialsModal.svelte'
  import McpField from './McpField.svelte'
  import McpInstallDialog from './McpInstallDialog.svelte'
  import McpServerMark from './McpServerMark.svelte'
  import { openServerDialog } from './mcp-dialogs'
  import {
    installLibraryServer,
    readsWithoutAsking,
    repoFoundLine,
    repoInstallLink,
    resolveRepo,
    useMcpServers,
    type InstallOpts,
    type InstallOutcome,
    type LibraryServerRow,
    type McpServerRow,
    type RepoResolution,
  } from './mcp'

  /** Install from a repository: paste a repository link (GitHub or any https
   *  git host, a monorepo's `/tree/<ref>/<path>` included), and the api reads
   *  it at one commit and says how its server runs — the repository's own
   *  server.json, a published package that points back to it, its
   *  Dockerfile, or a container Talaria builds for a Node or Python project.
   *  Continue hands that catalog-shaped entry to the same install dialog the
   *  marketplace uses, so credentials, run flags and the third-party-code
   *  acknowledgement are asked exactly once, the same way.
   *
   *  THE DIALOG IS URL STATE (`/mcp?install=<url>&ref=<ref>`, Mcp.svelte):
   *  `url`/`ref` seed the fields and, when a link arrives with a repository
   *  on a well-known host, it is read at once. A link to any other host waits
   *  for Read repository: reading makes this server fetch that address, and
   *  a shared link should not do that unasked. `onResolved` writes what was
   *  read back to the URL, so the address bar is always the share link. */
  let {
    url: initialUrl,
    gitRef: initialRef,
    onClose,
    onResolved,
  }: {
    url: string
    gitRef: string | null
    onClose: () => void
    onResolved: (url: string, ref: string | null) => void
  } = $props()

  const qc = useQueryClient()
  const sessionQuery = useSession()
  const isAdmin = $derived(useIsAdmin(sessionQuery.data))
  const existingQuery = useMcpServers()

  // svelte-ignore state_referenced_locally -- reason: the fields are seeded once from the link that opened the dialog; later edits are the person's
  let url = $state(initialUrl)
  // svelte-ignore state_referenced_locally -- reason: as above
  let gitRef = $state(initialRef ?? '')
  // svelte-ignore state_referenced_locally -- reason: as above — a link naming a ref opens with it showing
  let advancedOpen = $state(!!initialRef)
  // svelte-ignore state_referenced_locally -- reason: only the link that OPENED the dialog is read unasked; a repository typed later waits for the button
  const openedWith = initialUrl.trim()
  let resolving = $state(false)
  let error = $state<string | null>(null)
  let found = $state<RepoResolution | null>(null)
  /** Which way to install: -1 = what the api recommends, else an
   *  alternative's index (a published package it could not verify). */
  let choice = $state(-1)
  /** What the person asked for when `found` was read — the share link
   *  carries their words (a monorepo folder link included), not the api's
   *  normalized repository URL. */
  let asked = $state<{ url: string; ref: string | null } | null>(null)
  let installing = $state(false)
  let busy = $state(false)
  let outcome = $state<InstallOutcome | null>(null)
  let credentialsFor = $state<McpServerRow | null>(null)

  const resolve = async () => {
    const u = url.trim()
    if (!u || resolving) return
    resolving = true
    error = null
    found = null
    choice = -1
    outcome = null
    try {
      const ref = gitRef.trim() || null
      found = await resolveRepo(u, gitRef)
      asked = { url: u, ref }
      onResolved(u, ref)
    } catch (e) {
      error = errorMessage(e)
    } finally {
      resolving = false
    }
  }

  // A link that names a repository on a well-known host is read once, as soon
  // as the session says an admin is looking (the read is admin-only; anyone
  // else gets the note below instead of a refusal).
  let autoResolved = false
  $effect(() => {
    if (autoResolved || !isAdmin || !openedWith || !readsWithoutAsking(openedWith)) return
    autoResolved = true
    void resolve()
  })
  // An edit after a read makes the read stale: Continue would install the
  // repository the fields no longer name.
  const edited = () => {
    found = null
    asked = null
  }

  /** The entry the person is installing: the recommended one, or the
   *  alternative they picked. */
  const chosen = $derived.by((): (LibraryServerRow & { verified?: boolean }) | null => {
    if (!found) return null
    return choice >= 0 ? (found.alternatives?.[choice]?.entry ?? found.entry) : found.entry
  })
  /** Why the chosen package needs a second acknowledgement, if it does. */
  const unverified = $derived.by((): string | null => {
    if (!found || !chosen) return null
    if (choice >= 0) return found.alternatives?.[choice]?.warning ?? null
    return chosen.verified === false
      ? 'Nothing proves this package was published from this repository: its registry page names the repository, and anyone publishing a package can write that.'
      : null
  })

  // Installed already: the api answers with the server installed from the
  // same repository and folder (whatever commit), and a second install of it
  // is an update. A hosted entry is matched by its endpoint.
  const already = $derived.by((): { name: string; label: string; current: string | null } | undefined => {
    if (!found) return undefined
    if (found.installed) return { name: found.installed.name, label: found.installed.label, current: found.installed.current }
    const e = found.entry
    const rows = existingQuery.data ?? []
    const row = e.package ? rows.find((s) => s.package?.identifier === e.package!.identifier) : rows.find((s) => !s.package && s.url === e.url)
    return row ? { name: row.name, label: row.label, current: row.upkeep?.current ?? null } : undefined
  })

  const register = async (opts: InstallOpts) => {
    if (!found || !chosen) return
    busy = true
    error = null
    try {
      const out = await installLibraryServer(chosen, opts)
      installing = false
      outcome = out
      await qc.invalidateQueries({ queryKey: ['mcp-servers'] })
      // A server that answered 401 asks for its key now, not after someone
      // finds the card.
      if (out.needsCredentials) {
        const fresh = (await qc.fetchQuery<McpServerRow[]>({ queryKey: ['mcp-servers'] })).find((s) => s.id === out.serverId)
        if (fresh) credentialsFor = fresh
      }
    } catch (e) {
      error = errorMessage(e)
    } finally {
      busy = false
    }
  }

  // Packages and servers declaring credentials get the install dialog; a
  // hosted endpoint asking for nothing installs in one step, as in the
  // marketplace.
  const proceed = () => {
    if (!found || !chosen) return
    const e = chosen
    if (e.package || e.requiredHeaders.length > 0) installing = true
    else void register({})
  }

  const outcomeLine = (o: InstallOutcome, r: RepoResolution): { text: string; tone: 'muted' | 'danger' } => {
    if (o.building) {
      return {
        text: `Building the image from ${r.repo.url}@${r.repo.sha.slice(0, 7)} on this instance. This can take a few minutes; tools appear on the card when it is done.`,
        tone: 'muted',
      }
    }
    if (o.needsOauthApp) return { text: 'Installed. It signs in with OAuth: set up its OAuth app from its card, then connect.', tone: 'muted' }
    if (o.needsConnect) return { text: 'Installed. It signs in with OAuth: connect the org account from its card.', tone: 'muted' }
    if (o.needsCredentials) return { text: 'Installed. It asks for credentials before it lists its tools.', tone: 'muted' }
    if (o.discoveryError) return { text: `Installed, but listing its tools failed: ${o.discoveryError}`, tone: 'danger' }
    return { text: 'Installed, and its tools are listed on its card.', tone: 'muted' }
  }

  const onEnter = (e: KeyboardEvent) => {
    if (e.key === 'Enter') {
      e.preventDefault()
      void resolve()
    }
  }
</script>

{#snippet footer()}
  <div class="flex justify-end gap-2">
    {#if outcome}
      <Button size="sm" onclick={onClose}>Done</Button>
    {:else}
      <Button size="sm" variant="ghost" onclick={onClose}>Cancel</Button>
      {#if found}
        <Button size="sm" disabled={busy || !!already} onclick={proceed}>{busy ? 'Installing' : 'Continue'}</Button>
      {:else if isAdmin}
        <Button size="sm" disabled={resolving || !url.trim()} onclick={() => void resolve()}>{resolving ? 'Reading' : 'Read repository'}</Button>
      {/if}
    {/if}
  </div>
{/snippet}

<Modal open {onClose} title="Install from a repository" {footer} width="max-w-lg">
  <div class="space-y-5">
    {#if sessionQuery.data && !isAdmin}
      <!-- A shared link can land on anyone; only an admin may run third-party
           code on this deployment, so say who can, rather than a refusal. -->
      <p class="font-sans text-[13px] leading-5 text-muted">
        Installing a tool server from a repository runs its code on this deployment, so only an admin can do it. Send this link to an admin.
      </p>
      {#if url.trim()}
        <p class="break-all font-mono text-xs text-fg">{url}</p>
      {/if}
    {:else}
      <McpField
        label="Repository"
        for="mcp-repo-url"
        hint="A GitHub link, a monorepo folder (…/tree/main/src/server), owner/repo, or any https git repository."
      >
        <Input
          id="mcp-repo-url"
          size="sm"
          autofocus
          value={url}
          oninput={(e) => {
            url = e.currentTarget.value
            edited()
          }}
          onkeydown={onEnter}
          placeholder="https://github.com/owner/repo"
          class="font-mono"
          disabled={resolving || busy || !!outcome}
        />
      </McpField>
      <details class="group" bind:open={advancedOpen}>
        <summary class="cursor-pointer list-none font-sans text-[13px] font-medium leading-5 text-muted transition-colors hover:text-fg">
          <span class="mr-1 inline-block transition-transform group-open:rotate-90">›</span>Advanced
        </summary>
        <div class="mt-3">
          <McpField label="Branch, tag or commit" for="mcp-repo-ref" hint="The default branch when empty. The install pins the commit it reads.">
            <Input
              id="mcp-repo-ref"
              size="sm"
              value={gitRef}
              oninput={(e) => {
                gitRef = e.currentTarget.value
                edited()
              }}
              onkeydown={onEnter}
              placeholder="main"
              class="w-64 font-mono"
              disabled={resolving || busy || !!outcome}
            />
          </McpField>
        </div>
      </details>

      {#if openedWith && !readsWithoutAsking(openedWith) && !found && !resolving && !error && url.trim() === openedWith}
        <p class="font-sans text-[13px] leading-5 text-muted">
          This link names a repository outside GitHub, GitLab, Bitbucket and Codeberg. Reading it makes this deployment fetch that address, so it waits for
          you to choose Read repository.
        </p>
      {/if}
      {#if resolving}
        <div class="flex items-center gap-2 font-sans text-[13px] leading-5 text-muted">
          <WaitingMark site="mcp/search" size={12} />
          Reading the repository. This takes a few seconds.
        </div>
      {/if}
      {#if error}<div class="whitespace-pre-wrap font-sans text-[13px] leading-5 text-danger" role="alert">{error}</div>{/if}

      {#if found}
        {@const e = found.entry}
        {@const r = found.repo}
        <div class="space-y-3 rounded-md border border-line p-4">
          <div class="flex items-center gap-3">
            <McpServerMark title={e.title} domain={e.domain} icon={e.icon} size={32} />
            <div class="min-w-0 flex-1">
              <div class="truncate font-sans text-sm font-medium text-fg">{e.title}</div>
              <div class="truncate font-mono text-xs text-muted" title={r.url}>
                {r.url}{r.path ? ` · ${r.path}` : ''} @ {r.sha.slice(0, 7)}
              </div>
            </div>
          </div>
          {#if e.description}<p class="font-sans text-[13px] leading-5 text-muted">{e.description}</p>{/if}
          <p class="font-sans text-[13px] leading-5 text-fg">{repoFoundLine(found)}</p>
          {#if r.notes.length > 0}
            <ul class="list-disc space-y-1 pl-5 font-sans text-xs leading-4 text-muted">
              {#each r.notes as n, i (i)}<li>{n}</li>{/each}
            </ul>
          {/if}
          {#if already && !outcome}
            <p class="font-sans text-[13px] leading-5 text-muted">
              Already installed as {already.label}{already.current ? `, running ${already.current}` : ''}.
              {#if isAdmin}
                <button type="button" class="text-fg underline decoration-line underline-offset-4 hover:decoration-fg" onclick={() => openServerDialog('update', already.name)}>
                  Update it
                </button>
              {/if}
            </p>
          {/if}
        </div>
        {#if (found.alternatives?.length ?? 0) > 0 && !already && !outcome}
          <!-- The recommended way first; an alternative says why it is not
               the default before anyone picks it. -->
          <fieldset class="space-y-2">
            <legend class="mb-1 font-sans text-[13px] font-medium leading-5 text-fg">Install it</legend>
            <label class="flex items-start gap-2 font-sans text-[13px] leading-5 text-fg">
              <input type="radio" name="mcp-repo-choice" checked={choice === -1} onchange={() => (choice = -1)} class="mt-1 accent-accent" />
              <span>{repoFoundLine(found)} (recommended)</span>
            </label>
            {#each found.alternatives ?? [] as alt, i (i)}
              <label class="flex items-start gap-2 font-sans text-[13px] leading-5 text-fg">
                <input type="radio" name="mcp-repo-choice" checked={choice === i} onchange={() => (choice = i)} class="mt-1 accent-accent" />
                <span>
                  {alt.label}
                  <span class="block text-xs leading-4 text-warning">{alt.warning}</span>
                </span>
              </label>
            {/each}
          </fieldset>
        {/if}
        {#if outcome}
          {@const line = outcomeLine(outcome, found)}
          <p class={line.tone === 'danger' ? 'font-sans text-[13px] leading-5 text-danger' : 'font-sans text-[13px] leading-5 text-fg'} role="status">{line.text}</p>
        {:else if asked}
          <div class="flex items-center gap-2 font-sans text-xs leading-4 text-muted">
            <span>Share install link</span>
            <CopyButton value={repoInstallLink(window.location.origin, asked.url, asked.ref)} title="Copy install link" />
          </div>
        {/if}
      {/if}
    {/if}
    {#if installing && found && chosen}
      <!-- HTTP is offered only for the repository's own Dockerfile, whose
           EXPOSE is what the port came from. -->
      <McpInstallDialog
        server={chosen}
        {busy}
        error={error}
        exposes={chosen.package?.build?.recipe === 'dockerfile' ? (found.repo.exposes ?? null) : null}
        {unverified}
        onCancel={() => {
          installing = false
          error = null
        }}
        onInstall={(opts) => void register(opts)}
      />
    {/if}
    {#if credentialsFor}
      <McpCredentialsModal server={credentialsFor} onClose={() => (credentialsFor = null)} />
    {/if}
  </div>
</Modal>
