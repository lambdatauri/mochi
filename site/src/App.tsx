import { useMemo, type ReactNode } from "react";
import {
  features,
  privacyPoints,
  RELEASES_URL,
  REPO_URL,
  screenshots,
  steps,
  type Screenshot,
} from "./content";
import {
  detectOs,
  formatSize,
  useInstallers,
  type Installer,
  type Os,
  type ReleaseState,
} from "./releases";

const OS_LABEL: Record<Os, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };
const OS_REQUIREMENT: Record<Os, string> = {
  windows: "Windows 11 x64 · per-user install",
  macos: "Apple silicon and Intel",
  linux: "x64 AppImage · Ubuntu 22.04 or newer (glibc 2.35+)",
};

export function App() {
  const releases = useInstallers();
  const os = useMemo(detectOs, []);
  const hero = screenshots[0];
  const tour = screenshots.slice(1);

  return (
    <div className="min-h-screen bg-cream-50 font-sans text-ink-900 antialiased dark:bg-ink-950 dark:text-cream-100">
      <Header />
      <main>
        <section className="relative overflow-hidden">
          <div
            aria-hidden
            className="pointer-events-none absolute inset-x-0 top-0 -z-0 h-[32rem] bg-[radial-gradient(60%_60%_at_50%_0%,var(--color-cream-200),transparent)] dark:bg-[radial-gradient(60%_60%_at_50%_0%,color-mix(in_srgb,var(--color-bark-700)_35%,transparent),transparent)]"
          />
          <div className="relative mx-auto max-w-6xl px-4 pt-16 pb-12 text-center sm:px-6 sm:pt-24">
            <img src="mochi.svg" alt="" width={88} height={88} className="mx-auto rounded-[22%] shadow-lg shadow-bark-700/20" />
            <h1 className="mx-auto mt-8 max-w-3xl font-display text-4xl leading-tight font-semibold tracking-tight text-balance sm:text-6xl">
              Find and organize your RAW photos with local AI
            </h1>
            <p className="mx-auto mt-6 max-w-2xl text-lg text-pretty text-ink-800/80 dark:text-cream-100/75">
              Mochi indexes your RAW and DNG library, builds fast previews, and describes every photo with a vision
              model that runs on your own computer. Your originals are never changed and never leave your disk.
            </p>
            <div className="mt-9 flex flex-col items-center justify-center gap-3 sm:flex-row">
              <PrimaryDownload releases={releases} os={os} />
              <a
                href="#how-it-works"
                className="rounded-full px-6 py-3 text-sm font-semibold text-bark-700 ring-1 ring-bark-700/25 transition hover:bg-bark-700/5 dark:text-honey-300 dark:ring-honey-300/30 dark:hover:bg-honey-300/10"
              >
                See how it works
              </a>
            </div>
            <p className="mt-4 text-xs text-ink-800/60 dark:text-cream-100/50">
              Free and open source · Apache-2.0 · Early preview for Windows 11
            </p>
          </div>
          {hero && (
            <div className="relative mx-auto max-w-6xl px-4 pb-20 sm:px-6">
              <AppWindow shot={hero} eager />
            </div>
          )}
        </section>

        <Section
          id="how-it-works"
          eyebrow="How it works"
          title="From a folder of RAW files to a searchable library"
          intro="Mochi does the slow work in the background, in bounded batches, and picks up where it left off after a restart."
        >
          <ol className="relative grid gap-6 md:grid-cols-5 md:gap-4">
            {steps.map((step, index) => (
              <li
                key={step.title}
                className="relative rounded-2xl bg-white/70 p-5 ring-1 ring-bark-700/10 dark:bg-ink-900 dark:ring-cream-100/10"
              >
                <span className="flex size-8 items-center justify-center rounded-full bg-bark-700 font-display text-sm font-semibold text-cream-100 dark:bg-honey-300 dark:text-ink-950">
                  {index + 1}
                </span>
                <h3 className="mt-4 font-semibold">{step.title}</h3>
                <p className="mt-2 text-sm leading-relaxed text-ink-800/80 dark:text-cream-100/75">{step.body}</p>
                <p className="mt-3 border-t border-bark-700/10 pt-3 text-xs leading-relaxed text-ink-800/60 dark:border-cream-100/10 dark:text-cream-100/55">
                  {step.detail}
                </p>
              </li>
            ))}
          </ol>
        </Section>

        {tour.length > 0 && (
          <Section id="tour" eyebrow="Tour" title="A closer look">
            <div className="grid gap-10">
              {tour.map((shot) => (
                <figure key={shot.src}>
                  <AppWindow shot={shot} />
                  <figcaption className="mt-4 text-center text-sm text-ink-800/70 dark:text-cream-100/65">
                    {shot.caption}
                  </figcaption>
                </figure>
              ))}
            </div>
          </Section>
        )}

        <Section id="features" eyebrow="Features" title="Built for photographers with big libraries">
          <div className="grid gap-px overflow-hidden rounded-2xl bg-bark-700/10 ring-1 ring-bark-700/10 sm:grid-cols-2 lg:grid-cols-4 dark:bg-cream-100/10 dark:ring-cream-100/10">
            {features.map((feature) => (
              <div key={feature.title} className="bg-cream-50 p-6 dark:bg-ink-950">
                <h3 className="font-semibold">{feature.title}</h3>
                <p className="mt-2 text-sm leading-relaxed text-ink-800/75 dark:text-cream-100/70">{feature.body}</p>
              </div>
            ))}
          </div>
        </Section>

        <Section id="privacy" eyebrow="Privacy" title="Your photos stay yours">
          <div className="grid gap-8 rounded-3xl bg-bark-700 p-8 text-cream-100 sm:p-12 md:grid-cols-[1fr_1.4fr] dark:bg-ink-900 dark:ring-1 dark:ring-cream-100/10">
            <p className="font-display text-2xl leading-snug text-balance sm:text-3xl">
              Everything Mochi learns about your photos is computed and stored on your own machine.
            </p>
            <ul className="grid gap-4">
              {privacyPoints.map((point) => (
                <li key={point} className="flex gap-3 text-sm leading-relaxed text-cream-100/85">
                  <CheckIcon />
                  <span>{point}</span>
                </li>
              ))}
            </ul>
          </div>
        </Section>

        <Section
          id="download"
          eyebrow="Download"
          title="Get Mochi"
          intro="Mochi is in early development. Installers are published on GitHub Releases with a SHA-256 checksum next to each file."
        >
          <Downloads releases={releases} os={os} />
        </Section>
      </main>
      <Footer />
    </div>
  );
}

