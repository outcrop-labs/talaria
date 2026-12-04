// The cascading confirm on Models › Language models, when removing a provider
// would change something: it names every agent, the decision model and each
// decision host that borrows the provider's key — and never lists nothing.
import { describe, expect, it } from 'vitest'
import { cascadeMessage, describeAffected } from '@/routes/app/models'

const agent = { slug: 'scout', asMain: false, aliases: ['fast'], fallbacks: 0 }

describe('describeAffected', () => {
  it('lists each agent, then the decision model, then each borrowing host', () => {
    expect(describeAffected([agent], { pick: true, hosts: ['Lab', 'OpenRouter'] })).toBe(
      [
        '  • scout (tiers: fast)',
        '  • the decision model (decisions turn off)',
        '  • decision host Lab (loses its key)',
        '  • decision host OpenRouter (loses its key)',
      ].join('\n'),
    )
  })

  it('reads as before when only agents are affected', () => {
    expect(describeAffected([agent, { ...agent, slug: 'scribe', aliases: [], fallbacks: 1 }])).toBe(
      '  • scout (tiers: fast)\n  • scribe (fallback)',
    )
  })
})

describe('cascadeMessage', () => {
  it('names the decision model when it is the only thing in the way', () => {
    // The 409 a removal blocked only by decisions answers: no agents at all.
    const m = cascadeMessage({ affected: [], decide: { pick: true, hosts: [] } })
    expect(m).toBe('Still used by:\n  • the decision model (decisions turn off)\n\nDecisions turn off: every site runs its own path.')
    expect(m).not.toContain('agents too')
  })

  it('says what happens to a borrowing host and to agents', () => {
    const m = cascadeMessage({ affected: [agent], decide: { pick: false, hosts: ['Lab'] } })
    expect(m).toContain('  • scout (tiers: fast)\n  • decision host Lab (loses its key)')
    expect(m).toContain('Remove it from those agents too?')
    expect(m).toContain('A decision host that borrows its key needs a key of its own.')
    expect(m).not.toContain('Decisions turn off')
  })

  it('says decisions stop answering when the decision model runs on a borrowing host', () => {
    // The host stays picked and needs a key: decisions are on and failing,
    // not off.
    const m = cascadeMessage({ affected: [], decide: { pick: false, hosts: ['Lab', 'Other'], pickHost: 'Lab' } })
    expect(m).toBe(
      [
        'Still used by:',
        '  • decision host Lab (loses its key; the decision model runs there)',
        '  • decision host Other (loses its key)',
        '',
        'A decision host that borrows its key needs a key of its own. Decisions stop answering until Lab has one: every site runs its own path meanwhile.',
      ].join('\n'),
    )
    expect(m).not.toContain('Decisions turn off')
  })

  it('keeps the agents-only message as it was', () => {
    expect(cascadeMessage({ affected: [agent] })).toBe(
      'Still used by:\n  • scout (tiers: fast)\n\nRemove it from those agents too? Each gets a new config version (revertible); running managed agents restart, and a stopped one picks it up when it next starts.',
    )
  })
})
