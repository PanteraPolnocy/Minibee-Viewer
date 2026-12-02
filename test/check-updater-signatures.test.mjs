// Tests for scripts/check-updater-signatures.mjs and the setting it guards:
// the desktop updater refuses an update whose signature does not name the
// version latest.json announces (requireSignedVersion), which keeps an old,
// genuinely signed build from being offered as a new one (CVE-2026-95625).

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { checkManifest, signedVersion } from '../scripts/check-updater-signatures.mjs';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');

// Two real signatures off the release pages, for the Windows installer:
// 0.15.2's, which names its version, and 0.13.4's, from before the Tauri CLI
// recorded one (every release from 0.8.2 to 0.13.4 is like it).
const SIGNED_0_15_2 =
  'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTd0NQOGJJTGVlcWlTVGxOYUlmTHBNeS9nblJvbE5ZM2hqcE5nS1ZtZFlkNTdVTmJRZFVIYi9Ua0F1RXFLbGtpRFlXNnRNaGZIK242WWVyR2w0K3FUdDVHdjlzU0tPTVE4PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk2MjA5MTgxCWZpbGU6TWluaWJlZS1WaWV3ZXJfMC4xNS4yX3g2NC1zZXR1cC5leGUJdmVyc2lvbjowLjE1LjIKTFhocEgvZnFHS3U5UExqNHlLYW5aUzEyU0Z1UG5XMFVrbWRJRStmcXNNK0dyY2dxY0pVdi80YnZOMXUwRVVUemxMRjUrU1VxV0t2Z2FvejY4WHFmQUE9PQo=';
const UNVERSIONED_0_13_4 =
  'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVTd0NQOGJJTGVlcWd2eEc2YnFhMzdhZ2g0Q29rZUViajBTdnBoSVhGUldNTG05SEpGU2FoQzRmSnBhRW12OTh5bUYrNG02WjNOMkZyRS9TK3FSYTVmbHR5cUgvbkNJYXdVPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzg5NTIwNzE0CWZpbGU6TWluaWJlZS1WaWV3ZXJfMC4xMy40X3g2NC1zZXR1cC5leGUKV2VMaVZubEtwTk5DclFxNTBoMkI2azhRSnZRK3lNVllGVkxvRXlHdVlBbmRpU3NvTnJnTXJ2b1JFWFFLOUlSMEhJdXQ3c0ZJOU1QZWJ1Y1hXTHJaQlE9PQo=';

// A latest.json with one signature under each of the given targets.
function manifest(version, signatures) {
  return {
    version,
    notes: '',
    pub_date: '2026-12-02T10:51:43Z',
    platforms: Object.fromEntries(
      Object.entries(signatures).map(([target, signature]) => [target, { signature, url: 'https://example.invalid/' }]),
    ),
  };
}

test('reads the version a real signature was made for', () => {
  assert.equal(signedVersion(SIGNED_0_15_2), '0.15.2');
});

test('a signature from before the CLI recorded the version has none', () => {
  assert.equal(signedVersion(UNVERSIONED_0_13_4), null);
});

test('something that is not a minisign signature is told apart from one without a version', () => {
  assert.throws(() => signedVersion(Buffer.from('hello').toString('base64')), /not a minisign signature/);
  assert.throws(() => signedVersion(undefined), /not a minisign signature/);
});

test('a manifest whose every signature names its version passes', () => {
  const m = manifest('0.15.2', { 'windows-x86_64': SIGNED_0_15_2, 'windows-x86_64-nsis': SIGNED_0_15_2 });
  assert.deepEqual(checkManifest(m), []);
  assert.deepEqual(checkManifest(m, '0.15.2'), []);
});

// The downgrade the setting stops: a release announced under one version but
// signed without any, so nothing in the signature contradicts the announcement.
test('a platform signed without a version is reported', () => {
  const problems = checkManifest(manifest('0.13.4', { 'windows-x86_64': UNVERSIONED_0_13_4 }), '0.13.4');
  assert.deepEqual(problems, ['windows-x86_64: signed without a version, so the viewer would refuse this update']);
});

test('a signature made for another version is reported', () => {
  const problems = checkManifest(manifest('9.9.9', { 'linux-x86_64': SIGNED_0_15_2 }));
  assert.deepEqual(problems, ['linux-x86_64: signed for 0.15.2, but latest.json announces 9.9.9']);
});

test('the release tag has to match what latest.json announces', () => {
  const m = manifest('0.15.2', { 'windows-x86_64': SIGNED_0_15_2 });
  assert.deepEqual(checkManifest(m, '0.15.3'), ['latest.json announces 0.15.2, but this is release 0.15.3']);
});

test('a leading v names the same version, as it does for the updater', () => {
  assert.deepEqual(checkManifest(manifest('v0.15.2', { 'darwin-universal': SIGNED_0_15_2 }), 'v0.15.2'), []);
  assert.deepEqual(checkManifest(manifest('0.15.2', { 'darwin-universal': SIGNED_0_15_2 }), 'v0.15.2'), []);
});

test('an empty or broken manifest is reported, not thrown', () => {
  assert.deepEqual(checkManifest({}), ['latest.json announces no version', 'latest.json lists no platforms']);
  assert.deepEqual(checkManifest(undefined), ['latest.json announces no version', 'latest.json lists no platforms']);
  assert.deepEqual(
    checkManifest(manifest('0.15.2', { 'windows-x86_64': 'not base64 at all' })),
    ['windows-x86_64: the signature is not a minisign signature'],
  );
});

test('the desktop updater refuses an update signed without its version', () => {
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  assert.equal(config.plugins.updater.requireSignedVersion, true);
});

test('the release workflow checks every new latest.json against its tag', () => {
  const workflow = fs.readFileSync(path.join(ROOT, '.github', 'workflows', 'release.yml'), 'utf8');
  assert.match(workflow, /node scripts\/check-updater-signatures\.mjs \S*latest\.json --expect "\$TAG"/);
});
