# How Lumina connects to Discord

Decided in [ADR 0003](adr/0003-discord-access-model.md) (option C). **Nothing
here is built yet:** today the window shows made-up preview data and cannot sign
in. This page says what will exist and what you will be told before you take a
risk.

Lumina is unofficial. It is not affiliated with, endorsed by or sponsored by
Discord Inc.

## Two tiers

| Tier | What it does | Risk to your account |
| --- | --- | --- |
| **Official** (the default) | Uses only what Discord's documented `OAuth2` and bot APIs allow, with the permissions you or a server owner grant. | The normal risk of authorising an application. |
| **Session** (opt-in) | Signs in as you, with the same kind of connection Discord's own apps use, so Lumina can behave like a full chat client. | **Real.** See the notice below. |

A fresh install is always on the official tier. The official tier cannot show
your whole chat the way Discord's own app does: a bot only sees the servers it
was added to, and `OAuth2` scopes do not expose everything. What it cannot do is
not offered until you opt in to the session tier.

You can see which tier is active in the window, and you can switch the session
tier off in Settings at any time. Switching it off signs you out and deletes the
credential Lumina stored.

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
> - Your login is stored in your operating system's credential store. Lumina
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
