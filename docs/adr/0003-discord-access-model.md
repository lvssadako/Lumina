# ADR 0003: Discord access model

- **Status:** Accepted (2026-12-06), option C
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

**Option C, accepted 2026-12-06.** Lumina does what Discord's official APIs
allow by default, and everything that goes beyond them sits behind an opt-in the
user chooses knowingly.

### Two tiers, named the same in code, settings and window

| Tier | What it is | When it is used |
| --- | --- | --- |
| **Official** | Only what Discord's documented `OAuth2` and bot APIs allow, with the scopes and permissions the user or server owner grants. | The default. A fresh install, an update, or a settings file that says nothing all mean this tier. |
| **Session** | Signing in as the user's own account with the interface Discord's own clients use. This is not what the official APIs are meant for and it can put the account at risk. | Only after the opt-in below. |

The official tier cannot be a full chat client (see option B). That is accepted:
what it cannot do is simply not offered until the user opts in to the session
tier, and the window says which tier is active.

### Rules for the opt-in

1. **Never implicit.** Nothing enables the session tier except the user, in the
   window, after reading the notice: not a default, an update, a theme file, a
   plugin, an environment variable or a command-line flag. A plugin cannot ask
   for it as a permission. What remembers the choice is the consent record
   (rule 3) that the window wrote to the user's own settings; a settings file
   that merely says "session" is not enough, and a record for an older notice
   is ignored.
2. **Informed.** The notice (draft in [`docs/DISCORD-ACCESS.md`](../DISCORD-ACCESS.md))
   is shown in full before the first session sign-in. It is not collapsed, not
   pre-ticked, and the action that accepts it names the risk ("I understand
   this can get my account restricted or banned").
3. **Remembered, versioned, revocable.** The consent record stores which version
   of the notice was accepted and when. If the notice changes in substance its
   version changes and consent is asked again. Settings can revoke it at any
   time; revoking signs out and deletes the stored credential.
4. **Visible.** While a session-tier connection exists, the window says so
   permanently, not only in Settings.
5. **Isolated.** The session tier lives in its own module of `lumina-discord`
   behind the same small traits as the official tier, so it can be switched
   off or left out of a build without touching the UI.
6. **The existing requirements apply to both tiers**: the credential is a
   `Token` kept in the operating system's credential store and never logged,
   and Lumina only does what the user does in the interface (no automation,
   self-bots, mass actions, scraping or auto-replies).

### The session tier may write, as the user's own acts (decided 2026-12-06)

The maintainer allowed the session tier to **send messages, reply, react, edit
and delete**, which the first version of this tier did not do. Requirement 5
(no automation) is the limit, and it is kept in the code and in the tests:

- Every write is an act of the user in the window: a press on a button or on
  Enter. Nothing is written on a timer, in answer to a message, by a plugin or
  at start-up, and the text of a write comes only from what the user typed or
  picked. A plugin's `send_message` stays "not available": allowing plugins to
  send is a separate decision.
- One request at a time, **no retry** and no queue. A press that arrives while
  one is in flight does nothing. A refusal or a "wait" from Discord is shown in
  words and the text is kept for the user to decide; a request that failed in
  the network is not repeated on its own. Each send carries a `nonce` that
  Discord checks, so that the network repeating a request cannot post twice.
- Only in the session tier, with the connection up. The official tier cannot
  write at all (its scopes are `identify` and `guilds`), and the preview
  never writes.
- Text is checked before it is sent (`write::Draft`: something in it, at most
  2000 characters) and never cut: the user decides what to leave out. It is
  never logged or printed, not even in a `Debug`. A message can be edited or
  deleted only if it is the account's own.
- The notice already says "Everything it sends is sent from your account" and
  "Lumina only does what you do in its window", so it is not changed; the
  maintainer still has to check it against Discord's terms before any release.
- Like everything of this tier it is written from the community's notes and
  **has never been run against Discord**.

### Left open on purpose

These need the maintainer before the matching code is written:

- **Distribution.** Whether Lumina stays a personal and learning project or is
  distributed widely. Accepting this ADR does not publish anything: a release or
  installer still needs the maintainer's explicit go-ahead and a review of the
  notice against Discord's terms *as they are on that day*.
- **The notice text.** The draft was written without legal advice and has to be
  checked by a maintainer.
- **How the session tier identifies itself to Discord.** Lumina is an unofficial
  client and does not present itself as Discord's own application: it says what
  it is (`Lumina`, its version, "unofficial") wherever the interface lets a
  client say so, and copying the identity of Discord's own apps is not built.
  If that stops the session tier from working at all, the maintainer decides
  what to do; nobody picks a disguise silently.
- **The QR sign-in's `Origin` header.** The gateway behind the QR code is
  documented, by the community, as accepting only the origins of Discord's own
  web client. The QR sign-in is not built until the maintainer decides what Lumina
  may send there, or it is found to accept an honest client (see "What is not
  built, and why: the QR code" below).
- **Registering the `OAuth2` application.** Decided (see below), but only the
  maintainer can do it: the code cannot sign in until the application exists
  and its client id is put in the program.

### The official tier signs in with an `OAuth2` application (decided 2026-12-06)

The maintainer chose an application registered by the project over a bot token
that the user supplies. So:

- The official tier is Discord's **authorization code grant with PKCE**, in the
  user's browser, as a public client: the program holds no client secret (it
  could not keep one), and `state` and the `iss` parameter of the answer are
  checked. The answer comes back to a loopback address (`127.0.0.1`) on a port
  taken from a short fixed list, because Discord matches redirect addresses
  exactly.
- It asks for the scopes **`identify` and `guilds`, and nothing else**. With
  them Lumina can show who the user is and which servers they are in. It
  **cannot** show channels or messages: Discord does not give a normal user's
  chat to an application over `OAuth2`. The window says so; it does not fake it.
  Channels and messages arrive only with the session tier, behind its opt-in.
- A bot token that the user supplies is not built. It could be added later as a
  third way in, with its own record.
- What the maintainer has to do before sign-in can be tried: create the
  application in Discord's developer portal, turn on its public-client setting,
  register the redirect addresses listed in `docs/DISCORD-ACCESS.md`, and put
  the client id (which is public, not a secret) in `OAUTH_CLIENT_ID` in
  `crates/lumina-discord/src/oauth.rs`. Until then the sign-in screen says that
  sign-in is not set up in this build.

### The session tier signs in with the account's credentials or a QR code (decided 2026-12-06)

The maintainer chose how the session credential is obtained: the user signs in
**with their account's own credentials** (email, password and whichever
second-factor method the account has) **or with a QR code** scanned in Discord's
mobile app. Pasting a token is not offered. So:

