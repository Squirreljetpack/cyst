# cyst - systemctl tui

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/cyst/)

`cyst` is a systemd TUI and CLI built on [matchmaker](https://github.com/Squirreljetpack/matchmaker). It lists and manages systemd units across both `system` and `user` scopes, locally or on a remote host over SSH.

---

<img src=".README.assets/splash.png" alt="Network-filtered systemd unit list with NetworkManager status preview and resource footer" width="100%" />

## Installation

Get the binary with the install script (or choose one of the options below)

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/Squirreljetpack/cyst/main/install.sh | sh
```

##### AUR

```sh
yay -S cyst-bin
```

##### npm

```sh
npm install -g @squirreljetpack/cyst
```

##### Cargo

```sh
cargo install --git https://github.com/Squirreljetpack/cyst
```

## a brief poem

- **Units** of systemd, that you can sort & filter in this
- **New** ly made, new-age UI on GNU system, ~~pneumonia!~~ producing
- **Information** on `Status`, `Logs`, `Deps`, `Props`, and `Unit` files, all the
- **Things** you can do there are many: start/stop/edit/disable/mask/copy, oh joy
- **Systemctl** is a word and not a boy.

and now, back to our regularly scheduled programming

## CLI

`cyst` forwards subcommands to `systemctl`/`systemd` D-Bus:

- uniform flag handling
- unit/scope resolution
- automatic auth elevation
- unit picker
- aliases can be defined in `[aliases]` in `config.toml` and are visible in `--help`.
- `--json` produces structured output (`list-units`, `list-timers`).
- `cyst` alone starts the TUI, wherein selecting one or more items will present options. Press `alt-h` or `F1` to display help.

```sh
cyst status nginx
cyst up nginx                   # enable --now nginx
cyst failed                     # list-units --state=failed
cyst r                          # opens picker to choose unit to restart
cyst logs                       # TODO: this is just journalctl (?)
```

### Remote hosts

You can control remote systems without installing `cyst` there:

```sh
cyst --host user@server
cyst -R                         # fuzzy-pick host from ~/.ssh/config
```

interactive edits/escalation use `ssh -t`.

### Authentication

Mutations try Polkit over D-Bus first (`AllowInteractiveAuthentication`) and fall back to a suspended TUI/terminal prompt or the configured escalate command:

```toml
[auth]
mode = "auto"            # "auto" | "polkit" | "sudo" | "none"
escalate_cmd = ["sudo"]  # e.g. ["run0"] or ["doas"]
remote_escalate = "ask"  # "never" | "ask" | "auto"
confirm_destructive = true
```

## Configuration

Check `cyst --help`.

### Videos

<details>
<summary>overview</summary>

https://github.com/user-attachments/assets/86243549-2e94-46ef-a141-a0ddd0ce8b05

</details>
<details>
<summary>cli</summary>

https://github.com/user-attachments/assets/c3a9ca9c-518d-4923-900e-b26ac49dd060

</details>

