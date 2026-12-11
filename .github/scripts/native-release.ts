// Exercise the exact archives staged by the job using the shipped installer.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const windows = process.platform === 'win32'
const suffix = windows ? '.exe' : ''
const { NATIVE_TARGET: target, ORCHARNESS_ARCHIVE: archivePath } = process.env
assert(target && archivePath, 'The native build must provide the target and harness archive')
const archive = resolve(archivePath)
const cliBuild = resolve('native-build/orcli')
const assets = resolve('native-artifacts')
const harnessAssets = join(assets, 'orcharness')
const cliArchive = `orcli-${target}.tar.gz`
const harnessArchive = `orcharness-kernel-${target}.tar.gz`
const harnessManifest = `orcharness-kernel-${target}.json`
const sums = 'SHA256SUMS'

function run(command: string, args: string[], options: { cwd?: string; env?: NodeJS.ProcessEnv } = {}): Buffer {
  console.log(`> ${command} ${args.join(' ')}`)
  const result = spawnSync(command, args, { ...options, input: '', timeout: 120_000, stdio: ['pipe', 'pipe', 'inherit'] })
  if (result.error) throw result.error
  if (result.status !== 0) {
    process.stderr.write(result.stdout)
    throw new Error(`${command} exited with ${result.status ?? result.signal}`)
  }
  return result.stdout
}

const text = (path: string) => readFileSync(path, 'utf8')
const sha256 = (path: string) => createHash('sha256').update(readFileSync(path)).digest('hex')
const version = (repo: string) => /^version\s*=\s*"([^"]+)"/m.exec(text(`${repo}/Cargo.toml`))![1]
const revision = (repo: string, ...args: string[]) => run('git', ['-C', repo, 'rev-parse', ...args, 'HEAD']).toString().trim()
const fileUrl = (path: string) => pathToFileURL(path).href

const orcliSha = revision('orcli')
const orcharnessSha = revision('orcharness')
const rpcSha = /name = "orcharness-rpc"\s+version = "[^"]+"\s+source = "git\+https:\/\/github\.com\/makescape\/orcharness\.git\?rev=([0-9a-f]{40})#\1"/.exec(text('orcli/Cargo.lock'))?.[1]
assert(rpcSha, 'Expected an immutable orcharness-rpc revision in orcli/Cargo.lock')
const codexVersion = /pub const CODEX_VERSION: &str = "([^"]+)";/.exec(text('orcharness/kernel/engine-codex/src/release.rs'))?.[1]
assert(codexVersion, 'Expected the harness Codex contract version')

const shipped = sha256(join(cliBuild, cliArchive))
const [expected, filename] = text(join(cliBuild, sums)).trim().split(/\s+/)
assert.equal(filename?.replace(/^\*/, ''), cliArchive, 'orcli checksums must name this target archive')
assert.equal(expected, shipped, 'orcli package SHA-256')

// Prefer Windows' system tar and curl when a child is started from a Git Bash step.
const systemDir = windows ? join(process.env.SystemRoot!, 'System32') : ''
const tar = windows ? join(systemDir, 'tar.exe') : 'tar'
const manifestBytes = run(tar, ['-xOf', archive, 'harness.json'])
const manifest = JSON.parse(manifestBytes.toString())
const build = `${version('orcharness')}+${revision('orcharness', '--short=7')}`
assert.equal(manifest.version, build, 'Orcharness build ID')
assert.equal(manifest.target, target, 'Orcharness package target')
assert(Number.isSafeInteger(manifest.rpcProtocol) && manifest.rpcProtocol > 0, 'Orcharness RPC protocol')
assert.equal(manifest.launch.program, `bin/orcharness-kerneld${suffix}`)
assert.deepEqual(manifest.launch.args ?? [], windows ? ['--stdio'] : [])
assert(manifest.files[`bin/orcharness-kernel-claude-sdk${suffix}`], 'Expected the official bridge in the package')