function Header() {
  const links: [string, string][] = [
    ["How it works", "#how-it-works"],
    ["Features", "#features"],
    ["Privacy", "#privacy"],
    ["Download", "#download"],
  ];
  return (
    <header className="sticky top-0 z-20 border-b border-bark-700/10 bg-cream-50/80 backdrop-blur dark:border-cream-100/10 dark:bg-ink-950/80">
      <nav className="mx-auto flex h-14 max-w-6xl items-center gap-6 px-4 sm:px-6">
        <a href="#" className="flex items-center gap-2 font-semibold">
          <img src="mochi.svg" alt="" width={28} height={28} className="rounded-md" />
          Mochi
        </a>
        <div className="ml-auto hidden items-center gap-6 text-sm text-ink-800/75 md:flex dark:text-cream-100/70">
          {links.map(([label, href]) => (
            <a key={href} href={href} className="hover:text-bark-700 dark:hover:text-honey-300">
              {label}
            </a>
          ))}
        </div>
        <a
          href={REPO_URL}
          className="ml-auto flex items-center gap-2 rounded-full px-3 py-1.5 text-sm ring-1 ring-bark-700/20 hover:bg-bark-700/5 md:ml-0 dark:ring-cream-100/20 dark:hover:bg-cream-100/10"
        >
          <GitHubIcon />
          GitHub
        </a>
      </nav>
    </header>
  );
}

