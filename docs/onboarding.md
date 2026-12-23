# Onboarding, Accounts and Security

Status: design. Nothing here is built yet. [server.md](server.md) describes today's accounts,
setup codes, invites and pairing codes; [server-deployment.md](server-deployment.md) the
`/.well-known/kastalia` discovery and the planned OIDC sign-in; [sync.md](sync.md) multi-server
sync and the end-to-end encryption reserved in its phases 4 and 5;
[embedded-engine.md](embedded-engine.md) Share From This Device. This document decides what a person
sees from first launch to everyday use: the Welcome screen, signing in to a server, the one-time
recovery step for encryption keys, approving new devices, running a private device network, and
the Security page with biometric unlock and app lock. The cryptography itself (key types,
envelopes, rotation) is designed with the end-to-end encryption work and only summarized here.

## Decision

- **One first-launch screen, three paths.** Kastalia Cloud, Use My Own Server, Stay Local. They
  lead to the same app; the only difference is which server, if any, a graph syncs with.
- **Every server is interchangeable.** Keys live on the person's devices, never with a server.
  The hosted cloud, a self-hosted server, a NAS and the always-on home PC are all relays that
  store sealed envelopes. Moving between them is adding or removing a server link, with no
  re-encryption.
- **Signing in and unlocking are separate.** Signing in proves who you are to one server (OIDC,
  an invite, a pairing code). Unlocking gives a device the account key that opens your graphs. On
  the first device the key is made silently. Later devices are approved from a device you already
  have, as in WhatsApp multi-device, 1Password and Apple's Advanced Data Protection.
- **One recovery step, once.** Before anything first leaves the device, the person picks at least
  one way back in for the day they have no device left: a passkey, a recovery password or a
  printable Recovery Kit. More can be added later. Day to day there are no prompts.
- **Kastalia stays generic.** "Kastalia Cloud" is a server preset in the default organization pack, not
  code. Billing lives in a separate service that the open-source app and server never depend on.
  Stoa and Stokker accounts are ordinary OIDC issuers. A fork or an organization ships its own
  presets, or none.
- **Biometrics unlock the device, not the account.** Windows Hello, Touch ID and their Linux
  counterparts unlock the app and the keys in the OS keychain. They are never a recovery method,
  because a fingerprint does not travel to a new device.

## Principles

1. **Local first.** The app is fully usable with no account, no network and no server, forever.
   Nothing on the Welcome screen pushes toward the cloud.
