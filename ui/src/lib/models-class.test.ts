import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { inferClass } from './models'

// The same table as talaria-decide's
// `a_host_is_local_or_cloud_by_the_rule_language_models_files_an_endpoint_by`:
// a provider and a decision host at one address are filed alike.
const LOCAL = [
  'http://localhost:1234/v1/systemone',
  'http://127.0.0.1:8080/predict',
  'http://10.0.0.5/v1',
  'http://192.168.1.20:1234',
  'http://172.16.0.2/v1',
  'http://172.31.255.1/v1',
  'http://169.254.10.1/v1',
  'http://tei:8080/predict',
  'http://gpu-box.local:8000/v1',
  'http://host.docker.internal:1234',
  'http://nas.home.arpa/v1',
  'http://studio.localhost:1234',
  'http://[::1]:1234/v1',
  'http://[fd12:3456::1]/v1',
  'http://[fe80::1]/v1',
  'http://user:pw@192.168.1.2/v1',
  'http://GPU-BOX.LOCAL./v1',
  'HTTP://LOCALHOST:1234/v1',
  'http://100.101.102.103:11434',
]
const CLOUD = [
  'https://openrouter.ai/api/alpha/decisions',
  'https://lmstudio.example.com/api/v1',
  'http://172.32.0.1/v1',
  'http://8.8.8.8/v1',
  'http://10.0.0.5.example.com/v1',
  'http://127.evil.example/v1',
  'http://localhost.example.com/v1',
  'http://192.168.1.300/v1',
  'http://010.0.0.5/v1',
  'http://192.168.001.2/v1',
  'http://[2001:db8::1]/v1',
  'http://192.168.1.2@decide.example.com/v1',
  'HTTPS://provider.example/v1',
  'http://100.128.0.1/v1',
  'http://100.63.255.255/v1',
]

describe('inferClass', () => {
  it('files an address on your own network as local, and only that', () => {
    for (const url of LOCAL) expect(inferClass(url), url).toBe('local')
    for (const url of CLOUD) expect(inferClass(url), url).toBe('cloud')
    expect(inferClass(null)).toBe('cloud')
    expect(inferClass('')).toBe('cloud')
  })

  it('holds the very table the api files decision hosts by', () => {
    const rust = readFileSync(new URL('../../../api/crates/talaria-decide/src/hosts.rs', import.meta.url), 'utf8')
    for (const url of [...LOCAL, ...CLOUD]) expect(rust, url).toContain(`"${url}"`)
  })
})
