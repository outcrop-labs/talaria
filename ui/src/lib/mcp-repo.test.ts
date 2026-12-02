import { describe, expect, it } from 'vitest'
import { repoFoundLine, repoInstallLink, type RepoFoundInput } from './mcp-repo'

const SHA = '0123456789abcdef0123456789abcdef01234567'
const found = (how: RepoFoundInput['repo']['how'], pkg: RepoFoundInput['entry']['package'], url = ''): RepoFoundInput => ({
  repo: { sha: SHA, how },
  entry: { url, package: pkg },
})

describe('repoFoundLine', () => {
  it('says which declaration of server.json it will use', () => {
    expect(repoFoundLine(found('server.json', { kind: 'npm', identifier: '@acme/mcp', version: '1.2.3' }))).toBe(
      "The repository's server.json: npm @acme/mcp@1.2.3",
    )
    expect(repoFoundLine(found('server.json', { kind: 'oci', identifier: 'ghcr.io/acme/mcp', version: null }))).toBe(
      "The repository's server.json: image ghcr.io/acme/mcp",
    )
    expect(repoFoundLine(found('server.json', null, 'https://mcp.acme.com/mcp'))).toBe(
      "The repository's server.json: hosted endpoint https://mcp.acme.com/mcp",
    )
  })

  it('names a published package and the provenance that ties it to the repository', () => {
    expect(repoFoundLine(found('pypi', { kind: 'pypi', identifier: 'mcp-server-fetch', version: '2025.4.7' }))).toBe(
      "Published package mcp-server-fetch@2025.4.7 (PyPI's provenance shows it was published from this repository)",
    )
    expect(repoFoundLine(found('npm', { kind: 'npm', identifier: 'acme-mcp', version: null }))).toBe(
      "Published package acme-mcp (npm's provenance shows it was published from this repository)",
    )
  })

  it('says when nothing proves a package came from the repository', () => {
    const r = found('npm', { kind: 'npm', identifier: 'acme-mcp', version: '1.0.0' })
    expect(repoFoundLine({ ...r, entry: { ...r.entry, verified: false } })).toBe(
      'Published package acme-mcp@1.0.0 (its npm page names this repository, but nothing proves it was published from it)',
    )
  })

  it('says a build happens on this instance, at which commit, and what runs', () => {
    const img = (build: { dockerfile: string | null; entry: string | null }) => ({ kind: 'oci' as const, identifier: 'talaria-mcp-src/acme-mcp:0123456789ab-deadbeef', version: null, build })
    expect(repoFoundLine(found('dockerfile', img({ dockerfile: 'src/fetch/Dockerfile', entry: null })))).toBe(
      "Builds the repository's Dockerfile (src/fetch/Dockerfile) at 0123456",
    )
    expect(repoFoundLine(found('node', img({ dockerfile: null, entry: 'dist/index.js' })))).toBe(
      'Builds a Node container from source at 0123456, runs dist/index.js',
    )
    expect(repoFoundLine(found('python', img({ dockerfile: null, entry: 'acme-mcp' })))).toBe(
      'Builds a Python container from source at 0123456, runs acme-mcp',
    )
  })
})

describe('repoInstallLink', () => {
  it('carries the repository, and the ref only when one was named', () => {
    expect(repoInstallLink('https://t.example', ' https://github.com/acme/mcp ')).toBe(
      'https://t.example/mcp?install=https%3A%2F%2Fgithub.com%2Facme%2Fmcp',
    )
    expect(repoInstallLink('https://t.example', 'acme/mcp', 'v1.0')).toBe('https://t.example/mcp?install=acme%2Fmcp&ref=v1.0')
    expect(repoInstallLink('https://t.example', 'acme/mcp', '  ')).toBe('https://t.example/mcp?install=acme%2Fmcp')
  })
})
