import { useEffect, useState } from "react";
import { REPO } from "./content";

export type Os = "windows" | "macos" | "linux";

export interface Installer {
  name: string;
  url: string;
  size: number;
  checksumUrl: string | null;
  version: string;
  prerelease: boolean;
  releaseUrl: string;
}

export type Installers = Record<Os, Installer | null>;

interface GhAsset {
  name: string;
  size: number;
  browser_download_url: string;
}

interface GhRelease {
  tag_name: string;
  name: string | null;
  draft: boolean;
  prerelease: boolean;
  html_url: string;
  assets: GhAsset[];
}

const PATTERNS: Record<Os, RegExp> = {
  windows: /\.(exe|msi)$/i,
  macos: /\.dmg$/i,
  linux: /\.(AppImage|deb|rpm)$/i,
};

const VERSION_IN_NAME = /_(\d+\.\d+\.\d+)_/;

/** Picks, per OS, the installer from the newest release that has one. */
export function pickInstallers(releases: GhRelease[]): Installers {
  const result: Installers = { windows: null, macos: null, linux: null };
  for (const release of releases) {
    if (release.draft) continue;
    for (const os of Object.keys(PATTERNS) as Os[]) {
      if (result[os]) continue;
      const asset = release.assets.find((a) => PATTERNS[os].test(a.name));
      if (!asset) continue;
      const checksum = release.assets.find((a) => a.name === `${asset.name}.sha256`);
      result[os] = {
        name: asset.name,
        url: asset.browser_download_url,
        size: asset.size,
        checksumUrl: checksum?.browser_download_url ?? null,
        version: VERSION_IN_NAME.exec(asset.name)?.[1] ?? release.name ?? release.tag_name,
        prerelease: release.prerelease,
        releaseUrl: release.html_url,
      };
    }
  }
  return result;
}

export type ReleaseState =
  | { status: "loading" }
  | { status: "ready"; installers: Installers }
  | { status: "error" };

/** Reads the public releases list once; the page falls back to the releases link on error. */
export function useInstallers(): ReleaseState {
  const [state, setState] = useState<ReleaseState>({ status: "loading" });
  useEffect(() => {
    const controller = new AbortController();
    fetch(`https://api.github.com/repos/${REPO}/releases?per_page=20`, {
      headers: { Accept: "application/vnd.github+json" },
      signal: controller.signal,
    })
      .then((response) => {
        if (!response.ok) throw new Error(`GitHub API returned ${response.status}`);
        return response.json() as Promise<GhRelease[]>;
      })
      .then((releases) => setState({ status: "ready", installers: pickInstallers(releases) }))
      .catch((error: unknown) => {
        if (error instanceof DOMException && error.name === "AbortError") return;
        setState({ status: "error" });
      });
    return () => controller.abort();
  }, []);
  return state;
}

export function detectOs(): Os | null {
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = (nav.userAgentData?.platform ?? navigator.userAgent).toLowerCase();
  if (platform.includes("mac")) return "macos";
  if (platform.includes("win")) return "windows";
  if (platform.includes("linux") && !platform.includes("android")) return "linux";
  return null;
}

export function formatSize(bytes: number): string {
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}
