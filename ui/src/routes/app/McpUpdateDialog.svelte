<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import Button from '@/components/ui/Button.svelte'
  import Input from '@/components/ui/Input.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import WaitingMark from '@/components/ui/WaitingMark.svelte'
  import { errorMessage } from '@/lib/fetch-json'
  import { useIsAdmin, useSession } from '@/lib/session'
  import McpField from './McpField.svelte'
  import {
    lastRunFailed,
    previewUpdate,
    runActive,
    runDetail,
    runLabel,
    runOutcome,
    startUpdate,
    type McpServerRow,
    type UpdatePreview,
  } from './mcp'

  /** Update one installed package: what runs now, what it follows, what the
   *  newest version is, and what changes — then the update itself, which is
   *  the api's run (built or pulled while the current version keeps serving,
   *  switched, started, rolled back on its own if the new one will not
   *  start). The dialog only starts it and reads the row: close it, reload,
   *  come back by its link, and the row still says how far along it is.
   *
   *  THE DIALOG IS URL STATE (`/mcp/external?update=<name>`, Mcp.svelte).
   *  `server` is the live row, so the progress below follows the list's
   *  polling. */
  let { server: s, onClose }: { server: McpServerRow; onClose: () => void } = $props()

  const qc = useQueryClient()
  const sessionQuery = useSession()
  const isAdmin = $derived(useIsAdmin(sessionQuery.data))

  const source = $derived(s.package?.source ?? null)
  const upkeep = $derived(s.upkeep ?? null)
  const run = $derived(upkeep?.run ?? null)
  const active = $derived(runActive(run))
  /** Another branch, tag or commit to follow. Empty keeps what it follows. */
  let gitRef = $state('')
  let preview = $state<UpdatePreview | null>(null)
  let previewing = $state(false)
  let previewError = $state<string | null>(null)
  /** The ref the preview on screen was read with (null = what the server
   *  follows now): Update sends it only when it differs from that. */
  let previewedRef = $state<string | null>(null)
  let envValues = $state<Record<string, string>>({})
  let starting = $state(false)
  let startError = $state<string | null>(null)
  /** When this dialog started a run: its outcome is this dialog's answer. */
  let startedAt = $state<number | null>(null)

  const followsRef = $derived(source?.ref ?? '')
  const refChanged = $derived(!!source && !!previewedRef && previewedRef !== followsRef)
  const missingEnv = $derived((preview?.needsEnv ?? []).some((v) => v.isRequired && !(envValues[v.name] ?? '').trim()))

  const read = async () => {
    if (!isAdmin || previewing) return
    previewing = true
    previewError = null
    const ref = source ? gitRef.trim() || null : null
    try {
      preview = await previewUpdate(s.id, ref)
      previewedRef = ref
      envValues = {}
    } catch (e) {
      preview = null
      previewError = errorMessage(e)
    } finally {
      previewing = false
    }
  }

  // Read once an admin is looking and nothing is running; a run in flight is
  // the answer until it ends.
  let asked = false
  $effect(() => {
    if (asked || !isAdmin || active) return
    if (!upkeep?.updatable && !source) return
    asked = true
    void read()
  })

  const start = async () => {
    if (!preview || starting || missingEnv) return
    starting = true
    startError = null
    const env = Object.fromEntries(Object.entries(envValues).filter(([, v]) => v.trim()))
    try {
      const at = Date.now()
      await startUpdate(s.id, {
        ...(refChanged && previewedRef ? { ref: previewedRef } : {}),
        ...(Object.keys(env).length ? { env } : {}),
      })
      startedAt = at
      await qc.invalidateQueries({ queryKey: ['mcp-servers'] })
    } catch (e) {
      startError = errorMessage(e)
    } finally {
      starting = false
    }
  }

  /** A run this dialog has seen in flight — started here, or found running
   *  after a reload or from another tab: its outcome is this dialog's answer
   *  too, since the run is the api's and outlives the page. */
  let watched = $state<number | null>(null)
  $effect(() => {
    if (active && run && watched == null) watched = run.startedAt
  })
  const since = $derived(startedAt != null ? startedAt - 60_000 : watched)
  // The run this dialog followed, once it ends (allow for the api's clock).
  const outcome = $derived(since != null && run && run.startedAt >= since ? runOutcome(run) : null)
  const earlier = $derived(since == null ? lastRunFailed(upkeep) : null)

  const HOW: Record<string, string> = {
    'server.json': 'the package its server.json names',
    npm: 'a published npm package',
    pypi: 'a published PyPI package',
    dockerfile: 'its Dockerfile',
    node: 'a Node container built from source',
    python: 'a Python container built from source',
  }
  const howWord = (h: string) => HOW[h] ?? h

  const onEnter = (e: KeyboardEvent) => {
    if (e.key === 'Enter') {
      e.preventDefault()
      void read()
    }
  }

  const quiet = 'font-sans text-[13px] leading-5 text-muted'
  const fact = 'min-w-0 font-sans text-[13px] leading-5 text-fg'
</script>

