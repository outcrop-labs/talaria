<script lang="ts">
  import Button from '@/components/ui/Button.svelte'
  import Input from '@/components/ui/Input.svelte'
  import { popPanel, popRow } from '@/components/chat/chat-chrome'
  import { cn } from '@/lib/cn'
  import { opensUpward } from '@/lib/dropdown-position'
  import { fade, pop, POPOVER, QUICK } from '@/lib/motion'
  import { portal } from '@/lib/portal'
  import { useUiVoice, voiceScope } from '@/lib/ui-voice'

  // Add a model to a provider: browse/search its live catalog (in the provider's
  // own order — OpenRouter lists newest first), or type any id (multi-model
  // providers serve more than the catalog reports). NOT a label — a model.
  let { catalog, existing, onAdd }: { catalog: string[]; existing: string[]; onAdd: (id: string) => void } = $props()

  const voice = useUiVoice()

  let q = $state('')
  let open = $state(false)
  const suggestions = $derived(catalog.filter((m) => !existing.includes(m) && m.toLowerCase().includes(q.trim().toLowerCase())))
  const add = (id: string) => {
    onAdd(id)
    q = ''
  }

  // The list renders in a body portal, fixed under the field. Its host is the
  // provider modal, whose body scrolls: an absolute list inside it was clipped
  // by that box, and the field sits near the modal's end, so the catalog hid
  // behind the modal's edge. The list opens upward when the room below runs
  // out. Closing stays the field's blur — the list's rows keep focus in the
  // field. Placement re-measures the field every frame while the list is
  // open: a scroll or a resize moves the field, and so does a pick, which
  // adds a row above it with no event to say so.
  let row = $state<HTMLDivElement | null>(null)
  let panelEl = $state<HTMLDivElement | null>(null)
  let pos = $state<{ top?: number; bottom?: number; left: number; width: number; max: number } | null>(null)
  const OFFSET = 4
  // The viewport margin `opensUpward` keeps; MAX is the list's ceiling
  // (13rem), FLOOR the least it shrinks to (three rows) when a short window
  // has little room on either side.
  const MARGIN = 8
  const MAX = 208
  const FLOOR = 96

  $effect(() => {
    if (!open) return
    let frame = 0
    let last = ''
    const place = () => {
      frame = requestAnimationFrame(place)
      const r = row?.getBoundingClientRect()
      if (!r) return
      // The list's full height, uncapped by the room it was last given, so
      // the side it opens on does not depend on where it opened before.
      const height = panelEl ? Math.min(MAX, panelEl.offsetHeight - panelEl.clientHeight + panelEl.scrollHeight) : MAX
      const up = opensUpward(r, height, window.innerHeight, OFFSET, MARGIN)
      const room = (up ? r.top : window.innerHeight - r.bottom) - OFFSET - MARGIN
      const max = Math.max(FLOOR, Math.min(MAX, room))
      const next = up
        ? { bottom: window.innerHeight - r.top + OFFSET, left: r.left, width: r.width, max }
        : { top: r.bottom + OFFSET, left: r.left, width: r.width, max }
      const key = `${next.top}:${next.bottom}:${next.left}:${next.width}:${max}`
      if (key === last) return
      last = key
      pos = next
    }
    place()
    return () => cancelAnimationFrame(frame)
  })
</script>

<div bind:this={row} class="flex items-center gap-2">
  <Input
    size="sm"
    bind:value={q}
    onfocus={() => (open = true)}
    onblur={() => (open = false)}
    onkeydown={(e) => e.key === 'Enter' && q.trim() && add(q.trim())}
    aria-label="Add a model"
    placeholder={catalog.length ? `Search ${catalog.length} models in the catalog, or type an id` : 'Type a model id'}
    class="flex-1 font-mono placeholder:font-sans"
  />
  <Button size="md" variant="outline" onclick={() => q.trim() && add(q.trim())} disabled={!q.trim()}>
    Add model
  </Button>
</div>
{#if open && pos && suggestions.length > 0}
  <!-- A press on the list keeps focus in the field, so the blur that closes
       the list never fires mid-pick. A press on its scrollbar is left to the
       browser, to scroll the list — it does not move focus anyway. -->
  <div
    use:portal
    bind:this={panelEl}
    data-voice={voiceScope(voice)}
    in:pop={POPOVER}
    out:fade={QUICK}
    role="presentation"
    onmousedown={(e) => {
      const el = e.currentTarget
      if (e.clientX < el.getBoundingClientRect().left + el.clientLeft + el.clientWidth) e.preventDefault()
    }}
    class={cn(
      popPanel,
      'fixed z-[60] overflow-y-auto',
      pos.bottom !== undefined ? 'origin-bottom' : 'origin-top',
    )}
    style:top={pos.top !== undefined ? `${pos.top}px` : undefined}
    style:bottom={pos.bottom !== undefined ? `${pos.bottom}px` : undefined}
    style:left={`${pos.left}px`}
    style:width={`${pos.width}px`}
    style:max-height={`${pos.max}px`}
  >
    {#each suggestions as m (m)}
      <button
        type="button"
        onmousedown={(e) => {
          e.preventDefault()
          add(m)
        }}
        class={cn(popRow, 'font-mono text-xs text-muted hover:text-fg')}
      >
        {m}
      </button>
    {/each}
  </div>
{/if}
