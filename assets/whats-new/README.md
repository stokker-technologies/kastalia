# What's New

The release notes Kastalia shows on the first start after an update, written as Kastalia pages so
they can show drawings, diagrams, pictures and animations. Installers put this folder beside the
app as `whats-new/`, next to the organization pack, so nothing of it lands in the person's data.

- `pages/<version>.md` holds one version's notes, such as `pages/0.1.8.md`. The file name is the
  version, as in `Cargo.toml`. It is an outline folder like `assets/showcase`: each `- ` bullet is a
  block, written in Kastalia's own markup, with tabs for nesting.
- Pictures and animated GIFs go in `assets/` and are shown with `![caption](../assets/name.gif)`.
  Drawings (```` ```drawing ````) and diagrams (```` ```d2 ````) are text and cost nothing; keep
  pictures few and small, since every installer carries them.
- The app shows every version newer than the one last seen and no newer than itself, newest first,
  under a heading each, at most ten. Help > What's New shows the ten latest again.
- Add the page for a release in its release PR, or before it. Keep about the last ten versions here
  and delete older pages.
- `KASTALIA_WHATS_NEW=<folder>` makes the app read another folder, to preview a page in progress.
