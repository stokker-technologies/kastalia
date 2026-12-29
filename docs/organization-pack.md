# Organization Pack

The organization pack is the app's look and display identity as data: its name, logos, icon, fonts, themes and
suggested servers. It is the `organization` folder beside the app, where an organization or a person changes it
for everyone who runs that install. The default pack is
[`assets/organization`](../assets/organization).

## Files

| Path | Holds |
| --- | --- |
| `organization.toml` | The manifest (below) |
| `themes/` | Colour themes in the theme file format; every file is offered, the light and dark ones first |
| `logos/` | Logos with no background: `detailed-free` is the full logo and `simplified-free` the same logo with less detail, `-light` for light surfaces and `-dark` for dark ones. In the default pack they are copies from [`branding`](../branding) |
| `icons/` | The app icon: `icon.svg` and its 1024 px export `icon.png`, the master a branded build makes every app icon from. In the default pack `mise run icons` draws both from [`branding/logo.svg`](../branding/logo.svg). `icon-small.svg` and its export `icon-small.png` are optional: a simpler drawing for the sizes up to 64 px |
| `fonts/` | Optional TTF, OTF or TTC faces the manifest's families name |

## Manifest

| Manifest key | Effect |
| --- | --- |
| `[app] label` | The app's name in the sidebar, window title, menus, About dialog, prompts and installers |
| `[app] title_template` | The window title; `{app}` is the label |
| `[app.organization] name`, `unit`, `website` | "Provided by" in the About dialog, linked when `website` is `https://`; the installers' publisher. A pack under another label also says it is based on Kastalia |
| `[app.artwork] application` | The 1024 px PNG app icon: the Linux window icon at run time, and every installer and executable icon when a build is branded with the pack |
| `[app.logos.<treatment>] on_light`, `on_dark` | The logos the sidebar, About dialog and lock screen draw |
| `[theme] light`, `dark` | The themes the System choice follows, also what `base` names in theme files |
| `[theme.fonts] sans`, `serif`, `mono`, `files` | Families for interface and block text, headings and names, and code; `files` registers the pack's faces. Roboto, Roboto Slab and Roboto Mono are built in |
| `[theme.corner_radii] base`, `lg` | Control and card radii in pixels, 0 to 24 |
| `[updates] mode`, `feed` | Defaults: `automatic` or `manual`, and the release feed or `"none"` (see [Update Feed](updates.md#choosing-the-feed)) |
| `[[servers]] name`, `url`, `description`, `default`, `hosted` | Servers Add Server suggests; a click fills in the address, and `default` opens the dialog with it. `hosted` also offers it on the first screen. Signing in still takes a code, a login or another device's approval |
| `[installer] header_image`, `sidebar_image` | BMP images for the Windows setup's header (150 x 57) and Welcome and Finish pages (164 x 314) |

## Where It Is

The app takes the folder `KASTALIA_ORGANIZATION` names, else the first with an `organization.toml` among
`organization` beside the executable (Windows installers and portable archives), `../Resources/organization`
(macOS) and `../lib/kastalia/organization` (deb, rpm and AppImage). A missing or invalid file costs only that
file: the default takes its place and the status bar names it. Paths stay inside the pack.

What the pack cannot change is the executable's identity: its identifier, binary name, data and
settings folders, `kastalia://` links and the update signing key stay compiled in, as do the
Typst and PDF export fonts.

Installers own the installed pack, so reinstalling or updating restores the shipped files; themes
meant to survive updates belong in the settings folder's [`themes`](themes.md).

## Pack or Policy

The pack only ships things and sets defaults; it enforces nothing. What an organization enforces
(plugin allowlists, allowed servers, locked settings) is the [organization policy](policy.md)'s job, an
administrator-only file. Settings hold the person's
choices within that policy. Policy wins, then the person's settings, then the pack, then the
built-in defaults.

## Branded Builds

`mise run package --organization <folder>` builds installers that carry another pack. The script
checks the pack (a label, an `application` PNG, BMP installer images, paths inside the pack, no
links), copies it to `target/organization/pack` and makes the app icons from its artwork with
`tools/scripts/icons.py`. The build then takes the pack's label as the product name of every
installer and of the Windows executable's version resource, its organization as the publisher and
company, its icons everywhere the default ones go, and its installer images in the Windows setup.
A branded pack that names no `[updates] feed` ships with `feed = "none"`, no update feed at all,
because the project's releases would replace the organization's build with the default one; an
organization that runs its own feed names it, and signs its releases with its own key through
`KASTALIA_UPDATE_KEY` at build time.
