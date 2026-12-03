<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import Button from '@/components/ui/Button.svelte'
  import Chip from '@/components/ui/Chip.svelte'
  import Input from '@/components/ui/Input.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import { useIsAdmin, useSession } from '@/lib/session'
  import McpField from './McpField.svelte'
  import McpHeaderRows from './McpHeaderRows.svelte'
  import {
    composeHeaders,
    envMerge,
    envNameOk,
    headerFields,
    patchServer,
    type HeaderField,
    type HeaderRow,
    type McpServerRow,
  } from './mcp'

  /** A package's settings after install: its environment variables (the
   *  credentials and options its container reads) and the values of the run
   *  flags it declares. Stored variables show by NAME only — values are
   *  sealed and never leave the api — so the form writes a merge: set these,
   *  clear those, keep the rest. Saving restarts the server with them, then
   *  asks it for its tools, so the answer is on screen at once.
   *
   *  THE DIALOG IS URL STATE (`/mcp/external?configure=<name>`, Mcp.svelte). */
  let { server: s, onClose }: { server: McpServerRow; onClose: () => void } = $props()

  const qc = useQueryClient()
  const sessionQuery = useSession()
  const isAdmin = $derived(useIsAdmin(sessionQuery.data))

  // svelte-ignore state_referenced_locally -- reason: the form seeds once from the row; the dialog mounts per edit
  const pkg = s.package
  const declared = pkg?.declaredEnv ?? []
  const fields: HeaderField[] = declared.flatMap((h) => headerFields(h))
  const declaredNames = new Set(declared.map((h) => h.name))
  // svelte-ignore state_referenced_locally -- reason: as above
  const storedKeys = s.envKeys ?? []
  // Set variables the declared fields do not own: each gets its own remove.
  const extraStored = storedKeys.filter((k) => !declaredNames.has(k))
  /** Run flags with a value to fill: a placeholder, or required with no default. */
  const argFields = (pkg?.runArgs ?? [])
    .map((a, index) => ({ a, index }))
    .filter(({ a }) => (a.placeholder || a.isRequired) && !a.default)
    .map(({ a, index }) => ({ index, name: a.name ?? 'arg', current: a.value ?? '', placeholder: a.placeholder ?? null, description: a.description ?? null }))

  let values = $state<Record<string, string>>({})
  let rows = $state<HeaderRow[]>([])
  let removed = $state<string[]>([])
  let argValues = $state<Record<number, string>>(Object.fromEntries(argFields.map((f) => [f.index, f.current])))
  let busy = $state(false)
  let error = $state<string | null>(null)
  let answer = $state<{ text: string; failed: boolean } | null>(null)

  const env = $derived.by(() => {
    const declaredSet = fields.length ? composeHeaders(declared, values) : {}
    return envMerge(declaredSet, rows, removed)
  })
  const argChanges = $derived(
    Object.fromEntries(
      argFields.filter((f) => (argValues[f.index] ?? '') !== f.current && (argValues[f.index] ?? '').trim()).map((f) => [String(f.index), argValues[f.index]]),
    ),
  )
  const badName = $derived(rows.find((r) => r.name.trim() && !envNameOk(r.name))?.name.trim() ?? null)
  const dirty = $derived(Object.keys(env).length > 0 || Object.keys(argChanges).length > 0)

  const save = async () => {
    if (!dirty || busy || badName) return
    busy = true
    error = null
    answer = null
    const e = await patchServer(s.id, {
      ...(Object.keys(env).length ? { env } : {}),
      ...(Object.keys(argChanges).length ? { argValues: argChanges } : {}),
    })
    if (e) {
      busy = false
      error = e
      return
    }
    // A server whose image is still building is asked once the build is done.
    if (s.pkgStatus !== 'building') {
      const d = await patchServer(s.id, { refreshTools: true })
      await qc.invalidateQueries({ queryKey: ['mcp-servers'] })
      const fresh = (qc.getQueryData<McpServerRow[]>(['mcp-servers']) ?? []).find((x) => x.id === s.id)
      answer = d
        ? { text: `Saved and restarted, but the server refused: ${d}`, failed: true }
        : { text: `Saved and restarted. It lists ${fresh?.tools.length ?? s.tools.length} tool${(fresh?.tools.length ?? s.tools.length) === 1 ? '' : 's'}.`, failed: false }
    } else {
      await qc.invalidateQueries({ queryKey: ['mcp-servers'] })
      answer = { text: 'Saved. The server starts with these settings once its image is built.', failed: false }
    }
    busy = false
    values = {}
    rows = []
    removed = []
  }

  const quiet = 'font-sans text-[13px] leading-5 text-muted'
