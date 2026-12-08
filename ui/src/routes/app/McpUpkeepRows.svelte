<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import Button from '@/components/ui/Button.svelte'
  import Toggle from '@/components/ui/Toggle.svelte'
  import WaitingMark from '@/components/ui/WaitingMark.svelte'
  import { cn } from '@/lib/cn'
  import { relativeTime } from '@/lib/fleet'
  import { checkNow, rebuild, rollBack, type ActionAnswer } from './mcp-upkeep-actions'
  import {
    checkedAgo,
    lastRunFailed,
    patchServer,
    runActive,
    runDetail,
    runLabel,
    updateAvailable,
    type McpServerRow,
  } from './mcp'

  /** A package server's version rows in the Manage dialog (inside its `<dl>`):
   *  what runs and what it follows, whether a newer version exists and when
   *  that was last asked, the version a roll back returns to, and whether
   *  updates apply themselves. Admins get the actions; the run itself is the
   *  api's, read from the row. */
  let {
    server: s,
    admin,
    onUpdate,
    onConfigure,
  }: {
    server: McpServerRow
    admin: boolean
    /** Open the update dialog (the Manage dialog closes first). */
    onUpdate: () => void
    onConfigure: () => void
  } = $props()

  const qc = useQueryClient()
  const u = $derived(s.upkeep ?? null)
  const source = $derived(s.package?.source ?? null)
  const run = $derived(u?.run ?? null)
  const next = $derived(updateAvailable(u))
  const failedLast = $derived(lastRunFailed(u))
  let checking = $state(false)
  let answer = $state<ActionAnswer | null>(null)

  const refresh = () => qc.invalidateQueries({ queryKey: ['mcp-servers'] })
  const act = async (f: () => Promise<ActionAnswer | null>) => {
    const out = await f()
    if (out) answer = out
    await refresh()
  }
  const check = () => {
    checking = true
    answer = null
    void act(() => checkNow(s)).finally(() => (checking = false))
  }
  const setAuto = async (on: boolean) => {
    answer = null
    const e = await patchServer(s.id, { autoUpdate: on })
    if (e) answer = { note: null, error: e }
    await refresh()
  }

  const fact = 'min-w-0 font-sans text-[13px] leading-5 text-fg'
  const quiet = 'font-sans text-[13px] leading-5 text-muted'
</script>

{#if u}
  <dt class={quiet}>Version</dt>
  <dd class={fact}>
    <span class="font-mono text-xs">{u.current}</span>
    <p class={cn('mt-0.5', quiet)}>
      Follows
      {#if source}
        <a href={source.url} target="_blank" rel="noreferrer" class="underline decoration-line underline-offset-4 hover:text-fg">{u.tracks}</a>
      {:else}
        {u.tracks}
      {/if}
    </p>
  </dd>

  <dt class={quiet}>Updates</dt>
  <dd class={fact}>
    {#if runActive(run)}
      <span class="flex items-center gap-2"><WaitingMark site="mcp/search" size={12} />{runLabel(run)} to {run.target}</span>
      <p class={cn('mt-0.5', quiet)}>{runDetail(run)}</p>
    {:else}
      <span class="flex flex-wrap items-center gap-x-3 gap-y-1">
        {#if next}
          <span>{next.label} is available</span>
          {#if admin}<Button variant="link" size="xs" onclick={onUpdate}>Update</Button>{/if}
          {#if next.compareUrl}
            <a href={next.compareUrl} target="_blank" rel="noreferrer" class="text-muted underline decoration-line underline-offset-4 hover:text-fg">See what changed</a>
          {/if}
        {:else if !u.updatable}
          <span class="text-muted">{u.why ?? 'This server has no updates to follow.'}</span>
          {#if admin && source}<Button variant="link" size="xs" onclick={onUpdate}>Change version</Button>{/if}
        {:else}
          <span>Up to date</span>
        {/if}
      </span>
      {#if u.updatable}
        <p class={cn('mt-0.5 flex items-center gap-3', quiet)}>
          <span title={u.check?.checkedAt ? new Date(u.check.checkedAt).toLocaleString() : undefined}>{checkedAgo(u, relativeTime) ?? 'Not checked yet'}</span>
          {#if admin}
            <Button variant="link" size="xs" class="gap-1.5" onclick={check} disabled={checking} title="Ask where this server comes from for its newest version">
              {#if checking}<WaitingMark site="mcp/search" size={12} />{/if}
              Check now
            </Button>
          {/if}
        </p>
        {#if u.check?.error}<p class="mt-0.5 font-sans text-[13px] leading-5 text-warning">The last check failed: {u.check.error}</p>{/if}
      {/if}
      {#if failedLast}<p class="mt-0.5 font-sans text-[13px] leading-5 text-danger">{failedLast}</p>{/if}
    {/if}
    {#if answer?.note}<p class={cn('mt-0.5', quiet)} role="status">{answer.note}</p>{/if}
    {#if answer?.error}<p class="mt-0.5 font-sans text-[13px] leading-5 text-danger" role="alert">{answer.error}</p>{/if}
  </dd>

  {#if u.previous && !runActive(run)}
    <dt class={quiet}>Previous</dt>
    <dd class={cn(fact, 'flex items-center gap-3')}>
      <span class="font-mono text-xs">{u.previous}</span>
      {#if admin}<Button variant="link" size="xs" onclick={() => void act(() => rollBack(s))}>Roll back</Button>{/if}
    </dd>
  {/if}

  {#if admin}
    <dt class={quiet}>Maintenance</dt>
    <dd class={cn(fact, 'space-y-1.5')}>
      {#if u.updatable}
        <span class="flex items-center gap-3">
          <Toggle checked={u.autoUpdate} onChange={(on) => void setAuto(on)} title="Apply each new version as the update check finds it" />
          <span class={quiet}>Update automatically. A version that does not start is rolled back and not tried again.</span>
        </span>
      {/if}
      <span class="flex flex-wrap items-center gap-x-3">
        <Button variant="link" size="xs" onclick={onConfigure}>Settings</Button>
        {#if u.canRebuild && !runActive(run)}
          <Button variant="link" size="xs" onclick={() => void act(() => rebuild(s))}>{s.pkgStatus === 'error' ? 'Retry' : s.package?.build ? 'Rebuild image' : 'Fetch again'}</Button>
        {/if}
      </span>
    </dd>
  {/if}
{/if}