mkdirSync(harnessAssets, { recursive: true })
copyFileSync(archive, join(harnessAssets, harnessArchive))
writeFileSync(join(harnessAssets, harnessManifest), manifestBytes)
const harnessHashes = Object.fromEntries([harnessArchive, harnessManifest].map(name => [name, sha256(join(harnessAssets, name))]))
writeFileSync(join(harnessAssets, sums), Object.entries(harnessHashes).map(([name, hash]) => `${hash}  ${name}\n`).join(''))

// On macOS keep the daemon socket below the sockaddr_un path limit.
const work = mkdtempSync(join(windows ? tmpdir() : '/tmp', 'orcli-native-'))
const home = join(work, 'install')
const data = join(home, 'data')
const project = join(work, 'project')
const releaseList = join(work, 'releases.json')
const fixture = join(work, `codex-fixture${suffix}`)
const cli = join(home, 'bin', `orcli${suffix}`)
const env = {
  ...process.env,
  PATH: windows ? `${systemDir}${delimiter}${process.env.PATH}` : process.env.PATH,
  ORCLI_HOME: home,
  ORCLI_LANG: 'en',
  ORCLI_RELEASE_URL: fileUrl(cliBuild),
  ORCLI_HARNESS_RELEASES: fileUrl(releaseList),
  ORCHARNESS_KERNEL_CODEX: fixture,
  ORCHARNESS_KERNELD_WATCH_PID: String(process.pid),
  XDG_CONFIG_HOME: join(work, 'config'),
}
const options = { cwd: project, env }

