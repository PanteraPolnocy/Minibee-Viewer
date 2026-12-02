#!/usr/bin/env node
/**
 * Checks a release's latest.json, the file desktop clients update from: every
 * platform's signature must name, in the trusted comment the signature
 * covers, the version the manifest announces.
 *
 * The viewer sets requireSignedVersion (src-tauri/tauri.conf.json), so it
 * refuses an update whose signature does not. That is what keeps an old,
 * genuinely signed build from being offered as a new one (CVE-2026-95625):
 * latest.json itself is not signed, and every release from 0.8.2 to 0.13.4
 * was signed without a version. A Tauri CLI that stopped writing the version
 * would leave every user on an update error, so the release workflow runs
 * this on each new latest.json and fails loudly instead.
 *
 * Usage:
 *   node scripts/check-updater-signatures.mjs <latest.json> [--expect <version>]
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const TRUSTED = 'trusted comment:';
const USAGE = 'Usage: node scripts/check-updater-signatures.mjs <latest.json> [--expect <version>]';

/**
 * "v1.2.3" and "1.2.3" name the same release, as they do for the updater
 * (which trims leading v's before comparing).
 *
 * @param {unknown} version
 */
function bare(version) {
  return String(version ?? '').trim().replace(/^v+/, '');
}

/**
 * The version a signature was made for: the `version:` field of its trusted
 * comment, which the Tauri CLI writes as tab-separated `key:value` pairs
 * (`timestamp:...\tfile:...\tversion:1.2.3`). Null when there is none, as in
 * a signature from before the CLI recorded it. Throws for something that is
 * not a minisign signature at all.
 *
 * @param {unknown} signatureBase64 one platform's `signature` in latest.json
 * @returns {string | null}
 */
export function signedVersion(signatureBase64) {
  const text = Buffer.from(String(signatureBase64 ?? ''), 'base64').toString('utf8');
  const line = text.split(/\r?\n/).find((l) => l.startsWith(TRUSTED));
  if (line === undefined) throw new Error('not a minisign signature');
  const comment = line.slice(TRUSTED.length).replace(/^ /, '');
  for (const field of comment.split('\t')) {
    if (field.startsWith('version:')) return field.slice('version:'.length);
  }
  return null;
}

/**
 * Everything wrong with a manifest, one line per problem; empty when every
 * platform's signature names the version the manifest announces.
 *
 * @param {{ version?: unknown; platforms?: Record<string, { signature?: unknown }> }} manifest
 * @param {string} [expected] the release's own version (its tag), which the
 *   manifest must announce
 * @returns {string[]}
 */
export function checkManifest(manifest, expected) {
  const problems = [];
  const announced = bare(manifest?.version);
  if (!announced) problems.push('latest.json announces no version');
  if (expected && bare(expected) !== announced) {
    problems.push(`latest.json announces ${announced || 'nothing'}, but this is release ${bare(expected)}`);
  }
  const platforms = Object.entries(manifest?.platforms ?? {});
  if (platforms.length === 0) problems.push('latest.json lists no platforms');
  for (const [target, entry] of platforms) {
    let signed;
    try {
      signed = signedVersion(entry?.signature);
    } catch {
      problems.push(`${target}: the signature is not a minisign signature`);
      continue;
    }
    if (signed === null) {
      problems.push(`${target}: signed without a version, so the viewer would refuse this update`);
    } else if (bare(signed) !== announced) {
      problems.push(`${target}: signed for ${signed}, but latest.json announces ${announced}`);
    }
  }
  return problems;
}

/**
 * @param {string[]} argv
 * @returns {number} the exit code
 */
function main(argv) {
  let file = '';
  let expected = '';
  const args = argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--expect') {
      expected = args[++i] ?? '';
    } else if (args[i] === '--help' || args[i] === '-h') {
      console.log(USAGE);
      return 0;
    } else if (!file) {
      file = args[i];
    } else {
      console.error(`Unknown argument: ${args[i]}\n${USAGE}`);
      return 2;
    }
  }
  if (!file) {
    console.error(USAGE);
    return 2;
  }

  let manifest;
  try {
    manifest = JSON.parse(fs.readFileSync(file, 'utf8').replace(/^﻿/, ''));
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.error(`::error title=Updater signatures::Cannot read ${file}: ${message}`);
    return 1;
  }

  const problems = checkManifest(manifest, expected);
  if (problems.length > 0) {
    for (const problem of problems) console.error(`::error title=Updater signatures::${problem}`);
    return 1;
  }
  const count = Object.keys(manifest.platforms).length;
  console.log(`latest.json ${bare(manifest.version)}: all ${count} signatures name that version.`);
  return 0;
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  process.exitCode = main(process.argv);
}