function Section(props: { id: string; eyebrow: string; title: string; intro?: string; children: ReactNode }) {
  return (
    <section id={props.id} className="scroll-mt-16 py-20 sm:py-24">
      <div className="mx-auto max-w-6xl px-4 sm:px-6">
        <div className="mx-auto mb-12 max-w-2xl text-center">
          <p className="text-xs font-semibold tracking-[0.2em] text-bark-500 uppercase dark:text-honey-300">
            {props.eyebrow}
          </p>
          <h2 className="mt-3 font-display text-3xl font-semibold tracking-tight text-balance sm:text-4xl">
            {props.title}
          </h2>
          {props.intro && (
            <p className="mt-4 text-pretty text-ink-800/75 dark:text-cream-100/70">{props.intro}</p>
          )}
        </div>
        {props.children}
      </div>
    </section>
  );
}

function AppWindow({ shot, eager = false }: { shot: Screenshot; eager?: boolean }) {
  return (
    <div className="overflow-hidden rounded-xl bg-white shadow-2xl ring-1 shadow-bark-900/20 ring-bark-700/15 dark:bg-ink-900 dark:shadow-black/50 dark:ring-cream-100/10">
      <div className="flex h-8 items-center gap-1.5 border-b border-bark-700/10 px-3 dark:border-cream-100/10">
        <span className="size-2.5 rounded-full bg-bark-700/20 dark:bg-cream-100/20" />
        <span className="size-2.5 rounded-full bg-bark-700/20 dark:bg-cream-100/20" />
        <span className="size-2.5 rounded-full bg-bark-700/20 dark:bg-cream-100/20" />
      </div>
      <img
        src={shot.src}
        alt={shot.alt}
        width={shot.width}
        height={shot.height}
        loading={eager ? "eager" : "lazy"}
        className="block h-auto w-full"
      />
    </div>
  );
}

function PrimaryDownload({ releases, os }: { releases: ReleaseState; os: Os | null }) {
  const installer = releases.status === "ready" && os ? releases.installers[os] : null;
  const className =
    "inline-flex items-center gap-2 rounded-full bg-bark-700 px-6 py-3 text-sm font-semibold text-cream-50 shadow-sm transition hover:bg-bark-600 dark:bg-honey-300 dark:text-ink-950 dark:hover:bg-honey-300/90";
  if (installer && os) {
    return (
      <a href={installer.url} className={className}>
        <DownloadIcon />
        Download for {OS_LABEL[os]}
        <span className="font-normal opacity-75">v{installer.version}</span>
      </a>
    );
  }
  return (
    <a href="#download" className={className}>
      <DownloadIcon />
      Download
    </a>
  );
}

function Downloads({ releases, os }: { releases: ReleaseState; os: Os | null }) {
  const order: Os[] = ["windows", "macos", "linux"];
  return (
    <div>
      <div className="grid gap-4 md:grid-cols-3">
        {order.map((target) => (
          <DownloadCard
            key={target}
            os={target}
            current={target === os}
            installer={releases.status === "ready" ? releases.installers[target] : null}
            loading={releases.status === "loading"}
          />
        ))}
      </div>
      <p className="mx-auto mt-8 max-w-2xl text-center text-sm text-ink-800/65 dark:text-cream-100/60">
        {releases.status === "error" ? "Could not reach GitHub to list installers. " : ""}
        All builds, release notes, and checksums are on{" "}
        <a href={RELEASES_URL} className="font-medium text-bark-700 underline underline-offset-4 dark:text-honey-300">
          GitHub Releases
        </a>
        . Preview installers are not code-signed yet, so Windows SmartScreen may ask you to confirm. AI models and
        runtimes are downloaded later from Settings, after you review them.
      </p>
    </div>
  );
}