- The password, the second-factor code and any ticket in between are held only
  for the sign-in itself, in types that print as redacted and are wiped when
  dropped. They are never logged, never written to a file and never put in an
  error message. What a successful sign-in produces, the session `Token`, is the
  only thing kept, in the operating system's credential store (requirement 2).
- The window shows the notice first and the form only after the consent record
  exists. The notice says that Lumina asks for the password itself and sends it
  to Discord and nowhere else; this changed its meaning, so `NOTICE_VERSION` was
  raised.
- If Discord answers with a captcha or a check Lumina cannot answer, Lumina says
  so and stops; it does not try to get round the check. (It would point to the
  QR code as the other way in, once that exists: see below.)
- The QR code needs no password in Lumina at all, so it would be the first thing
  offered.
- Everything here is written against what is publicly known of an interface
  Discord does not document, and has never been tried against Discord. The sign-in
  may stop working at any time, and the window says it is unofficial.

**What was built (2026-12-06).** The sign-in with credentials: the email or phone
number, the password and, if the account has one, the second-factor code (an
authenticator app, a text message that Lumina asks Discord to send, or a backup
code). A security key is not supported (it needs a browser) and the sign-in says
so. The rules are `lumina_discord::login` (no network), the requests are
`lumina_net::HttpsClient::sign_in` and its siblings, and the window's steps are
`lumina-app::own_account`. Lumina sends `Lumina/<version> (unofficial client)` as
its `User-Agent` and nothing that says it is a browser or one of Discord's apps.
A disabled or deleted account is *not* restored by it: that is done in Discord.

**What is not built, and why: the QR code.** The community notes on the QR
sign-in say that Discord's remote-authentication gateway only accepts a
connection whose `Origin` header is one of Discord's own web addresses
(`https://discord.com`, `https://ptb.discord.com`, `https://canary.discord.com`).
Lumina is not that website; sending one of those would present it as Discord's own
web client, which is what the point "How the session tier identifies itself" above
rules out. So the QR sign-in is **not built, and waits for the maintainer**: either
Discord's gateway turns out to accept a client that says what it is, or the
maintainer decides what to do about the header (see "Left open on purpose"). Until
then, a captcha (which Discord may well ask of a program that does not look like a
browser) ends the sign-in with words saying that Lumina does not solve captchas.

