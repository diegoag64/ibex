# Ibex website

The Ibex website, hosted on [EAS Hosting](https://docs.expo.dev/eas/hosting/introduction/) at https://ibex.expo.dev (the EAS Hosting alias is https://ibex.expo.app).

## Build it

Run these commands from website/ with Bun 1.3.13 or newer.

```sh
bun run build
bun run start
```

Edit page copy and links in `app.contract` and chart data in the three benchmark JSON files.
The build fills `landing/index.html` in Contract order and inlines the animated SVGs.
When adding or moving content, keep the corresponding template slots in the same order.
The build checks slot types and counts. Keep the release and FAQ metadata in
`scripts/inject-meta.mjs` in sync with the copy.

To render the original Contract layout separately, run `bun run build:exact` with Cargo
and [exact3](https://github.com/expo/exact3) checked out at `../../exact3` or set `EXACT3`.
Both builds write to `dist/`. Run `bun run build` again to restore the animated page.

## Deploy it

`hosting/` holds the EAS project (`expo/ibex`), because EAS reads an Expo `app.json` and this folder's `app.json` is Exact's. You need access to the `expo` account on EAS.

```sh
bun run build
cd hosting
npx eas-cli@latest deploy --export-dir ../dist          # a preview URL
npx eas-cli@latest deploy --export-dir ../dist --prod   # https://ibex.expo.dev
```