{#snippet footer()}
  <div class="flex justify-end gap-2">
    {#if active || outcome}
      <Button size="sm" onclick={onClose}>{outcome ? 'Done' : 'Close'}</Button>
    {:else}
      <Button size="sm" variant="ghost" onclick={onClose}>Cancel</Button>
      {#if isAdmin && preview}
        <Button size="sm" disabled={starting || previewing || missingEnv || (preview.upToDate && !refChanged)} onclick={() => void start()}>
          {starting ? 'Starting' : preview.upToDate && !refChanged ? 'Up to date' : `Update to ${preview.to}`}
        </Button>
      {/if}
    {/if}
  </div>
{/snippet}

<Modal open {onClose} title={`Update ${s.label}`} {footer} width="max-w-lg">
  <div class="space-y-5">
    {#if sessionQuery.data && !isAdmin}
      <p class={quiet}>Updating a tool server changes the code it runs on this deployment, so only an admin can do it. Send this link to an admin.</p>
    {:else}
      <dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-4 gap-y-2">
        <dt class={quiet}>Running</dt>
        <dd class={`${fact} font-mono text-xs`}>{upkeep?.current ?? s.package?.version ?? s.package?.identifier ?? '—'}</dd>
        {#if upkeep?.tracks}
          <dt class={quiet}>Follows</dt>
          <dd class={fact}>
            {#if source}
              <a href={source.url} target="_blank" rel="noreferrer" class="underline decoration-line underline-offset-4 hover:decoration-fg">{upkeep.tracks}</a>
            {:else}
              {upkeep.tracks}
            {/if}
          </dd>
        {/if}
      </dl>

      {#if active && run}
        <!-- The run is the api's: this reads it from the row, so closing the
             dialog (or the tab) changes nothing. -->
        <div class="space-y-2 rounded-md border border-line p-4" role="status">
          <div class="flex items-center gap-2 font-sans text-sm font-medium text-fg">
            <WaitingMark site="mcp/update" size={12} />{runLabel(run)} to {run.target}
          </div>
          <p class={quiet}>{runDetail(run)}</p>
          <p class={quiet}>You can close this. The update carries on, and the server's card says when it is done.</p>
        </div>
      {:else if outcome}
        <p class={outcome.failed ? 'font-sans text-[13px] leading-5 text-danger' : 'font-sans text-[13px] leading-5 text-fg'} role="status">{outcome.text}</p>
      {:else}
        {#if earlier}
          <p class="font-sans text-[13px] leading-5 text-danger">Last time: {earlier}</p>
        {/if}
        {#if !upkeep?.updatable && upkeep?.why}
          <p class={quiet}>{upkeep.why}</p>
        {/if}

        {#if source}
          <McpField
            label="Follow instead"
            for="mcp-update-ref"
            hint={`A branch or tag to follow from now on, or a commit to pin. Leave it empty to keep following ${followsRef || 'the default branch'}.`}
          >
            <div class="flex items-center gap-2">
              <Input
                id="mcp-update-ref"
                size="sm"
                value={gitRef}
                oninput={(e) => (gitRef = e.currentTarget.value)}
                onkeydown={onEnter}
                placeholder={followsRef || 'default branch'}
                class="w-64 font-mono"
                disabled={previewing || starting}
              />
              <Button size="sm" variant="ghost" disabled={previewing || starting || (gitRef.trim() || null) === previewedRef} onclick={() => void read()}>
                Check
              </Button>
            </div>
          </McpField>
        {/if}

        {#if previewing}
          <div class="flex items-center gap-2 {quiet}">
            <WaitingMark site="mcp/repo" size={12} />
            {source ? 'Reading the repository. This takes a few seconds.' : 'Asking the registry for its newest version.'}
          </div>
        {:else if previewError}
          <div class="whitespace-pre-wrap font-sans text-[13px] leading-5 text-danger" role="alert">{previewError}</div>
        {:else if preview}
          <div class="space-y-3 rounded-md border border-line p-4">
            {#if preview.upToDate && !refChanged}
              <p class={fact}>{preview.from} is the newest. Nothing to update.</p>
            {:else}
              <p class={fact}>
                <span class="font-mono text-xs">{preview.from}</span> → <span class="font-mono text-xs">{preview.to}</span>
                {#if preview.compareUrl}
                  <a href={preview.compareUrl} target="_blank" rel="noreferrer" class="ml-2 text-muted underline decoration-line underline-offset-4 hover:text-fg">See what changed</a>
                {/if}
              </p>
              {#if refChanged}
                <p class={quiet}>From now on it follows {preview.tracks}.</p>
              {/if}
            {/if}
            {#if preview.howChanged}
              <p class="font-sans text-[13px] leading-5 text-warning">
                This version runs differently: {howWord(preview.howChanged.from)} before, {howWord(preview.howChanged.to)} now.
              </p>
            {/if}
            {#if preview.notes.length > 0}
              <ul class="list-disc space-y-1 pl-5 font-sans text-xs leading-4 text-muted">
                {#each preview.notes as n, i (i)}<li>{n}</li>{/each}
              </ul>
            {/if}
          </div>

          {#if preview.needsEnv.length > 0 && !(preview.upToDate && !refChanged)}
            <div class="space-y-4">
              <p class={quiet}>The new version asks for settings this server does not have yet. They are stored encrypted and given only to its container.</p>
              {#each preview.needsEnv as v (v.name)}
                <McpField label={v.name} for={`update-env-${v.name}`} required={v.isRequired} hint={v.description ?? null}>
                  <Input
                    id={`update-env-${v.name}`}
                    size="sm"
                    type={v.isSecret ? 'password' : 'text'}
                    value={envValues[v.name] ?? ''}
                    oninput={(e) => (envValues = { ...envValues, [v.name]: e.currentTarget.value })}
                    autocomplete="off"
                  />
                </McpField>
              {/each}
            </div>
          {/if}

          {#if !(preview.upToDate && !refChanged)}
            <p class={quiet}>
              The new version is {s.package?.build || source?.how === 'dockerfile' || source?.how === 'node' || source?.how === 'python' ? 'built' : 'fetched'} while
              the current one keeps serving. If it does not start, the current one comes back on its own.
            </p>
          {/if}
        {/if}
        {#if startError}<div class="whitespace-pre-wrap font-sans text-[13px] leading-5 text-danger" role="alert">{startError}</div>{/if}
      {/if}
    {/if}
  </div>
</Modal>
