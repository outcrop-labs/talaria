// The shared key field, server-rendered (no DOM in this suite), and the one
// piece of wiring it was extracted for: Remove key on Models › Language
// models sends `removeKey: true`. It sent `apiKey: ''` before, which the
// route reads as the masked field round-tripping and KEEPS, so the click
// removed nothing.
import { readFileSync } from 'node:fs'
import { createRawSnippet } from 'svelte'
import { render } from 'svelte/server'
import { describe, expect, it } from 'vitest'
import SealedKeyField from './SealedKeyField.svelte'

const noop = async () => {}
const html = (props: Record<string, unknown>) =>
  render(SealedKeyField, { props: { id: 'endpoint-key', onSave: noop, onRemove: noop, ...props } as never }).body

/** The rendered `<input …>` tag. */
const inputTag = (body: string) => body.match(/<input\b[^>]*>/)?.[0] ?? ''

describe('SealedKeyField', () => {
  it('with a key stored: says so, offers to replace it, and to remove it', () => {
    const body = html({ hasKey: true })
    expect(body).toContain('Key stored')
    expect(body).toContain('Replace key')
    expect(body).toContain('Remove key')
    expect(inputTag(body)).toContain('placeholder="Paste a new key to replace it"')
  })

  it("with none: offers to save one, has nothing to remove, and shows the caller's status line", () => {
    const missing = createRawSnippet(() => ({ render: () => '<span>No key stored. A self-hosted server usually needs none.</span>' }))
    const body = html({ hasKey: false, missing })
    expect(body).toContain('Save key')
    expect(body).not.toContain('Key stored')
    expect(body).not.toContain('Remove key')
    expect(body).toContain('A self-hosted server usually needs none.')
    expect(inputTag(body)).toContain('placeholder="Paste the provider key"')
  })

  it('says a key is needed when the caller gives no status line of its own', () => {
    expect(html({ hasKey: false })).toContain('Needs a key')
  })

  it('never renders a key: a password field that starts empty, labelled by its id', () => {
    const body = html({ hasKey: true })
    const input = inputTag(body)
    expect(input).toContain('type="password"')
    expect(input).toContain('autocomplete="off"')
    expect(input).toContain('id="endpoint-key"')
    expect(input).not.toMatch(/\bvalue="[^"]+"/)
    expect(body).toContain('for="endpoint-key"')
    expect(body).toContain('API key')
  })
})

describe('Remove key on Models › Language models', () => {
  const src = readFileSync(new URL('../../routes/app/ModelsEndpointModal.svelte', import.meta.url), 'utf8')

  it('is the shared field, and it sends removeKey, never an empty apiKey', () => {
    expect(src).toContain('<SealedKeyField')
    expect(src).toContain('patchEndpoint(ep.id, { removeKey: true })')
    expect(src).not.toMatch(/apiKey:\s*''/)
    expect(src).not.toMatch(/type="password"/)
  })

  it('asks first, then removes', () => {
    const remove = src.slice(src.indexOf('const removeKey = async'))
    expect(remove.indexOf('await confirm(')).toBeGreaterThan(-1)
    expect(remove.indexOf('await confirm(')).toBeLessThan(remove.indexOf('removeKey: true'))
  })
})
