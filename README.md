# cyst

`cyst` is a systemd TUI and CLI built on [matchmaker](https://github.com/Squirreljetpack/matchmaker). It lists and manages systemd units across both `system` and `user` scopes, locally or on a remote host over SSH.

---

<img src=".README.assets/splash.png" alt="Network-filtered systemd unit list with NetworkManager status preview and resource footer" width="100%" />

## Installation

##### npm

```sh
npm install -g @squirreljetpack/cyst
```

##### Cargo

```sh
cargo install --git https://github.com/Squirreljetpack/cyst
```

## And now for a brief poem

- **Units** of systemd, that you can sort & filter in this
- **New** ly created, new-fangled UI on GNU software, ~~pneumonia!~~ producing
- **Information** on `Status`, `Logs`, `Deps`, `Props`, and `Unit` files, all the
- **Things** you can do are many: start/stop/edit/disable/mask/copy, oh joy
- **Systemctl** is a word and not a boy.

And now, back to our regularly scheduled programming:

## CLI

`cyst` forwards subcommands to `systemctl`/`systemd` D-Bus:

- uniform flag handling
- unit/scope resolution
- automatic auth elevation
- unit picker
- aliases can be defined in `[aliases]` in `config.toml` and are visible in `--help`.
- `--json` produces structured output (`list-units`, `list-timers`).

```sh
cyst status nginx
cyst up nginx                   # enable --now nginx
cyst failed                     # list-units --state=failed
cyst r                          # opens picker to choose unit to restart
cyst logs                       # TODO: this is just journalctl, remove it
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
