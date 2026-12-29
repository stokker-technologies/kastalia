# Accounts and Security

Nobody needs an account to use Kastalia. An account exists per server, and only so that graphs can
sync through it. There are no passwords. [Running a Server](server.md) covers running one,
[Sync and Encryption](sync-and-encryption.md) the keys behind it.

| You have | You get in with |
| --- | --- |
| A new server | The setup code it prints, which makes its first account |
| A server with a login service | Your login there, in the browser, which makes your account |
| An invite | The invite code, which makes your account |
| A share link | The link, which makes your account and opens the graph |
| Another device that is signed in | A code: the new device shows it, you type it on the other one |
| No device any more | Your Recovery Phrase |

The first start opens the tour behind one question: where should graphs live? Stay local, or add a
server. An [organization pack](organization-pack.md) can offer a hosted server there too. File > Add Server…
is the same screen later.

Graphs lists every place that keeps graphs: this device, then each server, with its graphs, their size
and what the plan allows. Sync Here brings a graph to this device.

## Logging In With a Browser

Some servers take their accounts from a [login service](server.md#accounts-from-a-login-service). Add
Server then opens the browser and goes on by itself afterwards. The login only says who you are:

- **New there:** you get your Recovery Phrase and an account.
- **Already have an account:** your other devices ask for this device's code by themselves. The
  Recovery Phrase works too.
- **Neither a device nor the phrase:** Start Again makes an empty account for the same login. The old one is
  deleted after 30 days, unless one of your devices brings it back.

## Putting a Graph on a Server

In Graphs, Publish adds the same graph to another server, including its history and files.
While the graph is open this device relays changes between its linked servers. Signing in
alone does not link graphs. Disconnect stops one link and keeps the local copy.

## Keep the Recovery Phrase

The phrase is twelve words, shown once, when the account is made. Save as Text, Print or a short check ends that
step. Nobody can reset it. Devices keep their own keys in the system keychain. [Which key opens what](sync-and-encryption.md#keys) explains the rest.

## Adding a Device

The new device shows a code such as `WDJB-MJHT`. You type it on a device that is signed in, under
Settings > Server > Add a Device, which shows the new device's name and adds it.

A wrong guess uses the code up; the new device then shows another. A code lasts five minutes, or until the new device stops
showing it. Your other devices say afterwards that a device was added.

A device that is logged out from another one says so, keeps its graphs and its keys, and offers Reconnect
on the Graphs page.

## When Something Goes Wrong

One rule: the Recovery Phrase proves the owner. With it a change works at once; without it the change
can be undone.

| What happened | With the phrase | Without it |
| --- | --- | --- |
| A device is lost | Report as Lost: the account gets a new key, graphs you own get new keys, the other devices stay | The same, but the other devices have to be added again, sharing and deleting wait 7 days, and the people you share with compare a number first |
| The phrase was seen | New Recovery Phrase, which also replaces the account key | The same, and the old phrase can undo it for 7 days |
| Someone replaced your keys | Sign in with the old phrase within 7 days and take the account back | |
| Delete Account | At once | After 30 days, in which any of your devices can bring it back |

Signing a device out ends its access to the server. It does not cut off someone who has the device and
its keys; Report as Lost does.

## Logging Out

Log Out asks what stays. **Keep** leaves the graphs and the keys on the device, nothing syncs, and
reconnecting needs no code. **Remove** takes both away, after a warning when something has not been
uploaded or no other device is signed in.

## App Lock

Settings > Security locks the window behind Windows Hello, Touch ID or an App PIN, after a time, when
the window loses focus, or at start. Off by default. It stops someone at an unlocked computer from
reading graphs in Kastalia. It does not encrypt files: `graph.db` is plain and relies on BitLocker,
FileVault or LUKS. Linux has no prompt an app can show without a polkit action, so it uses the App PIN
(Argon2id with a random salt, in the keychain).
