# gitgui design

**Status:** approved 2026-12-30.
**Mockup:** https://claude.ai/artifact/M9Yyj36Qqvav3QV7CjPq3q (private to the owner). It fixes layout, copy tone, colours and density.

## Intent

A simple native Git GUI. It shows every branch, draws branches and tags as a graph, makes creating and managing branches easy, and runs git commands. For a Gitea repository it also shows pull requests and CI results.

**Goals**
- See all local and remote branches, with the current one highlighted.
- Create, switch, rename, delete, merge, rebase, publish and set the upstream of branches; delete them on the remote.
- Create and delete tags. Fetch, pull and push.
- Type any git command and see its output.
- Resolve merge and rebase conflicts inside the app.
- See open Gitea pull requests and CI results; create a pull request.

**Non-goals for this version**
- Buttons for staging or committing, and diff viewing. Commits go through the command box.
- Several repositories open at once, several Gitea servers, reviewing or merging pull requests.
- macOS and Windows builds, and Linux packages other than an AppImage.

**It has failed if** it loses someone's work without asking, freezes on a git prompt, or behaves differently from the user's own `git`.

## Constraints

- Linux, Rust, GPUI through `gpui-kit`. Built and run with `cargo`.
- Every git read and write runs the installed `git` program, so credentials, hooks and config behave as in a terminal.

## Approaches considered

| Decision | Chosen | Rejected, and why |
|---|---|---|
| App form | Native GPUI | Local web app: least to build, no native window. Electron: large downloads. Tauri: web UI plus Rust. Terminal UI: graph limited to text. |
| UI library | `gpui-kit` | Plain GPUI: fewer dependencies, but inputs, dialogs and menus would be hand-built. |
| Git engine | Installed `git` | Git library for reads: faster on huge repositories, but two code paths that can disagree. Library only: sign-in, hooks and rebase need extra work. |
| Conflicts | Pick per block, plus editing | Per block only: rewrites need another editor. Per file only: discards a side. |
| Gitea token | System keyring | Browser sign-in: needs an app registered on the server. Environment variable: set up outside the app. |

## Behaviour

### Main window
Header: repository switcher (recent repositories, open folder), current branch, Refresh, Fetch, Pull, Push with the count to push. Left: filterable local branches, remote branches grouped by remote, and tags. Centre: graph table (graph, description with ref labels, author, CI, commit, age) above the command box. Right: selected commit, selected branch and its actions, its pull request. Status bar: uncommitted files, last fetch, Gitea state, commit count.

One repository is open at a time. Recent repositories are remembered.

### Graph
All branches and tags, newest first, loaded 1,000 commits at a time while scrolling. Lines are continuous smooth curves and never pass over another commit's dot. Selecting a commit offers "Branch here" and "Tag here".

### Refresh
After every command, when the window regains focus, and on Refresh. No constant file watching or polling.

### Branches and tags
- If git refuses a switch, merge or rebase, show git's own message. Never stash automatically.
- Deleting a branch with commits that exist nowhere else, a remote branch, or a tag always asks first.
- There is no force-push button.
- Tags can be plain or annotated. Pushing a tag and deleting it on the remote are separate, explicit actions.

### Command box
Runs git commands only: no pipes, redirects or shell. Known destructive commands ask first; the list cannot catch every case. Commands that need an editor or typed password fail with a clear message instead of freezing. SSH agents and credential helpers keep working.

### Conflict resolver
Opens when a merge or rebase stops on conflicts. Each block shows both sides with branch names beside "Ours" and "Theirs", because git swaps them during a rebase. Choose ours, theirs or both, or edit the result; then mark the file resolved, and continue or abort. Binary files and delete-versus-edit conflicts only offer keeping one side.

### Gitea
- One server: address plus access token with read and write access to repositories.
- Open pull requests appear beside their branch, with their checks and an "Open in Gitea" button. A new one takes target, title and description; an unpublished branch is published first, and the button says so.
- Commits show passed, failed or running. Commits not on the server show nothing.
- Updates on Refresh, after fetch or push, and on window focus.
- With no connection, or a repository on another server, the Gitea parts are hidden and everything else works.
- If the server is unreachable or the token is refused, the status bar says so and git features keep working.
- With no keyring running, the token is asked for each session and never written to a file.

### Appearance
Comfortable: 34 px graph rows, 32 px side rows and 12 to 14 px text (changed from the dense mockup after trying it). Below 1,200 px the side panels are slimmer and the author and commit columns are hidden. Follows the system's light or dark theme.

## Left to the builder
Module layout, light theme colours, and the dialogs not in the mockup (rename, rebase, upstream), which follow the drawn ones.

## Checked before planning
- `gpui-kit` 1.2.0 compiles on Linux, opens a window under Xvfb, and draws the curve the graph needs.
- In Gitea's current source, pull requests need the `repository` token scope, and that scope includes reading commit statuses. Your server's version is still unknown.
