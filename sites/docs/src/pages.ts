/* ***
 *
 * Kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/**
 * The Public Pages, in Sidebar Order
 *
 * A file that is not listed here is not on the site: links to it open the repository instead.
 * Harmos, Dokime and Kastalia share the sections and their order: Overview, Getting Started,
 * Tutorials, Guides, Reference, Roadmap, Changelog. One without pages is left out.
 */

/* === Types === */

export interface Page {
  /** The Markdown File, Relative to the Repository Root. */
  file: string;
  /** Its Address Under the Base Path; `index` Is the Base Path Itself. */
  slug: string;
  /** Its Name in the Sidebar. */
  label: string;
}

export interface Section {
  label: string;
  /** One Page Stands in the Sidebar by Itself; a List Becomes a Group, Which Can Hold Groups. */
  pages: Page | (Page | Section)[];
}

/* === Constants === */

export const SECTIONS: Section[] = [
  { label: "Overview", pages: { file: "docs/index.md", slug: "index", label: "Overview" } },
  { label: "Getting Started", pages: { file: "docs/getting-started.md", slug: "getting-started", label: "Getting Started" } },
  {
    label: "Guides",
    pages: [
      { file: "docs/usage.md", slug: "usage", label: "Using Kastalia" },
      { file: "docs/tasks.md", slug: "tasks", label: "Tasks and Time Logs" },
      { file: "docs/queries.md", slug: "queries", label: "Query Blocks" },
      { file: "docs/typst.md", slug: "typst", label: "Typst Projects" },
      { file: "docs/pdf-templates.md", slug: "pdf-templates", label: "PDF Export Templates" },
      { file: "docs/voice.md", slug: "voice", label: "Speech and Translation" },
      { file: "docs/onboarding.md", slug: "onboarding", label: "Accounts and Security" },
      { file: "docs/server.md", slug: "server", label: "Running a Server" },
      { file: "docs/mcp.md", slug: "mcp", label: "Agents (MCP)" },
      {
        label: "SDKs",
        pages: [
          { file: "sdk/python/README.md", slug: "python", label: "Python" },
          { file: "docs/sdk.md", slug: "sdk", label: "Graph Service" },
        ],
      },
    ],
  },
  {
    label: "Reference",
    pages: [
      { file: "docs/cli.md", slug: "cli", label: "Command Line" },
      { file: "docs/storage.md", slug: "storage", label: "Storage Format" },
      { file: "docs/policy.md", slug: "policy", label: "Organization Policy" },
      { file: "docs/updates.md", slug: "updates", label: "Updates" },
    ],
  },
  { label: "Changelog", pages: { file: "CHANGELOG.md", slug: "changelog", label: "Changelog" } },
];

export const PAGES: Page[] = SECTIONS.flatMap(pagesOf);

/* === Private Functions === */

function pagesOf(entry: Page | Section): Page[] {
  return "slug" in entry ? [entry] : [entry.pages].flat().flatMap(pagesOf);
}
