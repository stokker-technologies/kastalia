# Welcome to Kastalia

The built-in tour Kastalia opens on the first start and from Help > Welcome to Kastalia. It shows
every kind of block once, written as an ordinary Kastalia page, but it ships with the app and is in
none of the person's graphs. Installers put this folder beside the app as `welcome/`, next to the
organization pack and `whats-new/`.

- `pages/Welcome to Kastalia.md` is the page, an outline folder like `assets/showcase`: each `- `
  bullet is a block, written in Kastalia's own markup, with tabs for nesting.
- Pictures and files go in `assets/` and are shown with `![caption](../assets/name.png)`. Keep them
  few and small, since every installer carries them.
- When a new kind of block lands, add an example of it here.
- `KASTALIA_WELCOME=<folder>` makes the app read another folder, to preview a change in progress.
