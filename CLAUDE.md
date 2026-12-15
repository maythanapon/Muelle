# Working rules for this checkout

This is a personal fork of Muelle, maintained by one person.

## Remotes

- `origin`: the original upstream repo, `crafter-station/Muelle`. Pull from it, but never push to it.
- `fork`: my fork, `maythanapon/Muelle`. All pushes go here.

`main` tracks `origin/main` for pulls and pushes to `fork` (`branch.main.pushRemote = fork`).
Always name the remote when you push: `git push fork main`.

## Branching

- Commit and push straight to `main` on `fork`. Don't open a PR and don't create a worktree or feature branch,
  unless I ask for one.

## Staying current with upstream

- Before starting work, and again before pushing, run `git fetch origin` and bring upstream in:
  `git pull origin main` (a merge). `main` already contains merges and has been pushed, so don't rebase it.
- Resolve any conflicts in favour of keeping our custom changes. Ask me if it isn't clear which side to keep.
- If the fetch fails (for example, no network), say so and carry on with the local `main`.

## Custom build naming

- Every build we produce carries the suffix `_ultimate`, so it is never mistaken for an official
  upstream release. Example: `Muelle_ultimate_<version>_x64-setup.exe`.
- Add the suffix to the build output and artifact names only. Leave `productName`, `identifier`
  and the crate names unchanged unless I ask, so that merges from upstream stay simple.