2. **Strong but invisible encryption.** Every synced graph is end-to-end encrypted (decided
   2026-12-20, no opt-out). The person meets encryption at a handful of moments, listed under
   [Everyday Use](#everyday-use), and otherwise sees only a lock badge.
3. **Same flow on every server.** The cloud gets no private API. Anything the cloud preset can do,
   a self-hosted server can do by publishing the same `/.well-known/kastalia` fields.
4. **No dead ends.** Every choice on the Welcome screen can be changed later from the menus:
   File > Add Server, Graphs > Publish to Server, Settings > Security.

## First Launch

The Welcome screen is a full-window page (not a dialog) shown when the app starts with no
`settings.toml`. It has the organization pack's logo and name, one sentence, and three large choices:

| Choice | Shown when | What happens next |
| --- | --- | --- |
| **Kastalia Cloud** (the preset's name and blurb) | The organization pack has a server preset marked `welcome = true` | [Sign in](#signing-in) to the preset server, pick a plan, recovery step, sync |
| **Use My Own Server** | Always | Paste a server address, an invite link or a share link; sign in the way that server allows; recovery step; sync |
| **Stay Local** | Always | Straight into the default graph. No account, nothing leaves the device |

Under the choices, a small "I already use Kastalia on another device" link opens the sign-in for
any server and goes to [new device approval](#new-devices) instead of the recovery step.

The screen asks nothing else: theme, text size and the graph library folder keep their
defaults and live in Settings. A Logseq import is offered once, as a dismissible card in the
first journal, not on the Welcome screen.

Opening a `kastalia://` invite or share link on a fresh install skips the Welcome screen and goes
straight to Use My Own Server with the link filled in.

### Server Presets

The organization pack (`assets/organization/organization.toml`, installed as `organization/` beside the app) gains an
optional server list:

```toml
[[servers]]
name = "Kastalia Cloud"
url = "https://cloud.example"          # the real hosted address once it exists
blurb = "Sync and back up your graphs. End-to-end encrypted."
logo = "logos/cloud.svg"
welcome = true                          # offer it as a Welcome choice
```

A preset only pre-fills the address and the label. Everything else, including which sign-in
methods and plans exist, comes from that server's `/.well-known/kastalia`, so the app has no
cloud-specific code and an organization can replace the preset with its own server by editing
one file. A pack with no `[[servers]]` shows two choices.

### Signing In

The app reads the server's `/.well-known/kastalia` and offers what it lists:

- **OIDC providers**, each with a name and an icon: Google, Apple, Microsoft, a Stokker account
  (Stoa), a company's Keycloak or Entra ID. The app opens the system browser and receives the
  result on a loopback redirect with PKCE (RFC 8252), so it never sees a password and works with
  any standard issuer. The server admits the person by its own rules (any verified account, an
  allowed domain, a group claim, a paid entitlement), as `server-deployment.md` describes.
- **Codes**: a setup code, an invite code or a pairing code, as today. Self-hosters with no
  identity provider keep using these.
- **Approve from another device**: the new device shows a short code and a signed-in device
  approves it (today's `BeginSignIn` and `ApproveSignIn`). With encryption, the same approval also
  hands over the account key, so one approval does both jobs.

Kastalia itself stores no passwords for sign-in and sends no email, as today. A first OIDC
sign-in creates the server account just in time.

### Plans and Billing

Plans exist only on servers that charge. The flow keeps payment out of the app and out of the
open-source code:

1. After sign-in, the server's account response says whether the account may sync
   (`entitlement: active | none`) and, when it may not, gives a `plans_url`.
2. The app shows "Choose a Plan" with a button that opens `plans_url` in the browser. The page
   belongs to the billing service (a separate Stokker service with a merchant of record), not to
   Kastalia.
3. The billing service records the purchase and the identity provider adds an entitlement claim,
   or the billing service tells the server through a small webhook adapter. The app polls the
   account until it turns active, then continues to the recovery step.
4. Settings > Server shows the plan, usage against the quota and a Manage Plan link (`account_url`).

A self-hosted server returns `entitlement: active` for every admitted account and never shows a
plan step. If the hosted cloud has a free tier, it is the same `active` with a smaller quota.

### The Recovery Step

Shown once per account, before the first graph uploads, whichever path led there. The app has
already made the account key; this step only decides how it can be recovered:

> **Keep a way back in.** Your graphs are end-to-end encrypted. If you lose every device, one of
> these gets you back. Nobody else, including the server, can.

| Method | How it works | Good for |
| --- | --- | --- |
| **Passkey** | Registers a passkey with the WebAuthn PRF extension; the PRF output wraps the account key. Saved in Windows Hello, iCloud Keychain, Google Password Manager, Proton Pass, 1Password or Bitwarden | One tap on a new device where that passkey syncs |
| **Recovery password** | Argon2id wraps the account key; the person keeps the password in their password manager | People who already use a password manager |
| **Recovery Kit** | A PDF from Kastalia's own PDF export: the account, the server list, a 24-word recovery secret and its QR code, and instructions. Printed or saved offline | Everyone; the method that never depends on a vendor |

At least one is required; the screen recommends adding a second. The server stores only the
wrapped account key per method, so each method can be added, replaced or removed on any unlocked
device without touching graph keys or data. The Recovery Kit regenerates with a new secret and
invalidates the old one.

Passkeys need care: native apps must use the product's web domain as the relying party (with
macOS associated domains), Linux has no platform passkey API (a security key or a phone over
hybrid transport still works), and PRF support varies by authenticator. When PRF is not
available the app hides the passkey option rather than offer a passkey that cannot unlock.

### Stay Local

The default graph opens at once. The embedded server still runs, bound to this device only, so
agents and MCP work as before. Nothing asks for an account again. The first time the person uses
Publish to Server or Add Server, they go through [Signing In](#signing-in) and the recovery step
at that moment, and the existing graphs keep their ids and history.

## New Devices

After signing in on a new device, the app checks whether the account already has a key. If it
does:

1. **Approve on another device** (the default). The new device shows "Approve on your other
   device" with a six-digit code and its own name. Every signed-in device of the account shows an
   Approve New Device dialog with the same code, the device name, the platform and the rough
   location the server saw. Approving seals the account key to the new device's one-time X25519
   key. Both screens must show the same code, which defeats a server that tries to slip in its own
   device.
2. **No other device at hand.** Use a passkey, the recovery password or the Recovery Kit, in that
   order of convenience.

Once unlocked, the device stores the account key in the OS keychain and never asks again. Its
own signing key is made locally and enrolled by the account key, so it appears in every device's
Devices list. Revoking a device there removes it from the account, rotates the keys of the graphs
it could read, and refuses its future uploads.

## Your Own Server and Device Network

A person who wants no cloud has two shapes, and can combine them:

- **A home hub.** Every app already runs the embedded server. The always-on PC chooses Share from
  This Device, and the person's other devices pair with it through Pair Another Device (pairing code
  or the approval above). iroh connects them directly on the LAN and through hole punching or a
  relay elsewhere, so no ports are opened. The catch is availability: a laptop only catches up
  while the hub is on. The app says so on the hub ("Your other devices sync while this device is on").
- **A small always-on server.** The public `kastalia-server` image on a VPS, a NAS (Synology,
  Unraid, TrueNAS apps) or a Raspberry Pi. Same flow as any server: paste its address, sign in
  with a setup code, an invite or the server's own OIDC, done. This is the reliable version of the
  home hub.

Neither involves any Stokker service. The Welcome screen's Use My Own Server path covers both,
and the hub's address is just an invite link.

## Mixing Servers

Multi-server sync lets one graph keep links to several servers at once (`[[graph.remote]]` in
`graphs.toml`). With end-to-end encryption that is safe by construction: each server holds the
same sealed envelopes, the graph key is wrapped to member accounts rather than to servers, and
the account key travels wrapped to each server the person signs in to.

- **Cloud plus own server.** Add both; edits reach whichever is online, and either can be removed
  later without losing anything.
- **Leaving the cloud.** Add the new server, wait for "Synced", disconnect the cloud link, cancel
  the plan. No export, no re-encryption.
- **Server accounts are per server.** A person may sign in with Google on the cloud and with a
  pairing code at home. Their encryption identity (the account key) is the same on both, so
  graphs shared through either server open with the same key.

## Everyday Use

Nothing to do. The keychain unlocks keys silently, sync runs in the background, and search,
agents and MCP work locally. Encryption shows up only here:

- **Lock badge** on synced graphs in the graph header and the Graphs view, with a tooltip naming
  the servers. Local-only graphs show no badge.
- **Share dialog**: links carry the graph key in the fragment, so sharing feels normal; one line
  says "Anyone with this link can read the graph. Send it privately."
- **Approve New Device** dialogs on existing devices.
- **Removing someone or revoking a device**, which says "They keep what they already synced. New
  edits use a new key."
- **A yearly reminder** to check that a recovery method still works, dismissible for good.

## Settings > Security

A new Settings page in the System group, in the existing Zed-style layout (one row per setting).
Lists use `components::LongList`.

### App Lock

| Row | Control | Default |
| --- | --- | --- |
| Lock Kastalia | Off / On | Off |
| Unlock With | Biometrics (Windows Hello, Touch ID, fingerprint) / Device password / App PIN | Biometrics when the OS offers it, else Device password |
| Lock After | Immediately, 1, 5, 15, 60 minutes idle, Never | 5 minutes |
| Lock When the Screen Locks or the Computer Sleeps | Switch | On |
| Hide Content in the Task Switcher | Switch (blurs the window when it loses focus) | Off |
| Agents While Locked | Keep working / Pause | Keep working |

A locked app draws only the organization pack's logo, the graph name and an Unlock button; nothing else
is rendered, and open dialogs close. Unlock uses the OS prompt through `robius-authentication`:
`UserConsentVerifier` (Windows Hello, else the account password) on Windows and
`LocalAuthentication` (Touch ID, else the password) on macOS. Linux has no common prompt an app can
show without installing a polkit action, so it uses an App PIN (Argon2id with a random salt,
stored in the keychain), which the other platforms can choose too. Built: Lock Kastalia, Unlock
With, Lock After (focus loss, 1, 5, 15, 60 minutes idle, or only at start), App PIN and Lock Now.
Not yet: locking when the screen locks, hiding content in the task switcher, pausing agents.

What app lock protects, stated in the page's description: it stops someone at an unlocked computer
from reading or editing graphs in Kastalia. It does not encrypt files on disk; `graph.db` stays
plaintext like Obsidian and Logseq, and full-disk encryption (BitLocker, FileVault, LUKS) covers
that. When app lock is on and the OS supports it, the account key's keychain item also requires
user presence (macOS access control, Windows Hello key credential), so a copied keychain alone
cannot open server data.

### Recovery and Devices

- **Recovery Methods**: list of passkeys, recovery password and Recovery Kit, with Add, Replace
  and Remove. Removing the last method is refused.
- **This Device**: name (editable), platform, key fingerprint.
- **Devices**: every device of the account across servers, last seen, Revoke.
- **Encryption Fingerprint**: the account key fingerprint, for comparing with someone in person.

Sign-in accounts per server stay in Settings > Server (Sign Out, Manage Plan, Approve a Device).

## Mobile and Tablet

This design assumes the desktop app, but nothing in it is desktop-only: biometric unlock maps to
Face ID and Android BiometricPrompt, passkeys are native on both, and approving a new device is
easiest from a phone. Whatever client a phone runs, it follows the same Welcome screen and the
same unlock rules.

## Dependencies and Order

| Step | Needs | Notes |
| --- | --- | --- |
| 1. Welcome screen, Stay Local, presets in the organization pack | Nothing new | Ships first; Use My Own Server reuses today's Connect dialog |
| 2. Settings > Security with app lock and biometrics | Nothing new | Independent of encryption |
| 3. OIDC sign-in in `kastalia-server` and the app | server-deployment.md Authentication | Required for the Cloud path and for self-hosters with an IdP |
| 4. Account key, recovery step, device approval | The end-to-end encryption cutover | The crypto core is unlock-agnostic: any method wraps the same account key |
| 5. Plans and entitlements | A billing service and the hosted server | Only for the hosted cloud |

## Open Questions

1. **Recovery model.** Decided 2026-12-20: trusted devices with passkey, recovery password and
   Recovery Kit as recovery options. This replaces the end-to-end encryption scope's single
   encryption password; the crypto is the same.
2. **Is one recovery method enough?** Recommendation: require one, nudge for two, and make the
   Recovery Kit the pre-selected default because it depends on no vendor.
3. **Free tier on the hosted cloud.** None, a small quota, or a trial. Recommendation: a small
   free quota (one graph, a few hundred MB), because it is the cheapest way to get people to try
   sync, and the server only needs a quota field.
4. **Apple and Google sign-in at launch.** Each needs a developer account and verified domain on
   the issuer side. Recommendation: launch with the Stokker account (Stoa) and Google, add Apple
   and Microsoft once the product domain is settled.
5. **Agents while locked.** Recommendation: keep working by default, since agents act through
   explicit approvals already; offer Pause.
6. **Encrypt `graph.db` at rest when app lock is on** (SQLCipher or an equivalent). Recommendation:
   not now; rely on OS disk encryption and say so, and revisit if an organization asks.
7. **Hub availability.** Should the home hub keep serving with the window closed (tray icon)?
   Recommendation: yes, once app lock exists, as an opt-in "Keep Syncing in the Background".
