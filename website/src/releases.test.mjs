import { test } from 'node:test';
import assert from 'node:assert/strict';
import { getReleases } from './releases.mjs';

function release(tag) {
  return {
    tag_name: tag, prerelease: tag.startsWith('nightly-'), draft: false,
    assets: ['macOS_universal.zip', 'Windows_x64_Setup.exe'].map(suffix => ({
      name: `Advanced-Show-Control_${tag}_${suffix}`, state: 'uploaded', size: 42,
    })),
  };
}
const page = items => ({ ok: true, json: async () => items });

test('the stable pair skips drafts, partial uploads and prereleases', async () => {
  const partial = release('v5');
  partial.assets[1].state = 'starter';
  const { stable, nightly } = await getReleases(async () => page([
    release('nightly-2026-12-25'), { ...release('v6'), draft: true }, partial, release('v4'), release('v3'),
  ]));
  assert.match(stable.mac, /\/v4\/Advanced-Show-Control_v4_macOS_universal\.zip$/);
  assert.match(stable.windows, /\/v4\/Advanced-Show-Control_v4_Windows_x64_Setup\.exe$/);
  assert.equal(nightly.tag, 'nightly-2026-12-25');
});

test('finds Stable behind a full page of nightlies', async () => {
  const pages = [Array(100).fill(release('nightly-2026-12-25')), [release('v4')]];
  const { stable } = await getReleases(async () => page(pages.shift()));
  assert.equal(stable.tag, 'v4');
});

test('fails the build instead of sending stable users to a nightly', async () => {
  await assert.rejects(getReleases(async () => page([release('nightly-2026-12-25')])), /No stable release/);
  await assert.rejects(getReleases(async () => ({ ok: false, status: 403 })), /403/);
});
