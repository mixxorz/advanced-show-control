export const repo = 'https://github.com/mixxorz/advanced-show-control';

// ASC includes the tag in every filename. Keep the two buttons on the same build.
export function downloads(release) {
  const tag = release.tag_name;
  if (release.draft || !(release.prerelease ? /^nightly-\d{4}-\d{2}-\d{2}$/ : /^v\d+$/).test(tag)) return;
  const prefix = `Advanced-Show-Control_${tag}_`;
  function asset(suffix) {
    const file = release.assets.find(a => a.name === prefix + suffix && a.state === 'uploaded' && a.size > 0);
    if (file) return `${repo}/releases/download/${tag}/${file.name}`;
  }
  const mac = asset('macOS_universal.zip');
  const windows = asset('Windows_x64_Setup.exe');
  if (mac && windows) return { tag, mac, windows, notes: `${repo}/releases/tag/${tag}` };
}

export async function getReleases(request = fetch) {
  // GitHub lists newest first. A long run of nightlies may push Stable off page one.
  let nightly;
  for (let page = 1; ; page++) {
    const response = await request(`https://api.github.com/repos/mixxorz/advanced-show-control/releases?per_page=100&page=${page}`);
    if (!response.ok) throw new Error(`GitHub release lookup failed (${response.status})`);
    const releases = await response.json();
    const stable = releases.filter(r => !r.prerelease).map(downloads).find(Boolean);
    nightly ??= releases.filter(r => r.prerelease).map(downloads).find(Boolean);
    if (stable) return { stable, nightly };
    if (releases.length < 100) throw new Error('No stable release with both installers');
  }
}
