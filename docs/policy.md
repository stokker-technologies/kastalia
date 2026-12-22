# Organization Policy

An organization that deploys Kastalia needs some rules enforced: which plugins may run, which
servers graphs may sync with, and which settings people may not change. This page designs that
policy. It is not built yet.

## Who Decides What

| Piece | Answers | Where it lives | Enforces |
| --- | --- | --- | --- |
| [Organization pack](architecture.md#organization-pack) | What does this build ship with? | `organization/` beside the app | Nothing: branding, defaults, server presets, bundled plugins |
| Policy | What is allowed on this computer? | An administrator-only file | Plugin allow and block lists, allowed servers, locked settings |
| Settings | What does this person prefer? | `settings.toml` in the settings folder | Nothing; locked rows show the policy's value |
| Graph settings | What belongs to this graph? | The graph | Travels with the graph |
| Server settings | How does this server run, and who may use it? | The server's instance settings | The server's own access rules |

For a personal setting, the policy wins, then the person's settings, then the pack, then the
built-in default. The pack never locks anything, and the policy never ships anything.

The policy is not in the pack because the pack is not under the administrator's control: on
Windows the setup installs per user into the person's own folder, and `KASTALIA_ORGANIZATION`
points the app at any pack. It is not in Settings because people write their settings.

## Where It Lives

| System | Location |
| --- | --- |
| Windows | `%ProgramData%\Kastalia\policy.toml` |
| macOS | `/Library/Application Support/Kastalia/policy.toml` |
| Linux | `/etc/kastalia/policy.toml` |

IT puts the file there with its usual tools (Intune, Group Policy files, Jamf, Ansible). The app
reads it at launch and never writes it. No file means no policy. Debug builds also read
`KASTALIA_POLICY`, for tests; release builds ignore that variable, so a person cannot point the app
at a laxer policy.

On Windows a normal user can create files in `ProgramData` but cannot change one an administrator
created. The policy therefore only ever restricts: a policy file a person wrote themselves can
only take things away from them. No policy key grants trust that the app would otherwise refuse,
such as running an unsigned plugin outside Developer Mode.

A policy the app cannot read or parse fails closed: plugins do not start, Add Server is refused and
Settings says that the policy is broken and names the file. Unknown keys are errors, so a typo does
not quietly drop a rule.

Group Policy registry values (`HKLM\Software\Policies\Kastalia`) and macOS configuration profiles
are a later step, mapped onto the same keys.

## The File

```toml
[plugins]
# Only these may install or run. When `allow` is set, everything else is blocked.
allow = [
  "publisher:ed25519:5f3a…",                    # everything this publisher signs
  "publisher:ed25519:5f3a…/org.example.anki",   # one plugin of that publisher
  "digest:sha256:9c1e…",                         # one exact package, for internal unsigned builds
]
block = ["publisher:ed25519:77b0…"]             # always wins over allow
install = false          # people may not install plugins themselves; bundled ones still install
developer_mode = false   # Settings > Plugins > Developer Mode stays off

[servers]
allow = ["sync.example.com", "*.example.com"]   # Add Server, share links and Publish to Server
share_from_this_pc = false                       # Share From This PC stays off

[updates]
mode = "automatic"       # automatic, manual or off; locks the Update Automatically row
feed = "https://updates.example.com/kastalia/latest.json"   # locks the feed

[agents]
pairing = false          # no new agents may pair; the MCP endpoint stays closed

[settings]
# Any personal setting by its settings.toml key, locked to this value.
"lock.enabled" = true
"lock.after" = 5
```

### Plugins

Plugins are matched by who signed them and what they are, never by name, which anyone can copy:

- `publisher:<key>` matches every package signed by that publisher key; `publisher:<key>/<id>`
  matches one package id of that publisher. The key is the one approval already pins.
- `digest:sha256:<hex>` matches one exact package. It is the only way to name an unsigned plugin,
  so an organization can allow an internal build without allowing every unsigned plugin.

Signed distribution is not built yet, so until it is, only `digest:` entries can match. Bundled
plugins from the organization pack are matched the same way; the pack does not exempt them.

A plugin that is installed and then blocked, by a new policy or an updated one, stops: its host
does not start, its commands, badges and settings leave the menus, and its row in Settings >
Plugins reads "Blocked by your organization" with the switch off and disabled. Its approval, its
credential and the data it stored in graphs stay, so allowing it again restores it as it was.
Uninstall stays available. Installing a blocked plugin is refused before anything is staged.

### Servers

`servers.allow` limits where this device signs in and syncs. Add Server refuses other addresses,
a share link to another server is refused, and a graph already synced with a server that is no
longer allowed stops syncing and says why; its local copy stays. The pack's server presets that
the policy does not allow are hidden.

### Settings

`[updates]`, `[agents]` and `[settings]` lock rows in the Settings dialog. A locked row shows the
policy's value, its control is disabled and its description ends with "Managed by your
organization", like the server settings that environment variables lock. The Settings dialog shows
that a policy applies and where it is.

## Server-Delivered Policy Later

An organization's server could deliver policy too. A server would publish a signed graph policy
in `/.well-known/kastalia`, and it would apply only to the graphs synced with that server, such as
which plugins may run on them. It could only tighten the machine policy, never loosen it, and a
machine policy could require it (`servers.policy = "required"`). This needs signed server
metadata first and is not part of the first version.

## What It Is Not

The policy constrains the app, not the computer. Anyone who can replace the executable or run
their own build can ignore it; an organization that must stop that controls the install with the
operating system. It is also not telemetry: the app reports nothing about the policy anywhere.

## Building It

1. `kastalia-gui` reads the file at launch into one `Policy` global, failing closed.
2. Plugins: the manager takes the policy's matcher; install and start check it, and Settings >
   Plugins shows blocked rows.
3. Servers: Add Server, share links, Publish to Server and the sync client check `servers.allow`;
   presets are filtered.
4. Settings: locked rows, and `updates`, `agents` and `KASTALIA_UPDATES` folded into the policy
   (the variable keeps working as a machine switch).
