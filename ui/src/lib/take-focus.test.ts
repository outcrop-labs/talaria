// "Add key" on a row's menu opens the provider's (or decision host's) dialog
// with the cursor in the key field. It used to land on <body>: the field's
// `autofocus` attribute is applied by Svelte only while <body> holds focus,
// and a menu item still held it when the dialog mounted. The attachment, and
// every wire from the menu item to the field, is pinned here.
import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'
import { takeFocus } from './take-focus'

/** A scheduler the test runs by hand. */
const manual = () => {
  const queued: Array<() => void> = []
  const cancelled = vi.fn()
  const schedule = (run: () => void) => {
    queued.push(run)
    return cancelled
  }
  return { schedule, flush: () => queued.splice(0).forEach((run) => run()), cancelled, queued }
}
const field = (connected = true) => ({ isConnected: connected, focus: vi.fn() }) as unknown as HTMLElement & { focus: ReturnType<typeof vi.fn> }

describe('takeFocus', () => {
  it('focuses the field once it is in place, not before', () => {
    const s = manual()
    const el = field()
    takeFocus(true, s.schedule)(el)
    expect(el.focus).not.toHaveBeenCalled()
    s.flush()
    expect(el.focus).toHaveBeenCalledOnce()
  })

  it('does nothing when it is off', () => {
    const s = manual()
    const el = field()
    expect(takeFocus(false, s.schedule)(el)).toBeUndefined()
    s.flush()
    expect(s.queued).toHaveLength(0)
    expect(el.focus).not.toHaveBeenCalled()
  })

  it('never focuses a field that left the page first, and cancels when the field goes', () => {
    const s = manual()
    const gone = field(false)
    takeFocus(true, s.schedule)(gone)
    s.flush()
    expect(gone.focus).not.toHaveBeenCalled()
    const cleanup = takeFocus(true, s.schedule)(field())
    expect(typeof cleanup).toBe('function')
    ;(cleanup as () => void)()
    expect(s.cancelled).toHaveBeenCalledOnce()
  })

  it('waits a task where there is no frame to wait for', async () => {
    const el = field()
    takeFocus(true)(el)
    expect(el.focus).not.toHaveBeenCalled()
    await new Promise((r) => setTimeout(r, 5))
    expect(el.focus).toHaveBeenCalledOnce()
  })
})

const src = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8')

describe('Add key puts the cursor in the key field', () => {
  it('the shared key field takes focus with the attachment, not the autofocus attribute', () => {
    const field = src('../components/models/SealedKeyField.svelte')
    expect(field).toContain('{@attach takeFocus(autofocus)}')
    expect(field).not.toMatch(/\{autofocus\}/)
    expect(field).not.toMatch(/\sautofocus=\{/)
  })

  it('on Language models: the row menu asks for the key, the page passes it, the dialog hands it to the field', () => {
    expect(src('../routes/app/ModelsEndpointCard.svelte')).toMatch(/label: 'Add key'[^\n]*onSelect: \(\) => onManage\('key'\)/)
    const page = src('../routes/app/Models.svelte')
    expect(page).toContain("manageKey = focus === 'key'")
    expect(page).toContain('focusKey={manageKey}')
    expect(src('../routes/app/ModelsEndpointModal.svelte')).toContain('autofocus={focusKey}')
  })

  it("on Decision models: the host row's menu asks for the key, the tab passes it, the dialog hands it to the field", () => {
    expect(src('../components/models/decision/DecisionHostCard.svelte')).toMatch(/label: 'Add key'[^\n]*onSelect: \(\) => onManage\('key'\)/)
    const tab = src('../components/models/decision/DecisionTab.svelte')
    expect(tab).toContain("focusKey = focus === 'key'")
    expect(tab).toContain('{focusKey}')
    expect(src('../components/models/decision/DecisionHostModal.svelte')).toContain('autofocus={focusKey}')
  })
})
