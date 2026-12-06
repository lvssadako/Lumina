# How Lumina connects to Discord

Decided in [ADR 0003](adr/0003-discord-access-model.md) (option C). **The
official tier's sign-in is built but switched off** until the application is
registered with Discord (see the end of this page): today the window shows
made-up preview data, and Settings says why you cannot sign in. The session tier
is not built. This page says what exists and what you will be told before you
take a risk.

Lumina is unofficial. It is not affiliated with, endorsed by or sponsored by
Discord Inc.

## Two tiers

| Tier | What it does | Risk to your account |
| --- | --- | --- |
| **Official** (the default) | You sign in with Discord's own login page in your browser (`OAuth2`), and Lumina asks for two permissions only: to know who you are (`identify`) and which servers you are in (`guilds`). | The normal risk of authorising an application. |
| **Session** (opt-in) | Signs in as you, with the same kind of connection Discord's own apps use, so Lumina can behave like a full chat client. | **Real.** See the notice below. |

A fresh install is always on the official tier. After you sign in, Lumina keeps
the sign-in (not your password, which it never sees) in your operating system's
credential store so that you do not have to sign in at every start. Settings,
Account has a "Keep me signed in" box (on by default): turning it off removes
what was kept at once, and signing out removes it too. The official tier cannot show
your chat the way Discord's own app does: with those two permissions Lumina
sees your name and your list of servers, not their channels or messages,
because Discord does not give those to an application over `OAuth2`. What it
cannot do is not offered until you opt in to the session tier.

You can see which tier is active in the window (Settings, Account, and the
user bar say how you are signed in), and you can switch the session tier off in
Settings at any time. Switching it off signs you out and deletes the credential
Lumina stored.

