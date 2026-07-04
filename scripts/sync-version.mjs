#!/usr/bin/env node
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const input = process.argv[2] || process.env.RELEASE_VERSION || process.env.CNB_BRANCH || ''
const version = input.trim().replace(/^v/, '')

if (!/^\d+\.\d+\.\d+(?:[.-][0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Invalid version: ${input}`)
  process.exit(1)
}

function readJson(relativePath) {
  return JSON.parse(fs.readFileSync(path.join(root, relativePath), 'utf8'))
}

function writeJson(relativePath, value) {
  fs.writeFileSync(path.join(root, relativePath), `${JSON.stringify(value, null, 2)}\n`)
}

function replaceFile(relativePath, pattern, replacement) {
  const file = path.join(root, relativePath)
  const current = fs.readFileSync(file, 'utf8')
  if (!pattern.test(current)) {
    console.error(`Version pattern not found in ${relativePath}`)
    process.exit(1)
  }
  const next = current.replace(pattern, replacement)
  fs.writeFileSync(file, next)
}

const packageJson = readJson('package.json')
packageJson.version = version
writeJson('package.json', packageJson)

const packageLock = readJson('package-lock.json')
packageLock.version = version
if (packageLock.packages?.['']) {
  packageLock.packages[''].version = version
}
writeJson('package-lock.json', packageLock)

replaceFile('src-tauri/Cargo.toml', /^version = ".*"$/m, `version = "${version}"`)

const tauriConfig = readJson('src-tauri/tauri.conf.json')
tauriConfig.version = version
writeJson('src-tauri/tauri.conf.json', tauriConfig)

console.log(`Synced app version to ${version}`)
