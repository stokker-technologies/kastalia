# Sync and Encryption

Each device keeps a full copy of a graph and edits it offline. A [server](server.md) stores and passes on
changes, sealed so that it cannot read them. This page explains how devices end up with the same graph, and
which key opens what.

## How Devices Agree

A device sends its changes to every server the graph is on, and fetches those it lacks. The order in which
changes arrive has no part in the result: devices that have the same changes show the same graph.

Every change carries the time it was made, from a clock that also moves forward when it sees a later one.
Where two changes touch the same thing, the later one wins:

| Two people | Result |
| --- | --- |
| Edit different blocks, or different properties of one | Both edits stay |
| Type in the same block | The later text stays; texts are not merged |
| Add different tags to a page | Both tags stay |
| Move the same block | The later move wins |
| Move two blocks under each other | The later move is skipped, so neither gets lost |
| Edit a block the other deleted | It stays deleted, and restoring it brings the edit back |

Files of a [Typst project](typst.md) are never merged either. When two devices changed the same file, the newer
version keeps the name and the other stays beside it as a dated conflict copy.

A graph can be on several servers at once. A device on both carries changes between them, so one server can be
down, or be yours at home while another is shared.

## What a Server Knows

Every graph that syncs is end-to-end encrypted, and there is no switch to turn that off. It also holds for a
graph shared from your own device, whose app runs a small server like any other.

| The server sees | It does not see |
| --- | --- |
| Which accounts are on which graph, and their roles | Pages, blocks, properties and files |
| Sizes, counts and times | Names of graphs, accounts and devices |
| Which block a member is on now, as an id | What the block says |

Because the server can't read a graph, it can't search it, show it in a browser or run an agent on it either.
Those need a device that has the keys.

## Keys

```text
Recovery Phrase (12 words)  signs in, and opens the account key's locked copy on the server
  account key               made on the first device, opens graph keys, signs member lists
    graph key               one per graph and server, opens pages, files and names
device key                  one per device, signs edits and receives a new account key
```

- Everything is made on the device. The server gets public keys, sealed copies and signatures.
- Nobody can reset the Recovery Phrase. [Accounts and Security](accounts.md#when-something-goes-wrong) says what to
  do when it is lost or seen.
- Every server has its own account key, also with the same phrase, so servers cannot match a person by
  their keys.
- Devices keep their keys in the system keychain.
- A new device proves with a short code that it is yours. Part of that code is a secret the server never sees,
  so a hacked server can neither add a device of its own nor hand the new one a false key.

Keys are agreed and sealed with X25519 and ML-KEM-768 together, so traffic recorded today stays closed to a later
quantum computer. A proxy in front of a server has to support the pair too; with one that does not, the
connection falls back to X25519.

## Sharing

Who may open a graph is a list its owner signs: the members, their roles, the open links. Apps believe that list
and never the server's word, and refuse an older list than one they have seen. So a server can enforce the list
but not change it. Owners and editors can write; viewers only receive.

A share link carries a secret after its `#` that the app never sends to the server. Until the link
ends or you close it, whoever has it can open the graph, so treat it like a key.

Removing someone gives the graph a new key, which they never get. What they already had stays theirs: no system
can take back what a person has read.

## What It Does Not Protect

- **Your own disk.** `graph.db` is plain on your device, so that it stays readable without Kastalia. Use
  BitLocker, FileVault or LUKS.
- **A device someone else holds.** Report it as lost, which gives your account and the graphs you own new keys.
- **Mistakes in the design.** The code exchange and the protocols here are Kastalia's own, and nobody outside
  the project has reviewed them yet.
