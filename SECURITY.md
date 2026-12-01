# Security

Please **do not** open a public issue for a vulnerability. Report it privately through
[GitHub: Report a vulnerability](https://github.com/bleedeesh/ourcamp/security/advisories/new).
This is a hobby project, so answers may take a few days.

Fixes go into the next release; only the latest release is supported. The app and the server window
offer each new release and install it when the person clicks.

## What OurCamp relies on

- **Links pin the server:** a link carries the server certificate's fingerprint, or a domain with a certificate
  from a public authority ([ADR-0014](docs/decisions/0014-pinned-signalling-transport.md), [ADR-0042](docs/decisions/0042-domain-certificate.md)).
- **No passwords:** a person signs in with an Ed25519 key that never leaves their device.
- **Updates are signed:** `latest.json` is signed with an Ed25519 key kept outside the repository; CI sees it only in a signing job that needs manual approval,
  and every installer is checked against it before it runs ([ADR-0082](docs/decisions/0082-updates.md),
  [ADR-0084](docs/decisions/0084-release-security.md)).
- **Media is not end-to-end encrypted:** the server you join can hear its voice channels. Join servers you trust.