// A failed Windows handshake needs separate daemon stderr and a raw pipe check:
// the normal CLI command writes the daemon's stderr into the disposable data directory.
async function diagnoseWindowsStdio() {
  const log = join(data, 'orcharness-kerneld.log')
  console.error('Installed daemon log:', existsSync(log) ? text(log).slice(-4096).trim() : 'missing')
  const program = join(home, 'harness', build, 'bin', 'orcharness-kerneld.exe')
  const probe = join(work, 'pipe-probe')
  mkdirSync(probe)
  copyFileSync(join(data, 'flags.json'), join(probe, 'flags.json'))
  const child = spawn(program, ['--stdio', '--data', probe], { ...options, stdio: 'pipe' })
  const pending = new Set([1, 2])
  let received = ''
  child.stdin.on('error', () => {})
  child.stderr.setEncoding('utf8').on('data', chunk => process.stderr.write(chunk))
  child.stdout.setEncoding('utf8').on('data', chunk => {
    received += chunk
    const lines = received.split('\n')
    received = lines.pop() ?? ''
    for (const line of lines) {
      try {
        const reply = JSON.parse(line)
        pending.delete(reply.id)
        console.error('Direct daemon RPC reply', reply.id, {
          version: reply.result?.version ?? (typeof reply.result === 'string' ? reply.result : undefined),
          protocol: reply.result?.rpcProtocol,
          available: reply.result?.available,
          reason: reply.result?.reason ?? reply.error,
        })
      } catch {
        console.error('Direct daemon non-RPC output:', line.slice(0, 512))
      }
    }
    if (!pending.size) child.stdin.end()
  })
  const deadline = setTimeout(() => child.kill(), 15_000)
  try {
    await new Promise<void>(resolve => {
      child.once('error', error => { console.error('Direct daemon spawn failed:', error.message); resolve() })
      child.once('close', (code, signal) => {
        console.error('Direct daemon exit:', { code, signal, pending: [...pending] })
        resolve()
      })
      for (const [id, method] of [[1, 'server_version'], [2, 'harness_status']]) {
        child.stdin.write(JSON.stringify({ id, method, params: null }) + '\n')
      }
    })
  } finally {
    clearTimeout(deadline)
  }
}
try {
  mkdirSync(project)
  writeFileSync(releaseList, JSON.stringify([{
    tag_name: `v${version('orcharness')}`,
    draft: false,
    prerelease: false,
    assets: [harnessManifest, harnessArchive, sums].map(name => ({
      name, browser_download_url: fileUrl(join(harnessAssets, name)),
    })),
  }]))
  const installer = windows
    ? [join(systemDir, 'WindowsPowerShell', 'v1.0', 'powershell.exe'), '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', join(cliBuild, 'install.ps1'), '-NoPath']
    : ['bash', join(cliBuild, 'install.sh'), '--no-link']
  console.log(run(installer[0], installer.slice(1), options).toString().trim())

  run(process.execPath, ['build', join(import.meta.dir, 'native-release-codex.ts'), '--compile',
    `--define=CODEX_VERSION=${JSON.stringify(codexVersion)}`, '--outfile', fixture])
  mkdirSync(data, { recursive: true })
  // As in the harness package smoke test, keep this fixture and the turn offline.
  writeFileSync(join(data, 'flags.json'), JSON.stringify({ 'engine.sandbox': false, 'kernel.python_env': false }))

  const cliVersion = run(cli, ['--version'], options).toString().trim()
  assert.equal(cliVersion, `orcli ${version('orcli')}`)
  assert.equal(text(join(home, 'harness', 'current')).trim(), build)
  let status: { available: boolean; rpcProtocol: number }
  try {
    status = JSON.parse(run(cli, ['--json', 'status'], options).toString())
  } catch (error) {
    if (windows) await diagnoseWindowsStdio()
    throw error
  }
  assert.equal(status.available, true, 'running daemon availability')
  assert.equal(status.rpcProtocol, manifest.rpcProtocol, 'running daemon RPC protocol')
  if (!windows) assert(statSync(join(data, 'orcharness-kerneld.sock')).isSocket(), 'Expected the native Unix socket')
  assert.equal(JSON.parse(run(cli, ['call', 'server_version'], options).toString()), build, 'running daemon build ID')
  const result = JSON.parse(run(cli, ['--engine', 'codex', '--model', 'gpt-test', '--json', '-p',
    'Check the native release package.'], options).toString())
  assert.equal(result.isError, false)
  assert.equal(result.engine, 'codex')
  assert.equal(result.result, 'ORCLI_NATIVE_RELEASE_OK')
  assert(result.taskId, 'Expected a daemon task ID')
  if (!windows) run(cli, ['call', 'server_shutdown'], options)

  const cliAssets = join(assets, 'orcli')
  mkdirSync(cliAssets)
  for (const name of [cliArchive, sums]) copyFileSync(join(cliBuild, name), join(cliAssets, name))
  writeFileSync(join(assets, 'provenance.json'), JSON.stringify({
    target,
    image: process.env.NATIVE_IMAGE,
    imageVersion: process.env.ImageVersion,
    run: { id: process.env.GITHUB_RUN_ID, attempt: process.env.GITHUB_RUN_ATTEMPT, workflowSha: process.env.GITHUB_WORKFLOW_SHA },
    rust: run('rustc', ['-vV']).toString().trim(),
    bun: Bun.version,
    orcli: { repository: 'makescape/orcli', sha: orcliSha, version: cliVersion, rpcDependencySha: rpcSha, sha256: { [cliArchive]: shipped } },
    orcharness: { repository: 'makescape/orcharness', sha: orcharnessSha, build, rpcProtocol: manifest.rpcProtocol, sha256: harnessHashes },
  }, null, 2) + '\n')
  writeFileSync(join(assets, 'smoke.json'), JSON.stringify({
    result: 'passed',
    cliVersion,
    harnessBuild: build,
    rpcProtocol: status.rpcProtocol,
    transport: windows ? 'stdio' : 'unix-socket',
    turn: { engine: result.engine, result: result.result, isError: result.isError },
  }, null, 2) + '\n')
  console.log(`Native smoke passed: ${cliVersion}, ${build}, RPC ${status.rpcProtocol}, ${result.result}`)
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 5 })
}
