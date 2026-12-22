# Security

Please report vulnerabilities privately through
[GitHub security advisories](https://github.com/pisand/jray/security/advisories/new), not in a public issue.
Only the latest release is supported.

What jray promises, and what counts as a vulnerability if broken:

- It only reads from Jira (GET, plus POST to the two search endpoints).
- Your API token is sent to your Jira site only, and never printed.
- A project repository cannot change which credentials are used.
- Attachments are written inside jray's cache folder and nowhere else.

The token is stored unencrypted in `~/.config/jray/config.json`, readable only by your user.
