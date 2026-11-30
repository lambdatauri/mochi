import { useMemo, type ReactNode } from "react";
import {
  AUTHOR_SITE_URL,
  KOFI_URL,
  LANG_LABEL,
  LANGS,
  RELEASES_URL,
  REPO_URL,
  type Content,
  type Lang,
  type Screenshot,
} from "./content";
import { useLang } from "./i18n";
import {
  detectOs,
  formatSize,
  useInstallers,
  type Installer,
  type Os,
  type ReleaseState,
} from "./releases";

const OS_LABEL: Record<Os, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };

const card = "rounded-2xl bg-white/70 ring-1 ring-bark-700/10 dark:bg-ink-900 dark:ring-cream-100/10";
const muted = "text-ink-800/75 dark:text-cream-100/70";
const link = "font-medium text-bark-700 underline underline-offset-4 dark:text-honey-300";

export function App() {
  const { lang, t, setLang } = useLang();
  const releases = useInstallers();
  const os = useMemo(detectOs, []);
  const hero = t.screenshots[0];
  const tour = t.screenshots.slice(1);

  return (
    <div className="min-h-screen bg-cream-50 font-sans text-ink-900 antialiased dark:bg-ink-950 dark:text-cream-100">
      <Header t={t} lang={lang} setLang={setLang} />
      <main>
        <section className="relative overflow-hidden">
          <div
            aria-hidden
            className="pointer-events-none absolute inset-x-0 top-0 -z-0 h-[32rem] bg-[radial-gradient(60%_60%_at_50%_0%,var(--color-cream-200),transparent)] dark:bg-[radial-gradient(60%_60%_at_50%_0%,color-mix(in_srgb,var(--color-bark-700)_35%,transparent),transparent)]"
          />
          <div className="relative mx-auto max-w-6xl px-4 pt-16 pb-12 text-center sm:px-6 sm:pt-24">
            <img src="mochi.svg" alt="" width={88} height={88} className="mx-auto rounded-[22%] shadow-lg shadow-bark-700/20" />
            <h1 className="mx-auto mt-8 max-w-3xl font-display text-4xl leading-tight font-semibold tracking-tight text-balance sm:text-6xl">
              {t.hero.title}
            </h1>
            <p className="mx-auto mt-6 max-w-2xl text-lg text-pretty text-ink-800/80 dark:text-cream-100/75">
              {t.hero.body}
            </p>
            <div className="mt-9 flex flex-col items-center justify-center gap-3 sm:flex-row">
              <PrimaryDownload t={t} releases={releases} os={os} />
              <a
                href="#how-it-works"
                className="rounded-full px-6 py-3 text-sm font-semibold text-bark-700 ring-1 ring-bark-700/25 transition hover:bg-bark-700/5 dark:text-honey-300 dark:ring-honey-300/30 dark:hover:bg-honey-300/10"
              >
                {t.hero.howItWorks}
              </a>
            </div>
            <p className="mt-4 text-xs text-ink-800/60 dark:text-cream-100/50">{t.hero.tagline}</p>
          </div>
          {hero && (
            <div className="relative mx-auto max-w-6xl px-4 pb-20 sm:px-6">
              <AppWindow shot={hero} eager />
            </div>
          )}
        </section>

        <Section id="how-it-works" eyebrow={t.how.eyebrow} title={t.how.title} intro={t.how.intro}>
          <ol className="relative grid gap-6 md:grid-cols-5 md:gap-4">
            {t.how.steps.map((step, index) => (
              <li key={step.title} className={`relative p-5 ${card}`}>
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

        <FilesSection t={t} />

        <EditorsSection t={t} />

        {tour.length > 0 && (
          <Section id="tour" eyebrow={t.tour.eyebrow} title={t.tour.title}>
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

        <Section id="features" eyebrow={t.features.eyebrow} title={t.features.title}>
          <div className="grid gap-px overflow-hidden rounded-2xl bg-bark-700/10 ring-1 ring-bark-700/10 sm:grid-cols-2 lg:grid-cols-4 dark:bg-cream-100/10 dark:ring-cream-100/10">
            {t.features.list.map((feature) => (
              <div key={feature.title} className="bg-cream-50 p-6 dark:bg-ink-950">
                <h3 className="font-semibold">{feature.title}</h3>
                <p className={`mt-2 text-sm leading-relaxed ${muted}`}>{feature.body}</p>
              </div>
            ))}
          </div>
        </Section>

        <Section id="privacy" eyebrow={t.privacy.eyebrow} title={t.privacy.title}>
          <div className="grid gap-8 rounded-3xl bg-bark-700 p-8 text-cream-100 sm:p-12 md:grid-cols-[1fr_1.4fr] dark:bg-ink-900 dark:ring-1 dark:ring-cream-100/10">
            <p className="font-display text-2xl leading-snug text-balance sm:text-3xl">{t.privacy.lead}</p>
            <ul className="grid gap-4">
              {t.privacy.points.map((point) => (
                <li key={point} className="flex gap-3 text-sm leading-relaxed text-cream-100/85">
                  <CheckIcon />
                  <span>{point}</span>
                </li>
              ))}
            </ul>
          </div>
        </Section>

        <AboutSection t={t} />

        <Section id="download" eyebrow={t.download.eyebrow} title={t.download.title} intro={t.download.intro}>
          <Downloads t={t} releases={releases} os={os} />
        </Section>
      </main>
      <Footer t={t} />
    </div>
  );
}

function Header({ t, lang, setLang }: { t: Content; lang: Lang; setLang: (lang: Lang) => void }) {
  const links: [string, string][] = [
    [t.nav.howItWorks, "#how-it-works"],
    [t.nav.files, "#files"],
    [t.nav.editors, "#editors"],
    [t.nav.features, "#features"],
    [t.nav.about, "#about"],
    [t.nav.download, "#download"],
  ];
  return (
    <header className="sticky top-0 z-20 border-b border-bark-700/10 bg-cream-50/80 backdrop-blur dark:border-cream-100/10 dark:bg-ink-950/80">
      <nav className="mx-auto flex h-14 max-w-6xl items-center gap-6 px-4 sm:px-6">
        <a href="#" className="flex items-center gap-2 font-semibold">
          <img src="mochi.svg" alt="" width={28} height={28} className="rounded-md" />
          Mochi
        </a>
        <div className="ml-auto hidden items-center gap-5 text-sm text-ink-800/75 lg:flex dark:text-cream-100/70">
          {links.map(([label, href]) => (
            <a key={href} href={href} className="hover:text-bark-700 dark:hover:text-honey-300">
              {label}
            </a>
          ))}
        </div>
        <div className="ml-auto flex items-center gap-2 lg:ml-0">
          <LanguageSwitch t={t} lang={lang} setLang={setLang} />
          <a
            href={REPO_URL}
            aria-label="GitHub"
            className="flex items-center gap-2 rounded-full px-3 py-1.5 text-sm ring-1 ring-bark-700/20 hover:bg-bark-700/5 dark:ring-cream-100/20 dark:hover:bg-cream-100/10"
          >
            <GitHubIcon />
            <span className="hidden sm:inline">GitHub</span>
          </a>
        </div>
      </nav>
    </header>
  );
}

function LanguageSwitch({ t, lang, setLang }: { t: Content; lang: Lang; setLang: (lang: Lang) => void }) {
  return (
    <div role="group" aria-label={t.nav.language} className="flex rounded-full p-0.5 text-xs font-semibold ring-1 ring-bark-700/20 dark:ring-cream-100/20">
      {LANGS.map((value) => (
        <button
          key={value}
          type="button"
          lang={value}
          aria-pressed={lang === value}
          title={LANG_LABEL[value]}
          onClick={() => setLang(value)}
          className={`rounded-full px-2.5 py-1 uppercase transition ${
            lang === value
              ? "bg-bark-700 text-cream-50 dark:bg-honey-300 dark:text-ink-950"
              : "text-ink-800/70 hover:text-bark-700 dark:text-cream-100/65 dark:hover:text-honey-300"
          }`}
        >
          {value}
        </button>
      ))}
    </div>
  );
}

function FilesSection({ t }: { t: Content }) {
  const f = t.files;
  return (
    <Section id="files" eyebrow={f.eyebrow} title={f.title} intro={f.intro}>
      <div className="grid items-stretch gap-4 md:grid-cols-[1fr_auto_1fr]">
        <FolderCard label={f.libraryLabel} title={f.libraryTitle} lines={f.libraryItems} note={f.libraryNote} icon={<LockIcon />} />
        <div aria-hidden className="flex items-center justify-center text-bark-500 dark:text-honey-300">
          <span className="flex size-10 items-center justify-center rounded-full bg-bark-700/10 dark:bg-honey-300/10">
            <ArrowIcon />
          </span>
        </div>
        <FolderCard label={f.mochiLabel} title={f.mochiTitle} lines={f.mochiItems} note={f.mochiNote} icon={<SparkIcon />} accent />
      </div>
      <div className="mt-10 grid gap-6 sm:grid-cols-2 lg:grid-cols-4">
        {f.points.map((point) => (
          <div key={point.title} className="flex gap-3">
            <span className="mt-0.5 text-bark-700 dark:text-honey-300">
              <CheckIcon tone="inherit" />
            </span>
            <div>
              <h3 className="font-semibold">{point.title}</h3>
              <p className={`mt-1.5 text-sm leading-relaxed ${muted}`}>{point.body}</p>
            </div>
          </div>
        ))}
      </div>
    </Section>
  );
}

function FolderCard(props: { label: string; title: string; lines: string[]; note: string; icon: ReactNode; accent?: boolean }) {
  return (
    <div
      className={`flex flex-col p-6 ${card} ${props.accent ? "ring-bark-700/30 dark:ring-honey-300/30" : ""}`}
    >
      <div className="flex items-center gap-2">
        <span className="text-bark-700 dark:text-honey-300">{props.icon}</span>
        <h3 className="font-semibold">{props.title}</h3>
        <span className="ml-auto shrink-0 rounded-full whitespace-nowrap bg-bark-700/10 px-2 py-0.5 text-xs text-bark-700 dark:bg-honey-300/15 dark:text-honey-300">
          {props.label}
        </span>
      </div>
      <pre className="mt-4 overflow-x-auto rounded-lg bg-cream-100/70 p-4 font-mono text-xs leading-relaxed text-ink-800/85 dark:bg-ink-950 dark:text-cream-100/80">
        {props.lines.join("\n")}
      </pre>
      <p className="mt-4 text-sm leading-relaxed text-ink-800/70 dark:text-cream-100/65">{props.note}</p>
    </div>
  );
}

function EditorsSection({ t }: { t: Content }) {
  const e = t.editors;
  return (
    <Section id="editors" eyebrow={e.eyebrow} title={e.title} intro={e.intro}>
      <div className="grid gap-4 md:grid-cols-3">
        {e.list.map((editor) => (
          <div key={editor.name} className={`flex flex-col p-6 ${card}`}>
            <h3 className="text-lg font-semibold">{editor.name}</h3>
            <p className="mt-1 text-xs font-semibold tracking-wide text-bark-500 uppercase dark:text-honey-300">
              {editor.how}
            </p>
            <p className={`mt-3 text-sm leading-relaxed ${muted}`}>{editor.body}</p>
          </div>
        ))}
      </div>
      <p className="mx-auto mt-8 max-w-2xl text-center text-sm text-ink-800/65 dark:text-cream-100/60">{e.note}</p>
    </Section>
  );
}

function AboutSection({ t }: { t: Content }) {
  const a = t.about;
  return (
    <Section id="about" eyebrow={a.eyebrow} title={a.title}>
      <div className="grid gap-4 md:grid-cols-3">
        <div className={`p-6 ${card}`}>
          <h3 className="flex items-center gap-2 font-semibold">
            <HeartIcon />
            {a.madeWith}
          </h3>
          <p className={`mt-3 text-sm leading-relaxed ${muted}`}>{a.madeWithBody}</p>
          <a href={AUTHOR_SITE_URL} className={`mt-4 inline-block text-sm ${link}`}>
            {a.siteLink}
          </a>
        </div>
        <div className={`p-6 ${card}`}>
          <h3 className="flex items-center gap-2 font-semibold">
            <img src="mochi.svg" alt="" width={20} height={20} className="rounded" />
            {a.whyTitle}
          </h3>
          <p className={`mt-3 text-sm leading-relaxed ${muted}`}>{a.whyBody}</p>
        </div>
        <div className={`flex flex-col p-6 ${card}`}>
          <h3 className="flex items-center gap-2 font-semibold">
            <CupIcon />
            {a.supportTitle}
          </h3>
          <p className={`mt-3 text-sm leading-relaxed ${muted}`}>{a.supportBody}</p>
          <div className="mt-5 flex-1" />
          <a
            href={KOFI_URL}
            className="inline-flex items-center justify-center gap-2 self-start rounded-full bg-bark-700 px-5 py-2.5 text-sm font-semibold text-cream-50 hover:bg-bark-600 dark:bg-honey-300 dark:text-ink-950 dark:hover:bg-honey-300/90"
          >
            <CupIcon />
            {a.supportButton}
          </a>
        </div>
      </div>
    </Section>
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
          {props.intro && <p className={`mt-4 text-pretty ${muted}`}>{props.intro}</p>}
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

function PrimaryDownload({ t, releases, os }: { t: Content; releases: ReleaseState; os: Os | null }) {
  const installer = releases.status === "ready" && os ? releases.installers[os] : null;
  const className =
    "inline-flex items-center gap-2 rounded-full bg-bark-700 px-6 py-3 text-sm font-semibold text-cream-50 shadow-sm transition hover:bg-bark-600 dark:bg-honey-300 dark:text-ink-950 dark:hover:bg-honey-300/90";
  if (installer && os) {
    return (
      <a href={installer.url} className={className}>
        <DownloadIcon />
        {t.download.buttonFor(OS_LABEL[os])}
        <span className="font-normal opacity-75">v{installer.version}</span>
      </a>
    );
  }
  return (
    <a href="#download" className={className}>
      <DownloadIcon />
      {t.download.button}
    </a>
  );
}

function Downloads({ t, releases, os }: { t: Content; releases: ReleaseState; os: Os | null }) {
  const order: Os[] = ["windows", "macos", "linux"];
  return (
    <div>
      <div className="grid gap-4 md:grid-cols-3">
        {order.map((target) => (
          <DownloadCard
            key={target}
            t={t}
            os={target}
            current={target === os}
            installer={releases.status === "ready" ? releases.installers[target] : null}
            loading={releases.status === "loading"}
          />
        ))}
      </div>
      <p className="mx-auto mt-8 max-w-2xl text-center text-sm text-ink-800/65 dark:text-cream-100/60">
        {releases.status === "error" ? t.download.unreachable : ""}
        {t.download.allBuilds}{" "}
        <a href={RELEASES_URL} className={link}>
          {t.download.releasesLink}
        </a>
        . {t.download.unsigned}
      </p>
    </div>
  );
}

function DownloadCard(props: { t: Content; os: Os; current: boolean; installer: Installer | null; loading: boolean }) {
  const { t, os, current, installer, loading } = props;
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
            {t.download.yourSystem}
          </span>
        )}
      </div>
      <p className="mt-2 text-sm text-ink-800/65 dark:text-cream-100/60">{t.download.requirements[os]}</p>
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
            {t.download.button} v{installer.version}
          </a>
          <p className="mt-3 text-center text-xs text-ink-800/60 dark:text-cream-100/55">
            {installer.name} · {formatSize(installer.size)}
            {installer.prerelease ? ` · ${t.download.preview}` : ""}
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
          {t.download.notAvailable}
        </p>
      )}
    </div>
  );
}

function Footer({ t }: { t: Content }) {
  const f = t.footer;
  return (
    <footer className="border-t border-bark-700/10 py-10 text-sm text-ink-800/65 dark:border-cream-100/10 dark:text-cream-100/55">
      <div className="mx-auto flex max-w-6xl flex-col items-center gap-4 px-4 sm:flex-row sm:px-6">
        <div className="flex flex-col items-center gap-1 sm:items-start">
          <div className="flex items-center gap-2">
            <img src="mochi.svg" alt="" width={20} height={20} className="rounded" />
            <span>Mochi · {f.license}</span>
          </div>
          <span className="text-xs">
            {f.madeBy}{" "}
            <a href={AUTHOR_SITE_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
              v1nceent
            </a>
            {" · "}
            <a href={KOFI_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
              Ko-fi
            </a>
          </span>
        </div>
        <div className="flex flex-wrap justify-center gap-x-6 gap-y-2 sm:ml-auto">
          <a href={REPO_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
            {f.source}
          </a>
          <a href={`${REPO_URL}/tree/main/docs`} className="hover:text-bark-700 dark:hover:text-honey-300">
            {f.docs}
          </a>
          <a href={`${REPO_URL}/issues`} className="hover:text-bark-700 dark:hover:text-honey-300">
            {f.issues}
          </a>
          <a href={RELEASES_URL} className="hover:text-bark-700 dark:hover:text-honey-300">
            {f.releases}
          </a>
        </div>
      </div>
    </footer>
  );
}

function LockIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden className="size-5">
      <rect x="4" y="9" width="12" height="8" rx="1.5" />
      <path d="M7 9V6.5a3 3 0 0 1 6 0V9" strokeLinecap="round" />
    </svg>
  );
}

function SparkIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden className="size-5">
      <path d="M3 6.5A1.5 1.5 0 0 1 4.5 5H8l1.5 2h6A1.5 1.5 0 0 1 17 8.5v6a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5v-8Z" strokeLinejoin="round" />
    </svg>
  );
}

function ArrowIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden className="size-5 rotate-90 md:rotate-0">
      <path d="M4 10h11m0 0-4-4m4 4-4 4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function HeartIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden className="size-5 text-bark-700 dark:text-honey-300">
      <path d="M10 17.2 8.9 16.2C4.8 12.5 2 10 2 7a4 4 0 0 1 4-4c1.5 0 3 .7 4 1.9A5.3 5.3 0 0 1 14 3a4 4 0 0 1 4 4c0 3-2.8 5.5-6.9 9.2L10 17.2Z" />
    </svg>
  );
}

function CupIcon() {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden className="size-5">
      <path d="M3.5 7.5h10v4.5a4 4 0 0 1-4 4h-2a4 4 0 0 1-4-4V7.5Zm10 1h1.5a2 2 0 0 1 0 4h-1.6M6.5 2.5v2m3-2v2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function CheckIcon({ tone = "honey" }: { tone?: "honey" | "inherit" }) {
  return (
    <svg
      viewBox="0 0 20 20"
      fill="currentColor"
      aria-hidden
      className={`mt-0.5 size-5 shrink-0 ${tone === "honey" ? "text-honey-300" : ""}`}
    >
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
