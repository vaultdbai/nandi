// Runs the Rust tests that need the real relay server (vaultdbai/nandi-relay,
// private) with `--features relay-tests`.
//
// The committed Cargo.toml and Cargo.lock never name the relay, so an outside
// clone builds without it. This script adds `src-tauri/relay-tests.toml` to
// Cargo.toml for one run and puts both Cargo files back afterwards, even on
// an error or Ctrl+C.
//
//   node scripts/relay-tests.mjs [--or-plain] [cargo test args...]
//
// --or-plain: when ../nandi-relay or ../nandi-spec is missing, say so and run
//             the plain `cargo test` instead of failing (used by check:all).

import { spawn } from 'node:child_process'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const tauri = join(root, 'src-tauri')
const manifest = join(tauri, 'Cargo.toml')
const lock = join(tauri, 'Cargo.lock')
const overlay = join(tauri, 'relay-tests.toml')

const args = process.argv.slice(2)
const orPlain = args.includes('--or-plain')
const cargoArgs = args.filter(a => a !== '--or-plain')

const siblings = ['nandi-relay', 'nandi-spec']
const missing = siblings.filter(s => !existsSync(join(root, '..', s)))

function run(cargoTestArgs) {
  return new Promise(resolveRun => {
    const child = spawn('cargo', ['test', ...cargoTestArgs], {
      cwd: tauri,
      stdio: 'inherit',
    })
    // Ctrl+C reaches cargo too. Wait for it, so the restore below runs after.
    for (const sig of ['SIGINT', 'SIGTERM']) {
      process.on(sig, () => child.kill(sig))
    }
    child.on('error', err => {
      console.error(`relay-tests: cannot run cargo: ${err.message}`)
      resolveRun(1)
    })
    child.on('close', (code, signal) => resolveRun(code ?? (signal ? 130 : 1)))
  })
}

if (missing.length > 0) {
  const where = missing.map(s => `../${s}`).join(' and ')
  if (!orPlain) {
    console.error(
      `relay-tests: ${where} not found. Clone it next to this repo, or run ` +
        '`pnpm run rust:test` for the tests that need no relay.'
    )
    process.exit(1)
  }
  console.log(
    `relay-tests: skipping the relay tests, ${where} not found. ` +
      'Running the tests that need no relay.'
  )
  process.exit(await run(cargoArgs))
}

const savedManifest = readFileSync(manifest)
const savedLock = existsSync(lock) ? readFileSync(lock) : null
const restore = () => {
  writeFileSync(manifest, savedManifest)
  if (savedLock) writeFileSync(lock, savedLock)
}

let code = 1
try {
  const eol = savedManifest.includes('\r\n') ? '\r\n' : '\n'
  const extra = readFileSync(overlay, 'utf8').replace(/\r?\n/g, eol)
  writeFileSync(
    manifest,
    Buffer.concat([savedManifest, Buffer.from(`${eol}${extra}`)])
  )
  code = await run(['--features', 'relay-tests', ...cargoArgs])
} finally {
  restore()
}
process.exit(code)
