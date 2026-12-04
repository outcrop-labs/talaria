<script lang="ts">
  import { ExternalLink, KeyRound, RefreshCw } from '@lucide/svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsRowMenu from '@/components/settings/SettingsRowMenu.svelte'
  import StatusDot from '@/components/ui/StatusDot.svelte'
  import type { ContextMenuEntry, MenuIcon } from '@/components/ui/context-menu.svelte'
  import { cogMenuIcon } from '@/components/ui/settings-cog'
  import ProviderMark from '@/components/fleet/ProviderMark.svelte'
  import { navigate } from '@/router'
  import { hostHint, markProvider, needsKey, type CachedCatalog, type CatalogReply, type DecideHost, type Preset } from './decision'

  // One decision host as a row of its group, shaped like a provider's row on
  // Language models: its mark, how many decision models it lists, its key as
  // a dot and a word, and a kebab. The row opens its dialog, which the PAGE
  // owns (`?host=<id>`): a card is torn down when an edit moves it to the
  // other group, and a dialog it owned would go with it.
  let {
    host,
    preset,
    catalog,
    onManage,
    onRefresh,
  }: {
    host: DecideHost
    preset: Preset | undefined
    catalog: CachedCatalog | CatalogReply | undefined
    /** Opens this host's dialog; `key` puts the cursor in the key field. */
    onManage: (focus: 'manage' | 'key') => void
    /** Reads the host's catalog again, live. */
    onRefresh: () => void
  } = $props()

  const items = $derived.by((): ContextMenuEntry[] => [
    { label: 'Manage', icon: cogMenuIcon, onSelect: () => onManage('manage') },
    ...(needsKey(host, preset) ? [{ label: 'Add key', icon: [KeyRound, { size: 14 }] as MenuIcon, onSelect: () => onManage('key') }] : []),
    { label: 'Refresh catalog', icon: [RefreshCw, { size: 14 }] as MenuIcon, onSelect: onRefresh },
    // A borrowed key is set where it lives.
    ...(host.keyFrom?.exists
      ? [
          {
            label: 'Open on Language models',
            icon: [ExternalLink, { size: 14 }] as MenuIcon,
            onSelect: () => void navigate('/models', { search: { provider: host.keyFrom!.id } }),
          },
        ]
      : []),
  ])
</script>

<div>
  <SettingsRow label={host.label} onOpen={() => onManage('manage')} openLabel={`Manage ${host.label}`}>
    {#snippet icon()}<ProviderMark provider={markProvider(preset)} name={host.builtin ? undefined : host.label} class="border-0 bg-transparent" />{/snippet}
    {#snippet hint()}{hostHint(host, preset, catalog)}{/snippet}
    {#snippet status()}<StatusDot status={host.status.state} title={host.status.note ?? undefined} />{host.status.word}{/snippet}
    <SettingsRowMenu label={`Actions for ${host.label}`} {items} />
  </SettingsRow>
</div>
