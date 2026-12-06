# Architecture decision records

An architecture decision record (ADR) is a short document that captures one
significant decision: the context, the options considered and what was chosen.
They exist so that nobody has to guess *why* the project works the way it does.

## Index

| # | Title | Status |
| --- | --- | --- |
| [0001](0001-ui-framework.md) | UI framework | Accepted |
| [0002](0002-plugin-runtime.md) | Plugin runtime | Proposed |
| [0003](0003-discord-access-model.md) | Discord access model | Proposed |

## Statuses

- **Proposed**: under discussion, nothing may depend on it yet.
- **Accepted**: decided; the code follows it.
- **Superseded by NNNN**: replaced by a later record. Keep the old file.

## Writing a new record

Copy the structure of an existing record, take the next number and add it to the
index above. Keep it short. Never rewrite history: to change a decision, write a
new record that supersedes the old one.
