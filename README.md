<div align="center">

<img src="docs/logo.svg" width="96" alt="">

# cas

**Keep working in Claude Code when an account hits its limit.**

Run several Claude accounts side by side on one Mac. `cas` shows how full each one is,<br>
starts `claude` on one that has room, and carries your conversation to the next when it runs out.

[![CI](https://github.com/ironbee-ai/claude-account-switcher/actions/workflows/ci.yml/badge.svg)](https://github.com/ironbee-ai/claude-account-switcher/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: macOS](https://img.shields.io/badge/platform-macOS-lightgrey.svg)
[![Release](https://img.shields.io/github/v/release/ironbee-ai/claude-account-switcher?color=orange)](https://github.com/ironbee-ai/claude-account-switcher/releases/latest)

[Install](#install) · [Usage](#usage) · [Menu bar](#menu-bar) · [How it works](#how-it-works) · [FAQ](#faq) · [Türkçe](README.tr.md)

</div>

<p align="center">
  <img src="docs/demo.svg" width="820" alt="cas listing three accounts with their limits, starting claude on one with room, and moving an open conversation to another account">
</p>

## Why

A Claude Code session lives on one account. When that account reaches its 5-hour or weekly limit, the session stops, and picking the work up on another account means signing out, signing in and finding your place again.

`cas` removes those steps. Every account stays signed in, the limits are always on screen, and the conversation moves with you.

## Features

- **Accounts side by side.** Each account signs in once, through Claude Code's own login. Settings, skills and conversation history are shared between them.
- **Limits at a glance.** 5-hour and 7-day usage for every account, with the address each one is signed in as, in the status line, in `cas`, and in a menu bar panel.
- **Starts where there is room.** `claude` opens on your preferred account, or on the next one once that reaches 90%.
- **Moves open conversations.** When an account fills up mid-session, the same conversation continues on the next account at the end of the turn. Nothing to type.
- **Move on demand.** `!cas next` inside a session takes the conversation to another account without closing it.
- **Stays accurate.** Asks Anthropic for each account's usage, so a new account shows its limits at once and the numbers hold even when an account is also used elsewhere. `cas poll off` turns that off.
- **Stays out of your sign-ins.** Logins are created and renewed by Claude Code alone. `cas` only chooses which one to start with.

## Install

Requires macOS, [Homebrew](https://brew.sh), and [Claude Code](https://code.claude.com) on your `PATH`.

```bash
brew install ironbee-ai/tap/cas
```

```bash
cas
```

The first run opens a window. Click **Set Up**, and the menu bar icon appears.

<p align="center">
  <img src="docs/welcome.png" width="760" alt="The window a new install opens, before and after clicking Set Up: three changes to Claude Code's settings, each ticked off once it is made">
</p>

Then add your other accounts, one at a time:

```bash
cas add
```

Open a new terminal and type `claude` as you always do.

<details>
<summary><strong>What Set Up changes</strong></summary>

<br>

The button, and `cas setup` in a terminal if you prefer, make four changes and leave anything you already configured alone:

- Adds a status line command to `~/.claude/settings.json`. This is where limits are read from.
- Adds two hooks (`Stop` and `StopFailure`) to the same file. They are what moves an open session.
- Adds `alias claude='cas run --'` to `~/.zshrc`, so a plain `claude` goes through `cas`.
- Starts the menu bar app and registers it to start at login. `cas menubar off` undoes that, `cas menubar on` brings it back.

Choosing **Not Now** changes nothing. The panel then keeps a **Finish Setting Up…** row that opens the window again.

</details>

<details>
<summary><strong>Updating, and building from source</strong></summary>

<br>

To update, refresh Homebrew and upgrade the package. The menu bar app notices and restarts itself as the new version within a few seconds.

```bash
brew update && brew upgrade cas
```

Homebrew looks for new versions only once a day on its own, so without `brew update` a release from today can be missed. `cas --version` shows what is installed.

Without Homebrew, a Rust toolchain (1.92 or newer) builds both programs from source. Run `cas` afterwards, as above.

```bash
cargo install --git https://github.com/ironbee-ai/claude-account-switcher cas cas-menubar
```

</details>

<details>
<summary><strong>Signing in to the right account</strong></summary>

<br>

Your existing login is the `default` account. `cas add` names the new one (`account1`, `account2`, or a name you pass: `cas add work`) and opens the Claude sign-in page.

The browser signs in as whichever account is logged in to claude.ai there. If the new account ends up on the same sign-in as an existing one, `cas` says so and does not use it, since the two would share one limit: log out of claude.ai in the browser and press Enter to sign in again. Until then the panel shows it as `Same as Default` instead of signed in. `cas add --email you@example.com` fills in the address for you.

One address can hold two accounts: a personal plan and a seat in an organization. Add each on its own and choose the organization on the sign-in page. `cas` tells them apart by organization and shows its name where the address repeats.

</details>

## Usage

| Situation | What happens |
|---|---|
| You start a session | `cas` lists your accounts with how full each is and asks which to use. Enter takes the suggested one: the preferred account, or the next one with room if that is at 90% or more |
| You would rather not be asked | `cas ask off`, and the suggested account is used straight away |
| The account fills up mid-session | When Claude finishes its turn, the session closes and the same conversation reopens on the next account with room |
| A turn dies of a rate limit | Same move, and `Continue from where you left off.` is sent so the work resumes |
| You want to move now | Type `!cas next` in Claude's prompt, or `!cas next --to account2` for a specific account |
| The session is already closed | `cas next` in the terminal reopens the latest conversation on the next account |

The leading `!` runs the command directly instead of sending it to Claude.

The question at the start is skipped with a single account, with `--account`, and for `claude -p` runs.

A move is a restart of Claude on the same conversation, which has a few consequences:

- It happens only between turns, never while Claude is working or has background tasks running.
- Text you were typing but had not sent is lost.
- The new account reads the conversation from the start, so the first message after a move uses more of its limit than usual.
- It applies to sessions started through `cas`. A session started with `--account` moves only when you ask.

### Commands

| Command | Does |
|---|---|
| `cas` | List accounts with usage and reset times |
| `cas add [name]` | Add an account and sign in |
| `cas login <name>` | Sign in again to an existing account |
| `cas next [--to name]` | Move to the next (or the named) account and continue the conversation |
| `cas use <name>` | Choose the preferred account |
| `cas auto on\|off` | Turn automatic account selection and automatic moves on or off |
| `cas ask on\|off` | Ask which account to use each time `claude` starts (on by default) |
| `cas poll on\|off` | Ask Anthropic for the limits of accounts you are not using right now (on by default) |
| `cas run --account <name> -- …` | Start on a specific account for one run |
| `cas list --check` | Also ask Claude Code whether each sign-in is still valid |
| `cas menubar on\|off` | Start or stop the menu bar app |
| `cas rename <name> <new-name>` | Give an account another name; it stays signed in |
| `cas remove <name>` | Stop managing an account; its folder and sign-in stay |

To change the 90% threshold, put `threshold = 80` at the top of `~/.config/cas/profiles.toml`.

## Menu bar

<p align="center">
  <img src="docs/panel.png" width="760" alt="The panel that opens from the menu bar icon, in light and dark: a menu listing each account with the address it is signed in as and two glasses showing its 5-hour and 7-day usage">
</p>

Click the icon to open the panel. It is a menu: one row per account (`default` reads Default, `account1` reads Account 1), with the address it is signed in as and a glass for each limit, filled to how much is used, next to the time it empties again.

- **Check mark:** where `claude` would start right now. Click another account to make it the preferred one.
- **Red glass:** that limit is over the threshold.
- **Sign In…:** starts the sign-in for an account that has none.
- **The cross on a row:** removes that account from `cas`, after asking. Its sign-in stays on the Mac, as with `cas remove`.
- **Below the accounts:** automatic switching, asking at start, and keeping limits current, each on or off.
- **Commands:** opens a short list of what to type in the terminal or inside Claude. Click one to copy it.

The panel follows the system's light or dark appearance and accent colour, and closes when you click elsewhere. You get a notification when an account crosses the threshold.

<p align="center">
  <img src="docs/icon-states.svg" width="760" alt="The menu bar icon in each state, on a light and a dark menu bar">
</p>

The icon itself is a glass that fills as the limit is used. The title next to it names the account a new session would start on and how full it is, for example `Account 1 12%`.

- **Closed rim:** automatic switching is on.
- **Rim open at the top:** automatic switching is off.
- **Exclamation mark:** no account has room.

## Keeping limits current

Claude Code reports limits only for the account a session is running on. If the same account is also used somewhere else, the number recorded here goes stale, and `cas` may send a session to an account that is in fact full.

So `cas` asks Anthropic directly, unless you turn that off with `cas poll off`:

- **When:** every 5 minutes from the menu bar app, and when you run `cas`, start `claude`, or a session is about to move. A launch waits at most 3 seconds for the answer.
- **How:** it reads the access token Claude Code stored in the macOS Keychain and sends it to `api.anthropic.com/api/oauth/usage`, and nowhere else.
- **What it never does:** write the token to disk, log it, or refresh it. Refreshing would replace the token under Claude Code and sign the account out.

Two things to know:

- A sign-in lasts about 8 hours and only Claude Code can renew it. For an account nobody opened a session on in that time, the menu bar app starts Claude Code in the background for a few seconds (`claude --print /usage`, which sends nothing to Claude) so that it renews the sign-in itself. Without the menu bar app, start a session on the account once.
- Anthropic allows only a few usage checks per account in a short time and shuts an account out for up to an hour after too many. `cas` asks about an account at most once every 3 minutes and waits as long as Anthropic says; `cas list` tells you when it is waiting.
- Some plans have a weekly limit for one model on top of the one for all models. When that one is the fuller of the two, the panel adds a line under the glasses (`Fable only 60%`), `cas list` has a column for it, and it counts as how full the account is. Claude Code does not report it to the status line, so it is known only while `cas` asks Anthropic.

### The account the Claude desktop app uses

The desktop app runs its Code sessions on the default account (`~/.claude`) and holds that sign-in itself: the copy a terminal would use is cleared from the Keychain. `cas` then cannot read the account's limits, and a terminal session cannot start on it.

- The panel shows the row as `Desktop app only` with **Read Limits…**. Clicking it, or `cas login default`, signs the same account in once more, in a folder of its own (`~/.config/cas/watch`) that the desktop app does not touch.
- From then on the row shows the account's limits, including what the desktop app uses, marked `limits only`. Terminal sessions start on your other accounts.
- A reading that has gone out of date is shown as `–`, never as 0%. An account whose sign-in is gone says `Signed out`.
- The endpoint is the one Claude Code's own usage view reads, but Anthropic does not document it. If its shape changes, polling stops quietly and `cas` carries on with status line data.

Polling is off by default.

## How it works

<p align="center">
  <img src="docs/how-it-works.svg" width="820" alt="How a session moves: cas starts Claude Code on an account with room; when a turn ends at the threshold or on a rate limit, a hook asks cas to move; cas reopens the same conversation on the next account">
</p>

An account is a Claude Code config folder with its own login:

```
~/.claude/                       the default account; source of everything shared
~/.claude-accounts/<name>/       the other accounts (each a CLAUDE_CONFIG_DIR)
~/.config/cas/profiles.toml      accounts, preferred account, settings
~/.config/cas/state/<name>.json  the usage each account last reported
```

- **Shared:** in every account folder, `projects`, `file-history`, `todos`, `plans`, `skills`, `agents`, `commands`, `plugins`, `settings.json`, `CLAUDE.md`, `keybindings.json` and `history.jsonl` are symlinks into `~/.claude`. That is why a conversation started on one account can continue on another.
- **Not shared:** the sign-in. Claude Code keeps a separate Keychain entry and a separate `.claude.json` per config folder.
- **Limits:** Claude Code passes `rate_limits` to the status line command. `cas statusline` records them for the session's account. A window whose reset time has passed counts as empty.
- **Choosing an account:** the preferred one first; if either of its windows is over the threshold, the first account after it in the list that has room.
- **Moving a session:** `cas run` starts Claude as a child process and waits. At the end of a turn the hook (`cas hook`) leaves a request if the account is over the threshold or the turn ended in a rate-limit error. `cas run` then stops Claude and starts `claude --resume <session>` on the next account. An account that returned a rate-limit error is not moved back to for an hour.
- **Folder trust:** when you have answered "Yes, I trust this folder" under one account, `cas` records the same answer for the others, so a move does not stop at that question.

### What it touches

| Where | What |
|---|---|
| `~/.claude/settings.json` | Adds `statusLine` and two `hooks` entries (`cas setup`) |
| `~/.zshrc` | Adds the `claude` alias (`cas setup`) |
| `~/Library/LaunchAgents/dev.cas.menubar.plist` | Login item for the menu bar app (`cas setup`, `cas menubar on`) |
| `<account>/.claude.json` | Sets `hasTrustDialogAccepted` for a folder another account already trusts |
| macOS Keychain | Read-only; not at all after `cas poll off` |

## FAQ

**Does it work with the Claude desktop app?**
No. The desktop app uses its own sign-in, and the only way to change account there is to sign out and in again. `cas` is for Claude Code in a terminal.

**Do I lose context when a conversation moves?**
No. The conversation is the same session, reopened with `claude --resume`. What you lose is the prompt cache: the new account reads the conversation from the start, so the first message after a move costs more than usual.

**Does it store or copy my tokens?**
No. Claude Code signs each account in and keeps its token in the macOS Keychain. `cas` reads a token only to ask Anthropic for that account's usage, and sends it nowhere else. `cas poll off` stops even that.

**Will it interrupt Claude in the middle of something?**
No. Automatic moves happen when a turn has finished and no background task is running. Only `!cas next`, which you type yourself, moves immediately.

**How do I undo it?**
`cas menubar off` removes the login item. Delete the `statusLine` and `hooks` entries from `~/.claude/settings.json` and the alias from `~/.zshrc`. `cas remove <name>` stops managing an account; `claude auth logout` with that account's `CLAUDE_CONFIG_DIR` signs it out.

**Linux or Windows?**
Not yet. The menu bar app, the Keychain access and the login item are macOS-specific.

## Limitations

- **Limits in the status line need a Pro, Max or Ultra plan,** and appear after a session's first reply.
- **The rate-limit path is tested against a stand-in for Claude only.** The move at the threshold was tested with real accounts; triggering a real rate-limit error means filling an account.
- **Menu bar notifications appear under "Script Editor".** The app is not a signed `.app` bundle yet.

## Terms of use

Read Anthropic's terms before using this. Their consumer terms do not allow sharing an account's login with anyone else or letting someone else use your account, and plan limits are defined for individual use. `cas` is meant for one person moving between accounts that are their own. Using it to share accounts between people risks having those accounts closed.

`cas` is an independent project. It is not affiliated with or endorsed by Anthropic.

## Contributing

Issues and pull requests are welcome.

```bash
cargo test
```

- `crates/core`: accounts, shared links, recorded usage, account selection, session moves, polling
- `crates/cli`: the `cas` command
- `crates/menubar`: the menu bar app

## License

[MIT](LICENSE)
