/* ***
 *
 * Kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/**
 * The Documentation Site; `mise run docs:build` Sets Where It Is Served
 */

/* === Imports === */

// Standard Library Imports
import { fileURLToPath } from "node:url";

// Third Party Imports
import { unified } from "@astrojs/markdown-remark";
import starlight from "@astrojs/starlight";
import { defineConfig } from "astro/config";

// Local Imports
import { remarkGuides } from "./src/guides";
import { PAGES, type Page, SECTIONS, type Section } from "./src/pages";

/* === Constants === */

const REPOSITORY = "https://github.com/stokker-technologies/kastalia";

const root = fileURLToPath(new URL("../..", import.meta.url));
const base = process.env.DOCS_BASE ?? "/";
const source = `${REPOSITORY}/blob/${process.env.DOCS_REVISION ?? "dev"}/`;

/* === Private Functions === */

type Item = { slug: string; label: string } | { label: string; items: Item[] };

function item(entry: Page | Section): Item {
  if ("slug" in entry) {
    return { slug: entry.slug, label: entry.label };
  }
  return Array.isArray(entry.pages) ? { label: entry.label, items: entry.pages.map(item) } : item(entry.pages);
}

/* === Configuration === */

export default defineConfig({
  site: process.env.DOCS_SITE || undefined,
  base,
  outDir: "../../target/docs/site",
  trailingSlash: "always",
  // The Logos Come From `branding`, Outside the Site.
  vite: { server: { fs: { allow: [root] } } },
  redirects: Object.fromEntries(PAGES.flatMap(({ was, slug }) => (was ? [[`/${was}/`, `${base}${slug}/`]] : []))),
  markdown: { processor: unified({ remarkPlugins: [remarkGuides({ root, base, source })] }) },
  integrations: [
    starlight({
      title: "Kastalia",
      favicon: "/favicon.svg",
      logo: {
        light: "../../branding/simplified-free-light-plain.svg",
        dark: "../../branding/simplified-free-dark-plain.svg",
      },
      customCss: ["./src/theme.css"],
      // Code Takes Its Colours From the Theme File.
      expressiveCode: {
        customizeTheme(theme) {
          theme.fg = "var(--foreground)";
          theme.colors["editor.foreground"] = "var(--foreground)";
          theme.settings = [
            { scope: ["comment", "punctuation.definition.comment"], settings: { foreground: "var(--muted-foreground)" } },
            { scope: ["keyword", "storage", "constant.language"], settings: { foreground: "var(--link)" } },
            { scope: ["string", "entity.name", "support", "constant.numeric"], settings: { foreground: "var(--foreground)" } },
          ];
          return theme;
        },
        styleOverrides: {
          borderRadius: "var(--brand-radius)",
          borderColor: "var(--border)",
          codeBackground: "var(--muted)",
          codeForeground: "var(--foreground)",
          codeSelectionBackground: "var(--input)",
          frames: {
            editorBackground: "var(--muted)",
            terminalBackground: "var(--muted)",
            editorActiveTabBackground: "var(--muted)",
            editorActiveTabForeground: "var(--foreground)",
            editorTabBarBackground: "var(--background)",
            terminalTitlebarBackground: "var(--background)",
            terminalTitlebarForeground: "var(--foreground)",
            inlineButtonForeground: "var(--foreground)",
            inlineButtonBorder: "var(--input)",
            frameBoxShadowCssValue: "none",
          },
        },
      },
      social: [{ icon: "github", label: "Source", href: REPOSITORY }],
      sidebar: SECTIONS.map(item),
    }),
  ],
});
