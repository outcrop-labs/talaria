<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import { searchParams } from 'sv-router'
  import RowStatus from '@/components/admin/RowStatus.svelte'
  import { useAutosave } from '@/components/settings/autosave.svelte'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsHeaderRow from '@/components/settings/SettingsHeaderRow.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsRowMenu from '@/components/settings/SettingsRowMenu.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import Toggle from '@/components/ui/Toggle.svelte'
  import { useSavedFlash } from '@/components/ui/save-button.svelte'
  import { cn } from '@/lib/cn'
  import { toastError } from '@/lib/toast.svelte'
  import DecisionSiteModal from './DecisionSiteModal.svelte'
  import { DECIDE_KEY, setSite as putSite } from './decision-queries'
  import { pct, siteStatus, type DecideData } from './decision'

  // THE CENSUS, with each site's own numbers beside its own switch. That
  // adjacency is the whole point of this section: shadow mode's argument is
  // that a site switches over when its own traffic says so, and a number an
  // operator can read but not act on is a dashboard rather than a feature.
  let { data }: { data: DecideData } = $props()

  const qc = useQueryClient()
  const autosave = useAutosave()
  const shadowFor = (id: string) => data.shadow.find((s) => s.site === id)
  // One site's detail at a time, looked up by id so the dialog follows a save.
  // The address is the selection (`?site=<id>`), so a link elsewhere — a
  // channel's settings naming Unprompted agent replies — opens that site's
  // details, and Back closes them. sv-router parses query values, and a site
  // id must stay a string. An id the census does not list opens nothing.
  const openSiteId = $derived.by((): string | null => {
    const v = searchParams.get('site')
    return v == null || v === true ? null : String(v)
  })
  const openSite = $derived(data.sites.find((s) => s.id === openSiteId))
  const showSite = (id: string) => searchParams.set('site', id)
  const closeSite = () => searchParams.delete('site')

  // Writing a site's switch or floor goes through the same PUT, under its own
  // key, so it gets its own audit entry rather than riding a pick.
  const applySite = async (id: string, patch: { on?: boolean; floor?: number }): Promise<boolean> => {
    try {
      await putSite(id, patch)
    } catch (e) {
      toastError('Could not change that site', e)
      return false
    }
    await qc.invalidateQueries({ queryKey: DECIDE_KEY })
    return true
  }
  const setOn = async (id: string, on: boolean) => {
    if (await applySite(id, { on })) autosave.flash(`site:${id}`)
  }
  // The threshold is edited in the dialog, which covers the page's own cue.
  const floorSaved = useSavedFlash()
  const setFloor = async (floor: number) => {
    if (openSiteId && (await applySite(openSiteId, { floor }))) floorSaved.flash()
  }

  // The census's captions and each row's cells share these widths, so the
  // columns line up down the list.
  const NUM = 'w-[5.5rem] shrink-0 text-right'
  const STATE = 'w-[8.5rem] shrink-0 pl-3'
  const SWITCH = 'flex w-9 shrink-0 justify-end'
  const cell = 'font-sans text-[13px] leading-5 tabular-nums text-fg'
</script>

{#if data.sites.length > 0}
  <SettingsSection
    title="Where it decides"
    description="Each place Talaria can ask the decision model, with what its own traffic measured."
    info="A decision that is off keeps running its existing code, and the model is asked the same question with nobody listening. Agreement is how often the two matched, so you can turn a decision on when its own numbers say so."
  >
    <SettingsGroup>
      <SettingsHeaderRow label="Decision" menu>
        <span class={NUM}>Agreement</span>
        <span class={NUM}>Threshold</span>
        <span class={STATE}>Status</span>
        <span class={SWITCH}></span>
      </SettingsHeaderRow>
      {#each data.sites as s (s.id)}
        {@const m = shadowFor(s.id)}
        {@const st = siteStatus(s, m)}
        {@const acts = s.on && !s.switchLivesAt}
        <SettingsRow
          onOpen={() => showSite(s.id)}
          openLabel={`Details for ${s.label}`}
          saved={autosave.saved(`site:${s.id}`)}
          class="min-h-11 py-1.5"
        >
          <!-- The size of a table cell, so this list reads like the tables under it. -->
          {#snippet label()}<span class="text-[13px]">{s.label}</span>{/snippet}
          <span class={cn(NUM, cell, !(m && m.answered > 0) && 'text-muted')} aria-label="Agreement">{m ? pct(m.agreed, m.answered) : '—'}</span>
          <span class={cn(NUM, cell, !acts && 'text-muted')} aria-label="Threshold">{acts ? s.floor.toFixed(2) : '—'}</span>
          <span class={STATE}><RowStatus status={st.status} title={s.switchLivesAt ?? undefined}>{st.word}</RowStatus></span>
          <span class={SWITCH}>
            {#if !s.switchLivesAt}
              <Toggle checked={s.on} onChange={(on) => void setOn(s.id, on)} title={`Use the decision model for ${s.label}`} />
            {/if}
          </span>
          <SettingsRowMenu label={`Actions for ${s.label}`} items={[{ label: 'Details', onSelect: () => showSite(s.id) }]} />
        </SettingsRow>
      {/each}
    </SettingsGroup>
  </SettingsSection>
{/if}

{#if openSite}
  <DecisionSiteModal
    site={openSite}
    shadow={shadowFor(openSite.id)}
    picked={data.use !== null}
    speechRooms={data.speechRooms}
    floorSaved={floorSaved.saved}
    onFloor={(floor) => void setFloor(floor)}
    onClose={closeSite}
  />
{/if}
