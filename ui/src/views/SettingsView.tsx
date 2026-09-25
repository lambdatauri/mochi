import { useSettings } from "../useSettings";
import type { Theme } from "../types/settings";

const themes: { value: Theme; label: string }[] = [
  { value: "system", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

export function SettingsView() {
  const { settings, setTheme } = useSettings();
  return <section className="page settings-page">
    <h1>Settings</h1>
    <section className="settings-section" aria-labelledby="appearance-title">
      <h2 id="appearance-title">Appearance</h2>
      <p className="muted">Choose how Loupe looks.</p>
      <div className="theme-segments" role="radiogroup" aria-label="Theme">
        {themes.map(({ value, label }) => <label key={value} className="theme-segment">
          <input type="radio" name="theme" value={value} checked={settings.theme === value}
            onChange={() => setTheme(value)} />
          <span>{label}</span>
        </label>)}
      </div>
    </section>
    <section className="settings-section">
      <h2>AI model</h2><p className="muted">Coming soon</p>
    </section>
    <section className="settings-section">
      <h2>Processing hardware</h2><p className="muted">Coming soon</p>
    </section>
  </section>;
}
