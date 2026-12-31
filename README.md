# gitgui

A small native Git GUI for Linux. It shows which branches exist, lets you create and manage branches and tags, runs git commands, and draws branches and tags as a graph. If a repository is on your Gitea server, it shows pull requests and check results too.

It uses the `git` you have installed, with your own settings, hooks and sign-in.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/dark.png">
  <img src="docs/light.png" alt="The gitgui window: branches and tags on the left, the commit graph in the middle, details of the selected branch on the right">
</picture>

## Install

Download the AppImage from the [Releases page](https://github.com/redcodemohammed/gitgui/releases), then make it executable and start it. It is for 64-bit Intel and AMD computers with Ubuntu 22.04 or anything newer, and uses the git you have installed.

```bash
chmod +x gitgui-*-x86_64.AppImage
```

```bash
./gitgui-*-x86_64.AppImage path/to/repository
```

If it says that FUSE is missing, start it with `--appimage-extract-and-run` before the path.

## Build and run

You need git, Rust 1.100 or later, and these packages (Ubuntu names):

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev
```

```bash
cargo run --release -- path/to/repository
```

Without a path it opens the repository in the current folder, or the last one you used.

## What it does

- **Branches and tags:** create, switch, rename, merge, rebase, publish, change upstream, delete. Tags can be plain or have a message, and are only pushed when you say so. Right-click anything, or use the details on the right.
- **Worktrees:** keep several branches checked out at once, each in its own folder. Choose **New worktree…** on any branch, tag or commit. With more than one, they are listed under your branches, where you can open, move, lock and remove them. A folder icon marks branches that another worktree has checked out, and Enter on one opens that worktree. Removing one deletes its folder and keeps its branch, and you first see any uncommitted files that would be lost.
- **Commands:** type any git command at the bottom, without the word `git`. Commands that can destroy work ask first.
- **Conflicts:** when a merge or rebase stops, a resolver opens. Choose a side for each conflict or edit the result.
- It never stashes for you and has no force-push button. When git refuses something, you see git's own message.

There are no buttons for staging or committing. Use the command box, for example `commit -am "Fix the lanes"`.

## Shortcuts

| Key | Action |
| --- | --- |
| Up, Down | Move through commits |
| Enter | Switch to the selected branch, or open the worktree that has it |
| N | New branch from the selection |
| W | New worktree from the selection |
| M | Merge |
| R | Rebase |
| P | Open the branch's pull request, or start a new one |
| F2 | Rename |
| U | Change upstream |
| Del | Delete a branch or tag, or remove a worktree |
| / | Filter branches and tags |
| J, K | Next and previous conflict |
| Ctrl+R | Refresh |
| Esc | Clear the filter |

## Gitea

1. In Gitea, open Settings, Applications, and create a token with read and write access to repositories.
2. In gitgui, click the repository name at the top left, then **Connect to Gitea…**.
3. Enter the server address and the token.

The token is kept in your system keyring, never in a file. Without a running keyring, gitgui asks for it each time it starts.

Pull requests and checks update when you refresh, fetch, push or return to the window. Everything from Gitea stays hidden for repositories on other servers.

## Known limits

- Linux only, one repository and one Gitea server at a time.
- The list of commands that ask first covers the common ways to lose work, not every one.
- Git can't ask for a password here. Set up an SSH agent or a credential helper first.
- An SSH remote is recognised as Gitea by its host name, so aliases from `~/.ssh/config` aren't.

## Tests

```bash
cargo test
```

## Releases

GitHub checks the format, lint and tests on every push and pull request. To publish a release, set `version` in `Cargo.toml`, run `cargo check` so `Cargo.lock` follows, commit, and push a tag with the same version:

```bash
git tag v0.2.0
```

```bash
git push origin v0.2.0
```

That builds the AppImage and publishes it as a release. To get an AppImage without a release, run the CI workflow by hand from the Actions tab. `packaging/appimage.sh` builds one on your own computer; it also needs `patchelf`, `curl` and `file`, and runs only on systems as new as yours.

## Licence

gitgui is under the [MIT licence](LICENSE). The fonts in `assets/fonts` have their own licences: Inter under the SIL Open Font License, JetBrains Mono under Apache 2.0.
