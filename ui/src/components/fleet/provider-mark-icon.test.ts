// One bridge from <ProviderMark> to a Combobox icon. The model picker and Add
// provider each carried their own copy; a third picker would have made three,
// and three copies drift.
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { markIcon } from './provider-mark-icon'

const root = fileURLToPath(new URL('../../', import.meta.url))

describe('provider-mark-icon', () => {
  it('is a zero-arg snippet, as ComboOption.icon takes', () => {
    expect(typeof markIcon('openai', 'OpenAI')).toBe('function')
  })

  it('the pickers that list providers use it', () => {
    for (const rel of ['components/fleet/ModelPicker.svelte', 'routes/app/ModelsAddProviderModal.svelte']) {
      const src = readFileSync(join(root, rel), 'utf8')
      expect(src, rel).toContain("import { markIcon } from '@/components/fleet/provider-mark-icon'")
      expect(src, rel).not.toContain('createRawSnippet')
    }
  })

  it('is defined once', () => {
    const defining = (readdirSync(root, { recursive: true }) as string[])
      .filter((f) => /\.(svelte|ts)$/.test(f) && !f.endsWith('.test.ts'))
      .filter((f) => /\bconst markIcon\b/.test(readFileSync(join(root, f), 'utf8')))
    expect(defining).toEqual([join('components', 'fleet', 'provider-mark-icon.ts')])
  })
})
