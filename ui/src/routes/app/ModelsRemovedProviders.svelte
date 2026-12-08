<script lang="ts">
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Chip from '@/components/ui/Chip.svelte'
  import { removedLabel, removedLedgerLine, type RemovedLedger } from '@/components/models/pricing'

  // Usage and pricing under endpoint text no provider carries any more — a
  // removed or renamed provider, or none recorded. Pricing has its home on
  // each provider, and this is the home for history whose provider is gone:
  // the Cost tab's unpriced rows for it link here (`?endpoint=<name>`). Shown
  // only when there is such history; it ages out of the 30-day window.
  let { removed, onOpen }: { removed: RemovedLedger[]; onOpen: (endpoint: string) => void } = $props()
</script>

{#if removed.length > 0}
  <SettingsSection
    title="Removed providers"
    description="Calls in the last 30 days booked under a provider that is gone, or under none. They can still be priced."
  >
    <SettingsGroup>
      {#each removed as r (r.endpoint)}
        <SettingsRow label={removedLabel(r.endpoint)} hint={removedLedgerLine(r) || undefined} onOpen={() => onOpen(r.endpoint)} openLabel={`Price ${removedLabel(r.endpoint)}`}>
          {#snippet meta()}{#if r.unpriced > 0}<Chip tone="warn">{r.unpriced} unpriced</Chip>{/if}{/snippet}
        </SettingsRow>
      {/each}
    </SettingsGroup>
  </SettingsSection>
{/if}
