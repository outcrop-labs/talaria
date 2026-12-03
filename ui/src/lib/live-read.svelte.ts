import { untrack } from 'svelte'

/**
 * A value an editor callback can read — a tiptap suggestion's `items`, a
 * keymap's send — kept current by an effect.
 *
 * Those callbacks run outside Svelte's graph, so a value only they read has
 * no subscriber. Once any field of a query has a reader, svelte-query delivers
 * a change only for the fields its readers have touched: a channel page reads
 * its detail query's `isError` for a notice, the members were touched only by
 * the @ menu — first after their fetch had landed — so they never arrived, and
 * typing @ opened no menu in any channel or ticket room. The effect here is
 * that reader: it subscribes to whatever `read` touches and keeps the copy the
 * callback sees.
 *
 * Call it while a component initialises; the effect belongs to it.
 */
export function liveRead<T>(read: () => T): () => T {
  let value = untrack(read)
  $effect.pre(() => {
    value = read()
  })
  return () => value
}
