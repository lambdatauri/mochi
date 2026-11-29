import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import { applyLanguage, cachedLanguage } from "./i18n";
import { ThemeProvider, cachedTheme } from "./useSettings";
import "./styles.css";

document.documentElement.dataset.theme = cachedTheme();
applyLanguage(cachedLanguage());
const root = document.getElementById("root");
if (root === null) throw new Error("missing #root element");
createRoot(root).render(
  <StrictMode>
    <ThemeProvider><App /></ThemeProvider>
  </StrictMode>,
);