function DownloadCard(props: { os: Os; current: boolean; installer: Installer | null; loading: boolean }) {
  const { os, current, installer, loading } = props;
  return (
    <div
      className={`flex flex-col rounded-2xl p-6 ring-1 ${
        current
          ? "bg-white ring-bark-700/40 dark:bg-ink-900 dark:ring-honey-300/40"
          : "bg-white/60 ring-bark-700/10 dark:bg-ink-900/60 dark:ring-cream-100/10"
      }`}
    >
      <div className="flex items-center gap-3">
        <OsIcon os={os} />
        <h3 className="text-lg font-semibold">{OS_LABEL[os]}</h3>
        {current && (
          <span className="ml-auto rounded-full bg-bark-700/10 px-2 py-0.5 text-xs text-bark-700 dark:bg-honey-300/15 dark:text-honey-300">
            Your system
          </span>
        )}
      </div>
      <p className="mt-2 text-sm text-ink-800/65 dark:text-cream-100/60">{OS_REQUIREMENT[os]}</p>
      <div className="mt-6 flex-1" />
      {loading ? (
        <div className="h-11 animate-pulse rounded-full bg-bark-700/10 dark:bg-cream-100/10" />
      ) : installer ? (
        <>
          <a
            href={installer.url}
            className="inline-flex items-center justify-center gap-2 rounded-full bg-bark-700 px-5 py-2.5 text-sm font-semibold text-cream-50 hover:bg-bark-600 dark:bg-honey-300 dark:text-ink-950 dark:hover:bg-honey-300/90"
          >
            <DownloadIcon />
            Download v{installer.version}
          </a>
          <p className="mt-3 text-center text-xs text-ink-800/60 dark:text-cream-100/55">
            {installer.name} · {formatSize(installer.size)}
            {installer.prerelease ? " · preview" : ""}
            {installer.checksumUrl && (
              <>
                {" · "}
                <a href={installer.checksumUrl} className="underline underline-offset-2">
                  SHA-256
                </a>
              </>
            )}
          </p>
        </>
      ) : (
        <p className="rounded-full bg-bark-700/5 px-5 py-2.5 text-center text-sm text-ink-800/60 dark:bg-cream-100/5 dark:text-cream-100/55">
          Not available yet
        </p>
      )}
    </div>
  );
}

function Footer() {
  return (
    <footer className="border-t border-bark-700/10 py-10 text-sm text-ink-800/65 dark:border-cream-100/10 dark:text-cream-100/55">
      <div className="mx-auto flex max-w-6xl flex-col items-center gap-4 px-4 sm:flex-row sm:px-6">
        <div className="flex items-center gap-2">
          <img src="mochi.svg" alt="" width={20} height={20} className="rounded" />
          <span>Mochi · Apache License 2.0</span>
        </div>
        <div className="flex flex-wrap justify-center gap-x-6 gap-y-2 sm:ml-auto">
          <a href={REPO_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
            Source code
          </a>
          <a href={`${REPO_URL}/tree/main/docs`} className="hover:text-bark-700 dark:hover:text-honey-300">
            Documentation
          </a>
          <a href={`${REPO_URL}/issues`} className="hover:text-bark-700 dark:hover:text-honey-300">
            Report an issue
          </a>
          <a href={RELEASES_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
            Releases
          </a>
        </div>
      </div>
    </footer>
  );
}

function CheckIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden className="mt-0.5 size-5 shrink-0 text-honey-300">
      <path
        fillRule="evenodd"
        d="M16.7 5.3a1 1 0 0 1 0 1.4l-8 8a1 1 0 0 1-1.4 0l-4-4a1 1 0 1 1 1.4-1.4L8 12.6l7.3-7.3a1 1 0 0 1 1.4 0Z"
        clipRule="evenodd"
      />
    </svg>
  );
}

function DownloadIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden className="size-4">
      <path d="M10 3v10m0 0-4-4m4 4 4-4M4 16h12" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function GitHubIcon() {
  return (
    <svg viewBox="0 0 16 16" fill="currentColor" aria-hidden className="size-4">
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8Z" />
    </svg>
  );
}

function OsIcon({ os }: { os: Os }) {
  const common = "size-6 text-bark-700 dark:text-honey-300";
  if (os === "windows") {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden className={common}>
        <path d="M3 5.5 10.5 4.5v7H3v-6Zm8.5-1.1L21 3v8.5h-9.5V4.4ZM3 12.5h7.5v7L3 18.5v-6Zm8.5 0H21V21l-9.5-1.4v-7.1Z" />
      </svg>
    );
  }
  if (os === "macos") {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden className={common}>
        <rect x="3" y="4" width="18" height="12" rx="1.5" />
        <path d="M8 20h8M12 16v4" strokeLinecap="round" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden className={common}>
      <rect x="3" y="4" width="18" height="14" rx="1.5" />
      <path d="m7 9 3 2.5L7 14M12 14h5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
