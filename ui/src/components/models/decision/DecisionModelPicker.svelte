<script lang="ts">
  import Combobox from '@/components/ui/Combobox.svelte'
  import type { ComboOption } from '@/components/ui/combobox'
  import { markIcon } from '@/components/fleet/provider-mark-icon'
  import { useModelNames } from '@/components/models/model-names.svelte'
  import {
    SHOW_NO_CONFIDENCE,
    decodePick,
    encodePick,
    pickOptions,
    type CachedCatalog,
    type CatalogReply,
    type DecideHost,
    type Pick,
    type Preset,
    type Probe,
  } from './decision'

  // THE DECISION MODEL, picked like any model on Models: one searchable list
  // over every host. The host is named in each row's sub-line (the Combobox
  // has no groups, as ModelPicker names the endpoint), Off leads, and the
  // language models that answered without a probability wait behind one
  // trailing row — they can still be picked, and sites never act on them.
  // No model is preselected or marked as recommended.
  let {
    presets,
    hosts,
    catalogs,
    probes,
    value,
    onChange,
    class: className,
  }: {
    presets: Preset[]
    hosts: DecideHost[]
    catalogs: Record<string, CachedCatalog | CatalogReply | undefined>
    probes: Record<string, Probe>
    value: Pick | null
    onChange: (pick: Pick | null) => void
    class?: string
  } = $props()

  const modelName = useModelNames()
  let showNoConfidence = $state(false)

  const picked = $derived(
    pickOptions({ presets, hosts, catalogs, probes, current: value, showNoConfidence, modelName: (id) => modelName(id) }),
  )
  const options = $derived(
    picked.options.map(
      (o): ComboOption => ({
        value: o.value,
        label: o.label,
        sub: o.sub,
        icon: o.mark ? markIcon(o.mark.provider, o.mark.name) : undefined,
      }),
    ),
  )
</script>

<Combobox
  size="sm"
  {options}
  selected={[encodePick(value)]}
  onChange={([v]) => {
    if (!v) return
    // The trailing row shows the models behind it; it is not a pick.
    if (v === SHOW_NO_CONFIDENCE) {
      showNoConfidence = true
      return
    }
    if (v !== encodePick(value)) onChange(decodePick(v))
  }}
  placeholder="Pick a decision model"
  class={className}
/>
