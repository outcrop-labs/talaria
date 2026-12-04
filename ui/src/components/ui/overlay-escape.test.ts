// Escape closes the topmost overlay and nothing under it. Every open Modal
// closes on an Escape that reaches the document, so a menu or popover that can
// sit inside a dialog takes Escape at the window in the capture phase and
// stops it there. A pricing row's menu in the provider dialog closed the whole
// dialog until it did. No DOM in this suite: the handler is called with a
// stand-in event, and the shells' wiring is read from their source.
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { escapeClosesPanel } from '@/lib/outside-click'

const source = (file: string) => readFileSync(new URL(file, import.meta.url), 'utf8')

function press(key: string, defaultPrevented = false) {
  const e = { key, defaultPrevented, stopped: false, prevented: false } as {
    key: string
    defaultPrevented: boolean
    stopped: boolean
    prevented: boolean
    stopPropagation(): void
    preventDefault(): void
  }
  e.stopPropagation = () => (e.stopped = true)
  e.preventDefault = () => (e.prevented = true)
  return e
}

describe('escapeClosesPanel', () => {
  it('closes an open panel and stops the key before the dialog under it sees it', () => {
    const e = press('Escape')
    let closed = 0
    escapeClosesPanel(e as unknown as KeyboardEvent, true, () => closed++)
    expect(closed).toBe(1)
    expect(e.stopped).toBe(true)
    expect(e.prevented).toBe(true)
  })

  it('lets the key through when the panel is shut, another key, or something above took it', () => {
    for (const [e, open] of [[press('Escape'), false], [press('Enter'), true], [press('Escape', true), true]] as const) {
      let closed = 0
      escapeClosesPanel(e as unknown as KeyboardEvent, open, () => closed++)
      expect(closed).toBe(0)
      expect(e.stopped).toBe(false)
    }
  })
})

describe('the shells take Escape before a dialog can', () => {
  for (const file of ['./DropdownMenu.svelte', './Popover.svelte']) {
    it(file, () => {
      const src = source(file)
      expect(src).toMatch(/<svelte:window[^>]*onkeydowncapture=\{\(e\) => escapeClosesPanel\(e, open, close\)\}/)
      // A document listener runs after the Modal's, too late to stop it.
      expect(src).not.toMatch(/<svelte:document[^>]*onkeydown=/)
    })
  }

  it('the dialog still closes on an Escape nothing above it took', () => {
    expect(source('./Modal.svelte')).toMatch(/<svelte:document\s+onkeydown=/)
  })
})
