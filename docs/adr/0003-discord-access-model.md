# ADR 0003: Discord access model

- **Status:** Proposed
- **Deciders:** project maintainers

## Context

Lumina is a Discord client. How it authenticates and talks to Discord decides
what it can do, how much risk users take, and whether the project can be
distributed comfortably. This is the most consequential decision in the project.

Discord's [Terms of Service](https://discord.com/terms) and developer policies
govern the official bot and OAuth2 APIs. Logging into Discord's regular user
API with a normal account from software that is not Discord's own client is not
something those APIs are designed for, and projects that do it commonly warn
their users that it can put the account at risk. Check the current terms and
developer policy yourself before deciding: they change.

## Requirements

1. **Honesty.** Users must be told clearly what risk they take before they sign
   in. The README disclaimer is the minimum.
2. **Credential safety.** Whatever credential Lumina holds is stored in the
   operating system's credential store, wrapped in `Token`, and never logged.
3. **Human use only.** No automation, mass actions or scraping features,
   whatever the access model.
4. **Feature fit.** Lumina should be able to do what a chat client does: read and
   send messages, see servers and direct messages, voice.

## Options

| Option | What it is | Features | Risk and constraints |
| --- | --- | --- | --- |
| **A. User session** | Sign in as the user and use the same gateway and REST interface the official clients use | Full client features | Outside what the official APIs are meant for; account risk for the user. Must be disclosed prominently. |
| **B. Official APIs only** | OAuth2 for the user, bots for servers | Limited: a bot sees only the servers it was added to, and OAuth2 scopes do not expose a normal user's full chat view | Compliant, but cannot be a full client. |
| **C. Official-API features first, session features behind a clearly labelled opt-in** | Default to what is sanctioned; the user knowingly enables the rest | Depends on what is enabled | More engineering; the honest middle path. Needs a clear in-app warning and consent. |
| **D. Modify the official client** | Inject code into Discord's own application, as BetterDiscord does | Everything the official client does | Same terms problem, plus it depends on the official client's internals. Out of scope: Lumina is a standalone native client. |

## Decision

**Not decided.** Before choosing, the maintainers must:

1. Read the current Discord Terms of Service and developer policy and decide how
   much risk the project is willing to put on its users.
2. Decide whether Lumina is a learning and personal project, or software
   intended for wide distribution. The acceptable answer differs.
3. Write the user-facing notice that will be shown before sign-in.

## Consequences

Until this is accepted:

- Treat the access model as provisional: keep Discord-facing code behind small
  traits in `lumina-discord` so the model can change without rewriting the UI.
- Do not publish a release or an installer.
- Keep the README disclaimer in place.
