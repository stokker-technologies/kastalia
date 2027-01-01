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
 * Tutorials, Guides, Reference, Explanation, Roadmap, Changelog. One without pages is left out.
 * Each page does one job (https://diataxis.fr), Getting Started holds only the installation and a
 * quickstart, and what is for contributors comes last in its section.
 */

/* === Types === */

export interface Page {
  /** The Markdown File, Relative to the Repository Root. */
  file: string;
  /** Its Address Under the Base Path; `index` Is the Base Path Itself. */
  slug: string;
  /** Its Name in the Sidebar. */
  label: string;
  /** The Address It Had Before, Which Now Leads to It. */
  was?: string;
}

export interface Section {
  label: string;
  /** One Page Stands in the Sidebar by Itself; a List Becomes a Group, Which Can Hold Groups. */
  pages: Page | (Page | Section)[];
}

/* === Constants === */

export const SECTIONS: Section[] = [
  { label: "Overview", pages: { file: "docs/index.md", slug: "index", label: "Overview" } },
  {
    label: "Getting Started",
    pages: [
      { file: "docs/installation.md", slug: "getting-started/installation", label: "Installation", was: "getting-started" },
      { file: "docs/quickstart.md", slug: "getting-started/quickstart", label: "Quickstart" },
    ],
  },
  {
    label: "Guides",
    pages: [
      { file: "docs/pages-and-graphs.md", slug: "guides/pages-and-graphs", label: "Pages and Graphs", was: "usage" },
      { file: "docs/importing.md", slug: "guides/importing", label: "Bringing Your Notes" },
      { file: "docs/tasks.md", slug: "guides/tasks", label: "Tasks and Time Logs", was: "tasks" },
      { file: "docs/recordings.md", slug: "guides/recordings", label: "Playing Recordings" },
      { file: "docs/voice.md", slug: "guides/voice", label: "Speech and Translation", was: "voice" },
      { file: "docs/themes.md", slug: "guides/themes", label: "Themes" },
      { file: "docs/backups.md", slug: "guides/backups", label: "Backups" },
      { file: "docs/updating.md", slug: "guides/updating", label: "Updating Kastalia" },
      {
        label: "Typst and Publishing",
        pages: [
          { file: "docs/typst.md", slug: "guides/typst", label: "Typst Projects", was: "typst" },
          { file: "docs/citations.md", slug: "guides/citations", label: "Citations" },
          { file: "docs/anki.md", slug: "guides/anki", label: "Anki Notes" },
          { file: "docs/pdf-templates.md", slug: "guides/pdf-templates", label: "PDF Export Templates", was: "pdf-templates" },
          { file: "docs/websites.md", slug: "guides/websites", label: "Publishing a Website" },
        ],
      },
      {
        label: "Sync and Servers",
        pages: [
          { file: "docs/accounts.md", slug: "guides/accounts", label: "Accounts and Security", was: "onboarding" },
          { file: "docs/server.md", slug: "guides/server", label: "Running a Server", was: "server" },
        ],
      },
      { file: "docs/agents.md", slug: "guides/agents", label: "Connecting an Agent" },
      {
        label: "SDKs",
        pages: [
          { file: "sdk/rust/README.md", slug: "guides/sdks/rust", label: "Rust" },
          { file: "sdk/python/README.md", slug: "guides/sdks/python", label: "Python", was: "python" },
        ],
      },
      { file: "CONTRIBUTING.md", slug: "guides/contributing", label: "Contributing" },
    ],
  },
  {
    label: "Reference",
    pages: [
      { file: "docs/syntax.md", slug: "reference/syntax", label: "Syntax" },
      { file: "docs/keyboard.md", slug: "reference/keyboard", label: "Keyboard Shortcuts" },
      { file: "docs/queries.md", slug: "reference/queries", label: "Query Language", was: "queries" },
      { file: "docs/task-properties.md", slug: "reference/task-properties", label: "Task Properties" },
      { file: "docs/cli.md", slug: "reference/cli", label: "Command Line", was: "cli" },
      { file: "docs/rust.md", slug: "reference/rust", label: "Rust API" },
      { file: "docs/python.md", slug: "reference/python", label: "Python API" },
      { file: "docs/mcp.md", slug: "reference/mcp", label: "MCP Server", was: "mcp" },
      { file: "docs/sdk.md", slug: "reference/graph-service", label: "Graph Service", was: "sdk" },
      { file: "docs/storage.md", slug: "reference/storage", label: "Storage Format", was: "storage" },
      { file: "docs/server-settings.md", slug: "reference/server-settings", label: "Server Settings" },
      { file: "docs/organization-pack.md", slug: "reference/organization-pack", label: "Organization Pack" },
      { file: "docs/policy.md", slug: "reference/policy", label: "Organization Policy", was: "policy" },
      { file: "docs/updates.md", slug: "reference/updates", label: "Update Feed", was: "updates" },
    ],
  },
  {
    label: "Explanation",
    pages: [
      { file: "docs/how-kastalia-works.md", slug: "explanation/how-kastalia-works", label: "How Kastalia Works" },
      { file: "docs/sync-and-encryption.md", slug: "explanation/sync-and-encryption", label: "Sync and Encryption" },
    ],
  },
  { label: "Changelog", pages: { file: "CHANGELOG.md", slug: "changelog", label: "Changelog" } },
];

export const PAGES: Page[] = SECTIONS.flatMap(pagesOf);

/* === Private Functions === */

function pagesOf(entry: Page | Section): Page[] {
  return "slug" in entry ? [entry] : [entry.pages].flat().flatMap(pagesOf);
}
