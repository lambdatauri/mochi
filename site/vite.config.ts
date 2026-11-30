import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, loadEnv, type Plugin } from "vite";

// Cloudflare Web Analytics: cookie-free, no consent banner needed. The site
// token is public (it ships in the page), but it is read from the build
// environment so forks and local builds do not report to our dashboard.
// CI passes the CF_WEB_ANALYTICS_TOKEN repository variable (pages.yml).
function cloudflareAnalytics(raw: string | undefined): Plugin {
  const token = raw?.trim();
  return {
    name: "mochi-cloudflare-analytics",
    apply: "build",
    transformIndexHtml() {
      if (!token) return [];
      if (!/^[0-9a-f]{32}$/i.test(token)) {
        throw new Error("CF_WEB_ANALYTICS_TOKEN must be a 32-character hex site token");
      }
      return [
        {
          tag: "script",
          attrs: {
            defer: true,
            src: "https://static.cloudflareinsights.com/beacon.min.js",
            "data-cf-beacon": JSON.stringify({ token }),
          },
          injectTo: "body",
        },
      ];
    },
  };
}

// Relative base so the build works at https://mochi.lambdatauri.dev/, https://<owner>.github.io/mochi/, and locally.
export default defineConfig(({ mode }) => {
  // loadEnv also reads the process environment; the "CF_" prefix keeps it from
  // exposing anything else to the config.
  const env = loadEnv(mode, ".", "CF_");
  return {
    base: "./",
    plugins: [react(), tailwindcss(), cloudflareAnalytics(env.CF_WEB_ANALYTICS_TOKEN)],
    build: { target: "es2022", sourcemap: false },
  };
});
