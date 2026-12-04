<script lang="ts">
  import type { Snippet } from 'svelte'
  import SettingsField from '@/components/settings/SettingsField.svelte'
  import Button from '@/components/ui/Button.svelte'
  import DangerLink from '@/components/ui/DangerLink.svelte'
  import Input from '@/components/ui/Input.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import { submitOnEnter } from '@/components/ui/control'
  import { takeFocus } from '@/lib/take-focus'

  // A key the server seals: paste one to save or replace it, a quiet link to
  // remove it, and never the key itself. All that comes back is whether one
  // is stored. One field for every place Models asks for a key, so a key is
  // kept the same way wherever it is asked for.
  let {
    id,
    hasKey,
    onSave,
    onRemove,
    autofocus = false,
    label = 'API key',
    info = 'Encrypted with the Talaria secret (AES-256-GCM). Stored in the database, never in a config file.',
    missing,
  }: {
    /** The input's id, so the label focuses it. */
    id: string
    /** Whether a key is stored: the server's `hasKey`, never the key. */
    hasKey: boolean
    /** Seal a new key (trimmed, never empty). The field empties once it settles. */
    onSave: (key: string) => Promise<unknown>
    /** Clear the stored key. Any confirm is the caller's to ask. */
    onRemove: () => Promise<unknown>
    /** Put the cursor in the field when it mounts — even from a menu item,
     *  which still holds focus while the dialog opens (`lib/take-focus`). */
    autofocus?: boolean
    label?: string
    info?: string
    /** The status line when no key is stored: why none is needed, or that one is. */
    missing?: Snippet
  } = $props()

  let key = $state('')
  let busy = $state(false)

  const save = async () => {
    const value = key.trim()
    if (!value || busy) return
    busy = true
    try {
      await onSave(value)
      key = ''
    } finally {
      busy = false
    }
  }

  const remove = async () => {
    busy = true
    try {
      await onRemove()
    } finally {
      busy = false
    }
  }
</script>

<!-- The key is stored encrypted at rest and never shown again. -->
<SettingsField {label} for={id} {info}>
  <div class="flex items-center gap-2">
    <Input
      {id}
      size="sm"
      type="password"
      bind:value={key}
      onkeydown={submitOnEnter(() => void save())}
      placeholder={hasKey ? 'Paste a new key to replace it' : 'Paste the provider key'}
      autocomplete="off"
      {@attach takeFocus(autofocus)}
    />
    <Button size="md" disabled={!key.trim() || busy} onclick={() => void save()}>
      {hasKey ? 'Replace key' : 'Save key'}
    </Button>
  </div>
  <div class="flex items-center gap-2 font-sans text-[13px] leading-5 text-muted">
    {#if hasKey}
      <StatusDot status="ok" />Key stored
      <DangerLink class="ml-auto" onClick={() => void remove()} disabled={busy}>Remove key</DangerLink>
    {:else if missing}
      {@render missing()}
    {:else}
      <StatusDot status="warn" />Needs a key
    {/if}
  </div>
</SettingsField>
