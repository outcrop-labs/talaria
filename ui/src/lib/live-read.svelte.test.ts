// @vitest-environment runes
//
// The @ menu's candidates are read by a tiptap callback, outside Svelte's
// graph. Once any field of a query has a reader, svelte-query delivers a change
// only for the fields its readers have touched. A channel page reads its
// detail query's `isError` for a notice; the members were touched only by the
// menu — first at the first @, after the fetch had landed — so they never
// arrived, and the menu opened on nobody in every channel and ticket room.
// `liveRead` is the reader that subscribes. Both readings run here over a
// real query (client runtime, see vitest.runes-environment.ts): the bare
// closure the composer used to hand tiptap stays empty, the live read follows
// the answer and every answer after it.
import { QueryClient, createQuery } from '@tanstack/svelte-query'
import { afterEach, expect, test, vi } from 'vitest'
import { liveRead } from './live-read.svelte'

const h = vi.hoisted(() => ({
  /** The pending read for each key, resolved by the test. */
  answers: new Map<string, (body: string[]) => void>(),
}))

const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })

/** Let the client runtime run its queued effects (`flushSync` from 'svelte'
 *  is the server build in this file; see model-efforts.svelte.test.ts). */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0))

function members(key: string) {
  return createQuery(
    () => ({
      queryKey: ['live-read', key],
      queryFn: () =>
        new Promise<string[]>((resolve) => {
          h.answers.set(key, resolve)
        }),
    }),
    () => client,
  )
}

function answer(key: string, body: string[]) {
  const resolve = h.answers.get(key)
  if (!resolve) throw new Error(`no read in flight for ${key}`)
  h.answers.delete(key)
  resolve(body)
}

afterEach(() => {
  h.answers.clear()
  client.clear()
})

test('a query only an editor callback reads never arrives there', async () => {
  let bare!: () => string[]
  const stop = $effect.root(() => {
    const q = members('bare')
    const names = $derived(q.data ?? [])
    // ChannelView's notice: `isError` is read, `data` behind it is not.
    const failed = $derived(q.isError && q.data === undefined)
    $effect(() => {
      void failed
    })
    // What ChatComposer handed tiptap: `items: () => mentionables ?? []`.
    bare = () => names
  })
  await vi.waitFor(() => expect(h.answers.has('bare')).toBe(true))
  answer('bare', ['ada', 'sam-ortiz'])
  await vi.waitFor(() => expect(client.getQueryData(['live-read', 'bare'])).toEqual(['ada', 'sam-ortiz']))
  await settle()
  // The bug, kept as a fact: the members are in the cache, not in the menu.
  expect(bare()).toEqual([])
  stop()
})

test('a live read follows the answer, and the next one', async () => {
  let live!: () => string[]
  const stop = $effect.root(() => {
    const q = members('live')
    const names = $derived(q.data ?? [])
    const failed = $derived(q.isError && q.data === undefined)
    $effect(() => {
      void failed
    })
    live = liveRead(() => names)
  })
  // Nobody types @ until the members are in — as on the page: a read before
  // the answer would subscribe by itself and prove nothing.
  await vi.waitFor(() => expect(h.answers.has('live')).toBe(true))
  answer('live', ['ada', 'sam-ortiz'])
  await vi.waitFor(() => expect(client.getQueryData(['live-read', 'live'])).toEqual(['ada', 'sam-ortiz']))
  await settle()
  expect(live()).toEqual(['ada', 'sam-ortiz'])

  // Someone joins: a refetch lands, and the menu has them without a remount.
  void client.invalidateQueries({ queryKey: ['live-read', 'live'] })
  await vi.waitFor(() => expect(h.answers.has('live')).toBe(true))
  answer('live', ['ada', 'kim', 'sam-ortiz'])
  await vi.waitFor(() => expect(live()).toEqual(['ada', 'kim', 'sam-ortiz']))
  stop()
})
