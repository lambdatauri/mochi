# Mochi landing page

Static site published to GitHub Pages at https://mochi.lambdatauri.dev/
(`public/CNAME`) by `.github/workflows/pages.yml`
(Vite, React, TypeScript, Tailwind CSS 4).

```sh
pnpm --dir site install
pnpm --dir site dev      # local preview
pnpm --dir site build    # typecheck + production build into site/dist
```

- Page copy: `src/content.ts`, in English (`en`) and Spanish (`es`). TypeScript
  requires both to have the same keys. The language comes from `?lang=`, then the
  visitor's saved choice, then the browser's preferred languages (`src/i18n.ts`).
- Screenshots: put WebP files in `public/screenshots/` and add an entry to
  `screenshots` for both languages in `src/content.ts`. The first entry is the hero image; the
  others appear in the "A closer look" section. Keep them under ~300 KB each.
- Installers: the download section lists the newest non-draft release asset per
  OS (`.exe`/`.msi`, `.dmg`, `.AppImage`/`.deb`/`.rpm`) from the GitHub API, plus
  a `<asset>.sha256` file when present. Publishing a release updates the page
  without a redeploy.
- Analytics: Cloudflare Web Analytics (no cookies, no consent banner). Set the
  site token as the `CF_WEB_ANALYTICS_TOKEN` repository variable; the Pages build
  adds the beacon only when it is set. Local builds have no analytics unless you
  export the variable.
