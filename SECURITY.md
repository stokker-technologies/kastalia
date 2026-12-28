# Security Policy

## Supported Versions

Kastalia is pre-1.0. Security fixes land on `dev` and ship in the next release; only the latest
release is supported.

## Reporting a Vulnerability

Please do not open a public issue. Report it privately through
[GitHub's private vulnerability reporting](https://github.com/stokker-technologies/kastalia/security/advisories/new)
with the affected version, your platform, the steps to reproduce and the impact you expect.

We acknowledge a report within three working days, keep you informed while we fix it, and credit
you in the advisory unless you prefer otherwise. Please give us 90 days, or until a fix is
released, before you disclose it.

## Verifying Releases

Every release lists the SHA-256 digest of each file in `SHA256SUMS` and carries a GitHub build
provenance attestation. Check a download with:

```sh
gh attestation verify <file> --repo stokker-technologies/kastalia
```

From 0.1.13 on, `SHA256SUMS` is also signed with [minisign](https://jedisct1.github.io/minisign/). With it,
`SHA256SUMS.minisig` and your download in one folder:

```sh
minisign -Vm SHA256SUMS -P RWRe8Q6mgoOQfRrmgCHjIKyCuz7rWG8PdnPiffl/XED88VzbGDWEo1f0 \
  && sha256sum --check --ignore-missing SHA256SUMS
```
