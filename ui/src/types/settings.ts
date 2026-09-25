export type Theme = "system" | "light" | "dark";

export type SettingsDto = {
  theme: Theme;
  backend: "cpu" | "cuda";
  activeModelProfile: string | null;
  analysisPaused: boolean;
};
