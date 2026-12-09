Ship staged changes through a feature branch, PR, CI, and merge — the merge triggers the automated release.

## Why this flow

Changes reach `main` through a PR with green CI (GitHub Actions: fmt, clippy, tests on Linux and
Windows). The squash-merge commit message is the PR title, so keep its conventional prefix.
There is no release automation yet.

## Prerequisites

1. Staged changes exist — check `git diff --cached --quiet`. If no staged changes, abort with message: "No staged changes. Run `git add` first."
2. Check for unstaged changes — run `git status --short` and check if any files are listed with status ` M` or `??` (modified/untracked but not staged). If found, show them to the user and ask: "You have unstaged changes. Did you add all files you want to commit?" If the user says no, abort with message: "Add remaining files with `git add <file>`, then run the prompt again."
3. `gh` CLI authenticated — run `gh auth status`; if it fails, abort with: "Run `gh auth login` first."
4. Current branch — run `git branch --show-current`. If it is `main`, create a feature branch first: `git checkout -b <short-kebab-name>` and re-stage if needed. Otherwise use the current branch (worktree branches qualify).

## Process

### 1. Generate commit message

Read the existing prompt at `.pi/prompts/commit-message.md` to generate a conventional commit message from the staged diff.

Propose the commit message to the user, ask for confirmation or edits.

**The message title becomes the PR title** — keep the conventional prefix.
If the user wants a major version bump, add the `major:` prefix (or a
`[major]` marker); note that `feat!:` alone only bumps minor in the CI rules.

### 2. Commit and push branch

After user confirms:

```bash
git commit -m "<message>"
git push -u origin HEAD
```

### 3. Open the PR

```bash
gh pr create --title "<conventional commit message>" --body "<short summary of the change>"
```

The PR title must keep the conventional prefix (squash merge reuses it as the
commit message that the CI bump step parses).

### 4. Wait for CI

```bash
gh pr checks --watch --fail-fast
```

- All checks green → continue to step 5.
- Any check fails → fetch the failing log (`gh run view --log-failed`), show
  the user the relevant excerpt, propose a fix, commit and push again, then
  repeat step 4. Do not merge with failing checks.

### 5. Merge — only with explicit user approval

Show the PR title and the check status. Ask: "Merge `<PR title>` into main? (squash merge)".
Only after the user approves:

```bash
gh pr merge --squash --delete-branch
```

### 6. Summary

```
PR:      <url>
Merged:  squash, "<PR title>"
```
