<script lang="ts">
  import Button from '@/components/ui/Button.svelte'
  import Modal from '@/components/ui/Modal.svelte'
  import ModelPricing from '@/components/models/ModelPricing.svelte'
  import { removedLabel } from '@/components/models/pricing'

  // The pricing of usage booked under a provider that is no longer
  // configured (removed, or renamed), or under none. The provider dialog is
  // gone with the provider, and its history can still be priced by hand
  // (PUT /api/cost/prices takes the ledger's own endpoint text), so this is
  // that dialog's Pricing section on its own. No lookup can be retried:
  // there is no provider left to ask.
  let { endpoint, focusModel = null, onClose }: { endpoint: string; focusModel?: string | null; onClose: () => void } = $props()
</script>

<Modal open {onClose} title={removedLabel(endpoint)} width="max-w-2xl">
  <div class="space-y-4">
    <p class="font-sans text-[13px] leading-5 text-muted">
      {#if endpoint === ''}
        Calls in the last 30 days booked with no provider recorded.
      {:else}
        No provider is called {endpoint} any more, and calls booked under that name in the last 30 days are still here.
      {/if}
      Price them by hand, or let them leave the window on their own.
    </p>
    <ModelPricing {endpoint} models={[]} live={false} focus={focusModel} />
  </div>
  {#snippet footer()}
    <div class="flex justify-end"><Button variant="outline" size="sm" onclick={onClose}>Done</Button></div>
  {/snippet}
</Modal>
