# ADR 0042: English and Spanish interface, and an About section

Status: accepted for implementation (owner request, 2026-11-29). Built and tested on Linux.

## Context

Mochi's screens were English only. The owner wants Spanish as well, chosen in Settings, and an About section that describes Mochi, links to the author's Ko-fi page, and explains the name.

## Decision

- **Languages.** The interface offers English and Spanish (neutral Latin American, informal "tú"). Settings → Appearance has a Language choice: System, English, or Español. System picks Spanish when the operating system's preferred languages put Spanish before English, and English otherwise.
- **Persistence.** The choice is a `language` setting in SQLite (`"system"`, `"en"`, or `"es"`), carried by `SettingsDto` beside the theme and saved through `update_settings`. A missing or unknown stored value reads as `"system"`. The frontend caches the choice in `localStorage` only to render the first frame in the right language, as it does for the theme.
- **Strings.** No i18n library. Each frontend module keeps an `en` and an `es` object of strings and formatter functions beside its code (`defineMessages` in `ui/src/i18n.tsx`); TypeScript requires Spanish to have every key English has. Components read them with `useMessages`, plain functions with `activeLanguage()`. Interpolation and plurals are functions, so word order and agreement stay correct in each language. Numbers and byte sizes use the language's locale; capture times keep their fixed `YYYY-MM-DD HH:MM` form.
- **Scope.** Text produced by Rust (error messages, setup and download progress, warnings, backend option notes, native dialog titles) and AI-written descriptions and tags stay in English for now. Moving Rust messages to stable codes the frontend translates is future work.
- **About.** Settings ends with an About section: what Mochi does, why it is called Mochi (short for *mochuelo*, the Venezuelan name for small owls; the logo is an owl), and a **Support on Ko-fi** button. The button calls `open_support_page`, a command that opens the fixed address `https://ko-fi.com/v1nceent` in the default browser through `mochi_platform::open_web_page`, which accepts only `https://` addresses. The frontend cannot pass an address, so the capability grants no general URL or shell access.

## Consequences

- Every new user-visible string needs both languages; the type check fails if Spanish is missing a key.
- Changing the language re-renders the open screen in place; nothing is reloaded and no library state is lost.
- Users who choose Spanish still see some English from Rust messages until those are translated.
