# Security policy

Lumina handles Discord credentials and runs third-party extensions, so security
reports are taken seriously.

## Supported versions

Lumina is pre-alpha and has no releases yet. Security fixes are made on the
`main` branch.

## Reporting a vulnerability

**Please do not open a public issue for a security problem.**

Use GitHub's private vulnerability reporting: open the repository's
[Security tab](https://github.com/lvssadako/Lumina/security) and choose
**Report a vulnerability**. Include:

- what the problem is and which component it affects,
- steps to reproduce it, or a proof of concept,
- the impact you think it has.

The maintainers will try to acknowledge reports promptly. Please give them
reasonable time to fix the problem before disclosing it publicly.

## What counts as a vulnerability

Examples of problems we want to hear about:

- a credential (token, password, key) leaking to logs, files, crash reports or
  the network where it should not go;
- a theme or plugin escaping its folder, for example through a crafted path;
- a plugin using a capability it did not request or the user did not grant;
- unsafe handling of data received from Discord or from third-party files.

## Security principles of the project

These are enforced in review and, where possible, by the type system:

- Credentials live in the `Token` type, which cannot be printed or serialised by
  accident, and must be stored in the operating system's credential store,
  never in plain text.
- Theme and plugin manifests are untrusted input: they are parsed with strict
  schemas (unknown fields are rejected) and every path they contain is checked
  by `lumina_core::is_safe_relative_path`.
- Plugins declare permissions up front and are granted only what the user
  approves.
- `unsafe` code is forbidden workspace-wide.