</script>

{#snippet footer()}
  <div class="flex justify-end gap-2">
    <Button size="sm" variant="ghost" onclick={onClose}>{answer ? 'Close' : 'Cancel'}</Button>
    {#if isAdmin}
      <Button size="sm" disabled={busy || !dirty || !!badName} onclick={() => void save()}>{busy ? 'Saving' : 'Save and restart'}</Button>
    {/if}
  </div>
{/snippet}

<Modal open {onClose} title={`Settings for ${s.label}`} {footer} width="max-w-lg">
  <div class="space-y-5">
    {#if sessionQuery.data && !isAdmin}
      <p class={quiet}>Only an admin can change what a tool server's container is given.</p>
    {:else if !pkg}
      <p class={quiet}>This server is not a package. Its credentials are under Edit credentials.</p>
    {:else}
      <p class={quiet}>
        What this server's container is given. Values are stored encrypted, never shown again, and given only to the container. Saving restarts the
        server.
      </p>

      {#each fields as f (f.key)}
        {@const stored = storedKeys.includes(f.header)}
        <McpField label={f.label} for={`cfg-${f.key}`} required={f.isRequired} {stored} hint={f.description}>
          <Input
            id={`cfg-${f.key}`}
            size="sm"
            type={f.isSecret ? 'password' : 'text'}
            value={values[f.key] ?? ''}
            oninput={(e) => (values = { ...values, [f.key]: e.currentTarget.value })}
            placeholder={stored ? 'Saved. Leave blank to keep it' : (f.placeholder ?? '')}
            autocomplete="off"
          />
        </McpField>
      {/each}

      <McpField label={fields.length ? 'Other variables' : 'Environment variables'} hint="The server's docs say which variables it reads.">
        {#if extraStored.length}
          <div class="mb-1 flex flex-wrap gap-1.5">
            {#each extraStored as k (k)}
              {#if removed.includes(k)}
                <Chip class="font-mono font-normal line-through opacity-60" title="Cleared when you save. Click to keep it" onSelect={() => (removed = removed.filter((x) => x !== k))}>
                  {k}
                </Chip>
              {:else}
                <Chip class="font-mono font-normal" title="Set for this server. Type a new value below under the same name to replace it" onRemove={() => (removed = [...removed, k])}>
                  {k}
                </Chip>
              {/if}
            {/each}
          </div>
        {/if}
        <McpHeaderRows bind:rows namePlaceholder="API_KEY" valuePlaceholder="value" addLabel={rows.length ? 'Another variable' : 'Add a variable'} />
        {#if badName}
          <p class="mt-1 font-sans text-[13px] leading-5 text-danger">"{badName}" is not a variable name: letters, digits and _, not starting with a digit.</p>
        {/if}
      </McpField>

      {#each argFields as f (f.index)}
        <McpField label={f.name} for={`cfg-arg-${f.index}`} required hint={f.description}>
          <Input
            id={`cfg-arg-${f.index}`}
            size="sm"
            value={argValues[f.index] ?? ''}
            oninput={(e) => (argValues = { ...argValues, [f.index]: e.currentTarget.value })}
            placeholder={f.placeholder ?? ''}
            autocomplete="off"
          />
        </McpField>
      {/each}

      {#if error}<div class="font-sans text-[13px] leading-5 text-danger" role="alert">{error}</div>{/if}
      {#if answer}
        <p class={answer.failed ? 'font-sans text-[13px] leading-5 text-danger' : 'font-sans text-[13px] leading-5 text-fg'} role="status">{answer.text}</p>
      {/if}
    {/if}
  </div>
</Modal>
