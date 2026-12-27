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
import { type Page, SECTIONS } from "./src/pages";

/* === Constants === */

const REPOSITORY = "https://github.com/stokker-technologies/kastalia";

const root = fileURLToPath(new URL("../..", import.meta.url));
const base = process.env.DOCS_BASE ?? "/";
const source = `${REPOSITORY}/blob/${process.env.DOCS_REVISION ?? "dev"}/`;

const link = ({ slug, label }: Page) => ({ slug, label });

/* === Configuration === */

export default defineConfig({
  site: process.env.DOCS_SITE || undefined,
  base,
  outDir: "../../target/docs/site",
  trailingSlash: "always",
  markdown: { processor: unified({ remarkPlugins: [remarkGuides({ root, base, source })] }) },
  integrations: [
    starlight({
      title: "Kastalia",
      favicon: "/favicon.svg",
      logo: {
        light: "./assets/logos/small-transparent-on-light.svg",
        dark: "./assets/logos/small-transparent-on-dark.svg",
      },
      customCss: ["./src/theme.css"],
      // Code Takes Its Colours From the Theme File.
      expressiveCode: { themes: ["github-dark-default", "github-light-default"], useStarlightUiThemeColors: true },
      social: [{ icon: "github", label: "GitHub", href: REPOSITORY }],
      sidebar: SECTIONS.map(({ label, pages }) => (Array.isArray(pages) ? { label, items: pages.map(link) } : link(pages))),
    }),
  ],
});