**What was built next: the chat connection (2026-12-06).** After the sign-in the
window opens the gateway for the account (`lumina-app::live`, on a thread of
its own, over `lumina_discord::connection::run`). What it does and does not do:

- It identifies **without intents** (a user's account has none) and without
  `capabilities`, so Discord sends its older, plain shape of events, which is
  what `lumina_discord::gateway` reads. The identify message still says
  `lumina` for the browser and the device: it does not present Lumina as
  Discord's own app.
- The ready of a user's account describes the servers in full (name and
  channels), so `State` takes them in at once (`Ready::described`); a bot's
  ready only names them and each follows as an event. It also lists the
  account's direct and group conversations (`Ready::direct`, at most
  `MAX_DIRECT`, the newest), which Home shows newest first; a new one arrives as
  a `CHANNEL_CREATE` event and a message moves its conversation to the top.
  Everything said to the user in a conversation counts as a mention, as in
  Discord's own client.
- The newest messages of a channel are read over REST the first time the
  channel is opened in a run (`rest::history_url`, `parse_history`), under the
  same bounded window and budget as live messages. A failure says why in
  words, with a button to try again. A button above the first message reads the
  ones just older (`before=` the oldest held), until a short page says the
  beginning was reached or the channel holds its whole window (`WINDOW`):
  older messages are never kept at the cost of newer ones. Edits and deletions
  that the gateway reports (`MESSAGE_UPDATE`, `MESSAGE_DELETE`,
  `MESSAGE_DELETE_BULK`) are applied to the messages held and ignored for the
  ones that are not. A message shows its attachments and link cards by name
  only (nothing is fetched), says "(edited)", and a note of the system (a
  pin, someone joining) is written as what its author did.
- It first **only read**. Since the decision "The session tier may write, as the
  user's own acts" (above) the window also writes, and only when the user
  presses for it: a message, a reply, a reaction, the edit or the deletion of
  one of their own messages. Besides those and the protocol's keep-alive nothing
  is sent, and there is no automatic answer (requirement 5 of `CLAUDE.md`).
- The window says how the connection is going and that the account is unofficial
  at all times. It ends when the user signs out or turns the tier off, and what
  a run that was ended still reports is ignored.
- **Not built:** subscriptions (for large servers a user's account is sent only
  the events of the servers it asks to follow, so live messages may not arrive
  for them until it does; history over REST still works. The community's notes
  name the commands (opcode 37, and 14, deprecated) but give neither their
  payload nor the events that are withheld, so no frame is built from memory), presence, typing,
  attachments, and starting or writing in threads and forums. Like the sign-in,
  it was written from the community's notes and **has never been run against
  Discord**.

**What was built for writing (2026-12-06).** In three layers, each tested on its
own:

- `lumina_discord::write` (no I/O): `Draft` (the checked text), `Nonce`, and
  `Write`, the request for each act (send, reply through `message_reference`,
  edit, delete, react, take a reaction back), with the address checked and the
  emoji percent-encoded into the path of a reaction.
- `lumina_net::HttpsClient::write`: one request, no redirect and no retry, the
  token in the header only; a refusal, a "wait" or an answer that cannot be read
  is a typed error.
- `lumina-app::compose` and the window: the message box and the actions of the
  message that was pressed. The box says what the text is for (a message, a
  reply, an edit), keeps one unsent text per channel, refuses a second request
  while one is under way and honours the wait Discord asked for. What Discord
  answers is shown at once and the gateway's report of the same thing finds it
  there. A message that was not sent stays in the box, and the same text to the
  same place is sent with the same `nonce`, so a press after a lost answer is not
  a second message. Deleting asks first. The box and the buttons exist only
  while the account of the session tier is connected: in the preview and with
  the official sign-in nothing is written.

## Consequences

- `lumina-discord` grows around the two tiers: an `Access` type that says which
  one is in force, and a `Consent` record that can only be created by accepting
  the current notice. The official tier is built first.
- Discord-facing code stays behind small traits, so the preview data in
  `lumina-app` can be replaced by either tier without redrawing the UI.
- The README disclaimer stays, reworded to match this decision. It is not
  removed by this ADR.
- The official tier shows the account and the server list and nothing more, so
  the window is mostly empty on it until the session tier is on. That is the
  honest result of option C, not a defect to paper over.
- Code that needs an answer to a point under "Left open on purpose" stops and
  asks; it does not guess.
- Anything that changes the tiers or the opt-in rules is a new record that
  supersedes this one.
