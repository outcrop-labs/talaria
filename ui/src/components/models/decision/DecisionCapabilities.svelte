<script lang="ts">
  import Chip from '@/components/ui/Chip.svelte'
  import type { ChipTone } from '@/components/ui/chip'
  import { cn } from '@/lib/cn'
  import { mergeCapabilities, modelFacts, type CapState, type CatalogModel, type Probe, type Sheet } from './decision'

  // WHAT ONE MODEL CAN ANSWER, in three layers like `CapabilityTags`: what
  // its host's wire declares (a primitive the wire cannot carry is left out),
  // what its catalog states (yes only — a catalog may say yes, never no), and
  // what the newest Test measured. Untested is not a no: it is said as
  // untested, in the quiet tone.
  let {
    sheet,
    probe,
    row,
    class: className,
  }: { sheet: Sheet | null; probe: Probe | undefined; row?: CatalogModel; class?: string } = $props()

  const caps = $derived(mergeCapabilities(sheet, probe).filter((c) => c.state !== 'unserved'))
  const stated = $derived(row ? modelFacts(row) : [])
  const TONE: Record<CapState, ChipTone> = {
    yes: 'success',
    uncalibrated: 'warn',
    no: 'danger',
    untested: 'neutral',
    unserved: 'neutral',
  }
  const WORD: Record<CapState, string> = {
    yes: '',
    uncalibrated: ', no confidence',
    no: ', refused',
    untested: ', untested',
    unserved: '',
  }
  const TITLE: Record<CapState, string> = {
    yes: 'Answered with a probability on its last Test.',
    uncalibrated: 'Answered on its last Test, with no probability: sites never act on it.',
    no: 'Refused on its last Test.',
    untested: 'Not tested yet. Untested is not a no.',
    unserved: '',
  }
</script>

<span class={cn('inline-flex flex-wrap items-center gap-1.5', className)}>
  {#each caps as c (c.primitive)}
    <Chip tone={TONE[c.state]} title={c.detail ? `${TITLE[c.state]} ${c.detail}` : TITLE[c.state]}>{c.label}{WORD[c.state]}</Chip>
  {/each}
  {#each stated as f (f)}
    <span class="font-sans text-xs text-muted">{f}</span>
  {/each}
</span>
