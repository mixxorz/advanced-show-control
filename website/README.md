# Advanced Show Control website

The product page follows [Field](https://mitchel.me/Field/). Node 24, Astro and
Tailwind are confined to this directory. They are independent of the native app
and the Zensical manual.

Run `npm ci`, `npm test`, then `npm run dev` here. Open
`/advanced-show-control/` on the printed URL. Use `npm run build` and
`npm run preview` for the static build. The build reads public GitHub release
metadata and embeds links to the latest complete stable pair (Mac universal
ZIP and Windows x64 Setup). Nightly has its own link. A failed lookup or
missing stable pair fails the build and leaves the published page intact.

## Publishing

Keep Pages on the root of `gh-pages`. Product website builds an artifact on
pull requests. Changes to this site on main, successful release workflows
and manual runs on main refresh only `index.html`, `asc/` and `_astro/`.
The Documentation workflow still uses mike to maintain `stable/`, `latest/`,
versioned directories and `versions.json`. Those routes are available on the
deployed site or in a local copy of the Pages tree.

## Media

The screenshots and silent walkthrough show the native v4 gallery with
synthetic LV1 inputs and scenes. The icon comes from `app/icons/icon.png`.
Replace `public/asc/demo.mp4` with a 16:10 silent H.264 recording. The
opening frame uses `public/asc/scenes.png`, also the full-size Scenes preview.
