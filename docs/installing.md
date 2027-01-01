# Installing

Lustrum is installed for one user, by a script. It needs no administrator.

- [Which systems](#which-systems)
- [Installing a release](#installing-a-release)
- [What the script does](#what-the-script-does)
- [Upgrading](#upgrading)
- [Uninstalling](#uninstalling)
- [Warnings of your system](#warnings-of-your-system)
- [Checking a download](#checking-a-download)
- [Building from source](#building-from-source)
- [If the service fails](#if-the-service-fails)
- [Backing up and moving the database](#backing-up-and-moving-the-database)

## Which systems

| | A release needs at least | Tested on |
|---|---|---|
| Windows | x64 | Windows 11 |
| macOS | macOS 15, Apple silicon | macOS 26 |
| Linux | x86_64, glibc 2.28 | Ubuntu 26.04 |

The programs of each release are also started once on macOS 15, AlmaLinux 8 and Debian 12, before it is published. We haven't tried others. On a system that a release isn't for, the script says so before it downloads anything. You can still try to [build Lustrum yourself](#building-from-source).

If you use Claude Code in WSL, install Lustrum on Windows, and [add WSL's folder](configuration.md#wsl).

On Linux, the app needs a desktop and [some libraries](#libraries-on-linux). Without the libraries, as on a server, the script installs only the command line.

## Installing a release

**Windows:** open Terminal or PowerShell from the Start menu, and run

```powershell
irm https://github.com/DrBarnabus/lustrum/releases/latest/download/install.ps1 | iex
```

**macOS, Linux, and Git Bash or MSYS2 on Windows:** run

```sh
curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/install.sh | bash
```

At the end of a first installation, the script asks whether to install [the skill for agents](agents.md#the-skill). It also says if [your PATH](#path) lacks something. Then try it:

1. Open Lustrum from the Start menu, from `~/Applications` on macOS, or from the applications of your Linux desktop.
2. Open a new terminal, and run `lustrum status`. It says what is wrong, if anything is, and how far your sessions are imported.

The first import begins at once. Until it has ended, numbers can be too low, and the app and the command line say that an import is under way.

### PATH

The programs are in `~/.local/bin`, which on Windows is `C:\Users\<you>\.local\bin`. If that folder isn't on your PATH, your terminal doesn't find `lustrum`. The script never changes your PATH, but ends by saying what to add and where:

- **Windows:** search the Start menu for "environment variables", choose "Edit environment variables for your account", and add the folder to `Path`.
- **zsh and Bash:** add the line `export PATH="$HOME/.local/bin:$PATH"` to the file that the script names.
- **fish:** run `fish_add_path ~/.local/bin` once.

Then open a new terminal. The app works without this.

### A certain release

With Bash, add the version at the end:

```sh
curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/install.sh | bash -s -- --version 0.2.0
```

In PowerShell, options need another form:

```powershell
& ([scriptblock]::Create((irm https://github.com/DrBarnabus/lustrum/releases/latest/download/install.ps1))) -Version 0.2.0
```

A version older than the installed one is refused, because it may not be able to use the database any more.

`--from PLACE`, or `-From PLACE`, takes the files of a release from a folder, as in [Checking a download](#checking-a-download), or releases from another address than GitHub's.

## What the script does

It compares the download with the checksums of the release before it changes anything. Then it

- puts `lustrum`, `lustrumd` and `lustrum-app` into `~/.local/bin`, and the licence notices into `~/.local/share/doc/lustrum`.
- adds the app to your applications as Lustrum: a shortcut in the Start menu on Windows, `Lustrum.app` in `~/Applications` on macOS, and on Linux an entry in `~/.local/share/applications` with icons in `~/.local/share/icons/hicolor`. If something else is there under that name, it stays, and the script says so.
- starts the service, `lustrumd`, now and whenever you log in. [Its commands](command-line.md#the-service) turn that off.
- asks for each [source](configuration.md#sources), only at a first installation, whether to install [the skill for agents](agents.md#the-skill) there. The answer is no, unless you say yes. Where nobody can be asked, it isn't installed, and the script says how to do that later.

If the download fails, nothing is changed. If something fails later, the script says what is left to do.

## Upgrading

Run the same command again. `lustrum status` and the app say when [there is a newer release](configuration.md#newer-releases). Lustrum never upgrades itself.

- **What stays:** your database, configuration and [folders](configuration.md#folders). If you have turned off the start at login, it stays off.
- **If it fails,** the installed version stays as it is and keeps running.
- **An open window of the app** stays open, with the version from before. Close it and open it again. After `install.ps1`, that version stays in a folder beside the programs until a later upgrade.
- **The skill** is updated where it is installed. A copy that you have edited is left alone. An upgrade doesn't ask whether to install it: [`lustrum skill install`](agents.md#the-skill) does that.

## Uninstalling

**Windows, in PowerShell:**

```powershell
irm https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.ps1 | iex
```

**macOS, Linux, Git Bash and MSYS2:**

```sh
curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.sh | bash
```

This removes the programs, the app's entry, the notices, the start at login, and the skill from every source. What stays:

- **Your data, unless you say yes** when the script asks whether to delete it: the configuration, the database, the logs, and the filter and the place of the window that the app remembers. The database is the only copy of sessions that Claude Code has deleted, so [keep a copy](#backing-up-and-moving-the-database) if you may want it again.
- **A skill that you have edited,** or one in a source that can't be reached. The script names it.
- **Your PATH.** Take the folder off it yourself, if no other program needs it.

To delete the data without being asked, or later, run the script with an option:

```sh
curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.sh | bash -s -- --delete-data
```

```powershell
& ([scriptblock]::Create((irm https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.ps1))) -DeleteData
```

## Warnings of your system

The programs aren't signed by a publisher that Windows or macOS knows, and Apple hasn't notarised them. There are [checksums and a proof of origin](#checking-a-download) instead.

- **Windows, Smart App Control:** where it is on, it blocks unknown programs that aren't signed, and [Microsoft offers no way](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003) to allow a single one. The script should then say that a program doesn't run on this computer, and change nothing. We haven't seen this ourselves. Whether it is on is shown in Settings, under Windows Security > App & browser control. Turning it off lowers the protection from all programs, so that is for you to weigh up.
- **Windows, virus scanners:** we don't know what every scanner makes of a new program that isn't signed. If yours reports one, please [tell us](https://github.com/DrBarnabus/lustrum/issues/new?template=problem.yml).
- **macOS:** the script's downloads start without a warning. If you download an archive with a browser instead, macOS blocks its programs, so use the script.

## Checking a download

The script compares the archive with the release's `SHA256SUMS`. That finds a damaged download, but both files come from the same place. GitHub also keeps a proof that a file was built by this repository's release workflow, from the source of that version. To check it, you need [GitHub's command line](https://cli.github.com), signed in.

1. Download the release into a folder:

   ```sh
   gh release download v0.2.0 --repo DrBarnabus/lustrum --dir lustrum-0.2.0
   ```

2. Check each file that you are going to use. These are `SHA256SUMS`, the archive for your system, and `install.sh` or `install.ps1`:

   ```sh
   gh attestation verify lustrum-0.2.0/SHA256SUMS --repo DrBarnabus/lustrum --signer-workflow DrBarnabus/lustrum/.github/workflows/release.yml --source-ref refs/tags/v0.2.0
   ```

   It ends with an error if the file isn't what the workflow made.

3. Install from the folder, with Bash:

   ```sh
   bash lustrum-0.2.0/install.sh --from lustrum-0.2.0
   ```

   or in PowerShell:

   ```powershell
   powershell -ExecutionPolicy Bypass -File lustrum-0.2.0\install.ps1 -From lustrum-0.2.0
   ```

This proves where the files come from, not that the programs are free of faults.

## Building from source

You need Git, [Rust](https://rustup.rs) and your system's tools for C and C++. The script checks for the last two, and says what is missing. Lustrum itself needs no administrator, but installing those tools can.

```sh
git clone https://github.com/DrBarnabus/lustrum.git
cd lustrum
```

| | Windows, in PowerShell | macOS, Linux, Git Bash and MSYS2 |
|---|---|---|
| Install or upgrade | `powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -FromSource` | `scripts/install.sh --from-source` |
| Uninstall | `powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1` | `scripts/uninstall.sh` |

The first build takes several minutes, because it compiles DuckDB and the app. To upgrade, run `git pull` first. `just install` does the same as `scripts/install.sh --from-source`, on Windows too. It needs [just](https://github.com/casey/just) 1.56 or later, and on Windows also Git for Windows in its default folder. Without `--from-source`, the scripts get the latest release, also in a checkout.

**The version comes from Git:** `lustrum --version` says `0.1.1-preview.9+b5bcc5f` for the ninth commit after 0.1.0, which leads to 0.1.1. That needs the whole history and its tags, so a clone made with `--depth` only builds after `git fetch --unshallow --tags`. A source archive has no history and builds as 0.0.0, unless you set `LUSTRUM_VERSION` to its version. Uncommitted changes are pointed out, because the version says nothing about them.

### Libraries on Linux

The app needs some libraries. On Debian and Ubuntu they are in these packages: the first line is for running it, the second for building it, and the third for a graphics driver, which most desktops have.

```sh
sudo apt install libfontconfig1 libxcb1 libxkbcommon0 libxkbcommon-x11-0
sudo apt install pkg-config libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
sudo apt install libvulkan1 mesa-vulkan-drivers
```

If the script has left out the app because they were missing, install them and run it again. Once the app is installed, an upgrade needs them too.

## If the service fails

If `lustrum` says that the service can't be started, look at the latest [log](configuration.md#logs) of `lustrumd` first:

- **It doesn't say why the service stopped:** after an upgrade, it may still be updating the database. Wait for some minutes, and run `lustrum service start`.
- **It names `config.toml`:** correct [that file](configuration.md), and run `lustrum service start`.
- **It says that this version of Lustrum only supports an older schema version:** the database is fine, but comes from a newer Lustrum. Install that one again.
- **It says that the database is damaged or could not be migrated:** [restore a backup](#restoring-a-backup) if you have one.

Without a backup, you can start again with an empty database:

1. Close the app, and don't use `lustrum` until the last step, because both start the service again. An agent mustn't use it either.
2. Run `lustrum service stop`.
3. Move everything whose name begins with `lustrum.db` out of the [data folder](configuration.md#folders), into one other folder.
4. Run `lustrum service start`.

Lustrum then imports the sessions that Claude Code still has. Those that it has deleted are only in the files that you moved, so keep them.

If none of this helps, [report it](https://github.com/DrBarnabus/lustrum/issues/new?template=problem.yml).

## Backing up and moving the database

**Claude Code deletes old session files. What Lustrum has collected from them is then only in its database, and nothing can make it again.** Lustrum makes no backups itself.

The database is the file `lustrum.db` in the [data folder](configuration.md#folders), which is `~/.local/share/lustrum` unless you have changed it. `lustrum status` shows it, but starts the service, so look before you begin. `analytics.duckdb` beside it is only a copy for faster answers, which Lustrum makes again when it is missing.

### Making a backup

1. **Close the app,** and don't use `lustrum` until the last step, because both start the service again. An agent mustn't use it either.
2. **Stop the service:** `lustrum service stop`
3. **Look into the data folder:** `ls ~/.local/share/lustrum`, also in PowerShell. If there is a `lustrum.db-wal`, part of the data is in that file, and a copy of `lustrum.db` would be incomplete or even empty. The service then runs again, or didn't end properly. Run `lustrum service start`, then `lustrum service stop`, and look again. Only go on once the file is gone.
4. **Copy `lustrum.db`:**

   ```sh
   cp ~/.local/share/lustrum/lustrum.db ~/lustrum-backup.db
   ```

   In PowerShell:

   ```powershell
   Copy-Item "$HOME\.local\share\lustrum\lustrum.db" "$HOME\lustrum-backup.db"
   ```

5. **Start the service:** `lustrum service start`

If you have a `config.toml`, copy that too. It is in the [configuration folder](configuration.md#folders). The backup has the titles, paths and branch names of your sessions, so keep it as private as those.

### Restoring a backup

You need the version of Lustrum that made the backup, or a newer one.

1. Close the app, and don't use `lustrum` until step 5. An agent mustn't use it either.
2. Run `lustrum service stop`.
3. Move everything whose name begins with `lustrum.db` out of the data folder, into one other folder. Keep these files until you have seen that the backup works.
4. Copy the backup into the data folder as `lustrum.db`. If you have a copy of `config.toml`, put it back into the configuration folder.
5. Run `lustrum service start`, and then `lustrum report --by project --since all`. It should show your old projects.

Lustrum then reads again what has happened since the backup, as far as Claude Code still has the files.

### Moving to another computer

[Make a backup](#making-a-backup) on the old computer. Install Lustrum on the new one, and [restore the backup](#restoring-a-backup) there. If you take `config.toml` along, check that the folders in it exist on the new computer.

Lustrum keeps the old sessions and adds those of the new computer. It can't merge two databases, so what the new computer had collected before isn't in the restored one. It is collected again from the files that are still there.

### Moving to another folder

The database has to be on a disk of this computer, not on a network drive.

1. Close the app, and don't use `lustrum` until step 5, because it would make a new database in the old place. An agent mustn't use it either.
2. Run `lustrum service stop`.
3. Move the whole data folder. It has to be called `lustrum`, inside a folder of your choice, such as `/data/lustrum`.
4. Set `XDG_DATA_HOME` to the folder around it, and have Lustrum remember it:

   ```sh
   export XDG_DATA_HOME=/data
   lustrum service enable
   ```

   In PowerShell, the first line is `$env:XDG_DATA_HOME = 'D:\data'`.

   `enable` lists the folders that Lustrum uses from now on. **If it reports an error, or names another folder for the database, don't go on.** The next start would make an empty database in another place. Solve the problem and run `enable` again. To give up, move the folder back, set `XDG_DATA_HOME` as it was before, or remove it, and run `enable` again if it had named another folder.

5. Run `lustrum service start`, and then `lustrum report --by project --since all`. It should show your projects.

`enable` also turns on the start at login, which `lustrum service disable` turns off again. It saves the folders that all variables of this shell lead to, so if you once installed Lustrum with `XDG_CONFIG_HOME` or `CLAUDE_CONFIG_DIR` set, they have to be set here too. After that, nobody needs `XDG_DATA_HOME` any more.