Settings, "Your own account", is where the notice below is shown. Lumina records
that you accepted it (the notice's version and the date), and only then offers
the sign-in. You type the email address (or phone number) and the password of
the account and, if it has one, the second-factor code: from an authenticator
app, from a text message that Lumina asks Discord to send, or a backup code. A
security key cannot be used (it needs a browser). Lumina sends these to Discord
and nowhere else and does not keep them; what Discord gives back to keep you
signed in goes to your system's credential store if you left "Keep me signed
in" on. While you are signed in this way the user bar says "Own account (not
official)". Once signed in, Lumina opens a connection to Discord's chat as
you, shows your servers, their text channels, the active threads under them
and the posts of their forums (archived ones are not shown), your direct
messages and the messages in them, and
reads the newest messages of a channel when you open it (a button loads older
ones, up to a few hundred), and follows edits and deletions as they happen. It
writes only what you ask for, when you press for it: a message (with Enter or
the Send button), a reply, a reaction, the edit or the deletion of one of your
own messages (which asks first). It sends nothing by itself, answers nothing for
you, makes one request at a time and never repeats one on its own: if a request
fails, the message stays in the box and you decide. It cannot send files yet. If the connection is
lost it tries again and says so; if Discord refuses it, it says so and stops.
Signing out or turning the tier off ends it. Direct messages and group
conversations are listed on Home, newest first. Not there yet: the QR code
sign-in (ADR 0003, "What is not built, and why"). If Discord
asks for a captcha, Lumina says it does not solve them and stops. None of this
has been run against Discord yet.

**Pictures.** Once you are signed in, Lumina asks Discord's picture servers
(`cdn.discordapp.com`, `media.discordapp.net` and the two hosts Discord
proxies the pictures of links through, `images-ext-1.discordapp.net` and
`images-ext-2.discordapp.net`) for the avatars, the server icons, the PNG,
JPEG, WebP or GIF pictures attached to the messages on screen (the first
picture of a GIF) and the pictures on the cards Discord makes from links. This
tells Discord your internet address, as any chat program does; a site a link
points to never learns who looks at its picture, because Discord's own proxy
serves it. Nothing about your account goes with the request (no token), a
picture larger than 8 MiB is refused, and every picture is decoded with limits
and shrunk before it is kept in memory (never on disk). Pictures are asked for
only on the addresses those hosts use, whatever a message says: a card whose
picture lives anywhere else shows no picture. Settings, "Pictures", turns this
off, and nothing is asked for while it is off.

**Links.** A web address in a message (only `http` and `https`) can be clicked,
but Lumina only asks: it shows the whole address and opens your browser if you
say yes. `[words](address)` is not turned into a link, so that words cannot hide
where a click goes.

## What Lumina will never do, in either tier

- Show, log or write your credential in plain text. It is kept in your operating
  system's credential store.
- Act for you: no self-bot, no auto-reply, no bulk actions, no scraping. Lumina
  only does what you do in the window.
- Turn the session tier on by itself: not an update, a theme, a plugin or a
  command-line flag can do it. Only the record the window writes after you
  accept the notice remembers your choice, and a record for an older version of
  the notice is ignored.

## The notice (draft)

> **Draft for maintainer review.** It was written without legal advice. A
> maintainer must check it against Discord's current Terms of Service and
> developer policy before anything is released. The text below is the same text
> as `NOTICE` in `crates/lumina-discord/src/access.rs` (a test keeps them equal),
> and `NOTICE_VERSION` there must be raised whenever the meaning changes, which
> asks everyone to accept it again.

This is shown in full before the first session sign-in:

> ### Before you sign in with your own account
>
> Lumina is an unofficial program. Discord did not make it and does not support
> it.
>
> Signing in to your regular Discord account from a program that is not
> Discord's own app is not something Discord's official bot and OAuth2 APIs are
> designed for, and it may break Discord's Terms of Service
> (https://discord.com/terms). Discord can respond by limiting or permanently
> closing your account. Lumina cannot prevent that and cannot undo it.
>
> If you continue:
>
> - Lumina signs in as you. Everything it sends is sent from your account.
> - You type your email, password and, if your account has one, your
>   second-factor code into Lumina itself. Lumina sends them to Discord and
>   nowhere else, and never stores them. Only what Discord gives back to keep
>   you signed in is kept, in your operating system's credential store; Lumina
>   never shows it or writes it to a file.
> - Lumina only does what you do in its window. It does not automate your
>   account.
> - You can turn this off in Settings at any time. That signs you out and
>   deletes the stored login.
>
> The rules change, so read the current terms yourself before you decide. If
> you are not willing to risk this account, use the official tier or a
> different account.
>
> [ I understand this can get my account restricted or banned ]   [ Cancel ]

The accept button is never the default action and is never pre-selected. Closing
the window or pressing Cancel leaves the session tier off.

## For the maintainer: registering the application

The official tier signs in with an `OAuth2` application that the project
registers once, in [Discord's developer portal](https://discord.com/developers/applications)
(decided in [ADR 0003](adr/0003-discord-access-model.md)). Lumina cannot sign
anyone in until this is done, and nothing in the code can do it for you.

1. Create an application. Its name and icon are what users see on Discord's
   login page, so use "Lumina" and say it is unofficial in the description.
2. Under *OAuth2*, turn on the **public client** setting. Lumina is a program on
   the user's computer and cannot keep a client secret, so it uses PKCE instead
   and never has one. Do not put a client secret anywhere in the repository.
3. Under *OAuth2 → Redirects*, add every one of these addresses, exactly
   (Discord compares them character for character, port included):

   ```text
   http://127.0.0.1:49251/callback
   http://127.0.0.1:49252/callback
   http://127.0.0.1:49253/callback
   http://127.0.0.1:49254/callback
   http://127.0.0.1:49255/callback
   ```

   Lumina listens on the first of these ports that is free (the list is
   `REDIRECT_PORTS` in `crates/lumina-discord/src/oauth.rs`).
4. Copy the *application id* (the client id) into `OAUTH_CLIENT_ID` in the same
   file. It is public, not a secret, and is visible in the login page's address.
5. Check Discord's current OAuth2 documentation, because what a public client
   may do has changed before: that the token exchange works with PKCE and no
   secret, that the `iss` parameter is still sent on the return, and that those
   two scopes still give the account and the server list.

Everything above is written against Discord's documentation but **has never been
tried against Discord**: the tests use servers on the loopback address.
