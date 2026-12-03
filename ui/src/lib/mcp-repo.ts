// Installing an MCP server from a repository link: the words the dialog uses
// for what the api found, and the shareable link that opens the dialog. In
// lib/ (not routes/) so vitest can pin both.

/** How the api found the server runs: the repository's own server.json, a
 *  published package that points back to it, its Dockerfile, or a container
 *  Talaria writes for a Node or Python project. */
export type RepoHow = 'server.json' | 'npm' | 'pypi' | 'dockerfile' | 'node' | 'python'

/** The fields the line reads — structural, so lib/ imports nothing from
 *  routes/. */
export interface RepoFoundInput {
  repo: { sha: string; how: RepoHow }
  entry: {
    url: string
    /** False only for a registry package nothing proves came from this
     *  repository (no provenance naming it): the dialog asks for an explicit
     *  acknowledgement before installing it. */
    verified?: boolean
    package: {
      kind: 'npm' | 'pypi' | 'oci'
      identifier: string
      version: string | null
      build?: { dockerfile: string | null; entry: string | null }
    } | null
  }
}

const registryWord = (kind: 'npm' | 'pypi' | 'oci') => (kind === 'npm' ? 'npm' : kind === 'pypi' ? 'PyPI' : 'image')

/** What Talaria found in a repository, in one sentence — the line the dialog
 *  shows before anything is installed. */
export function repoFoundLine(r: RepoFoundInput): string {
  const { repo, entry } = r
  const pkg = entry.package
  const sha7 = repo.sha.slice(0, 7)
  const named = pkg ? (pkg.version ? `${pkg.identifier}@${pkg.version}` : pkg.identifier) : ''
  switch (repo.how) {
    case 'server.json':
      return pkg ? `The repository's server.json: ${registryWord(pkg.kind)} ${named}` : `The repository's server.json: hosted endpoint ${entry.url}`
    case 'npm':
    case 'pypi':
      // Verified means the registry's provenance record names this
      // repository; an unverified one only claims it.
      return entry.verified === false
        ? `Published package ${named} (its ${registryWord(repo.how)} page names this repository, but nothing proves it was published from it)`
        : `Published package ${named} (${registryWord(repo.how)}'s provenance shows it was published from this repository)`
    case 'dockerfile':
      return `Builds the repository's Dockerfile (${pkg?.build?.dockerfile ?? 'Dockerfile'}) at ${sha7}`
    case 'node':
    case 'python':
      return `Builds a ${repo.how === 'node' ? 'Node' : 'Python'} container from source at ${sha7}${pkg?.build?.entry ? `, runs ${pkg.build.entry}` : ''}`
  }
}

/** The link that opens "Install from a repository" on this instance with the
 *  repository filled in — shareable, because the dialog is URL state. */
export function repoInstallLink(origin: string, url: string, ref?: string | null): string {
  const sp = new URLSearchParams({ install: url.trim() })
  if (ref?.trim()) sp.set('ref', ref.trim())
  return `${origin}/mcp?${sp.toString()}`
}
