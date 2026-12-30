#!/usr/bin/env bash
# Run from a clone of the fork, e.g. in Git Bash on Windows. Never switch the user's checkout.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
upstream=https://github.com/Koimsurai/Arke.git
base=$(git rev-parse --verify "${1:-develop}^{commit}")
releases=$(git ls-remote --refs --tags "$upstream" 'refs/tags/v[0-9]*')
tag=$(printf '%s\n' "$releases" | awk -F/ '$3 ~ /^v[0-9]+\.[0-9]+\.[0-9]+$/ {print $3}' | sort -V | tail -1)
[[ -n "$tag" ]] || { echo 'No stable release found' >&2; exit 1; }
ref="refs/arke/upstream/$tag"
git fetch --no-tags "$upstream" "refs/tags/$tag"
target=$(git rev-parse 'FETCH_HEAD^{commit}')
if git show-ref --verify --quiet "$ref"; then
    [[ "$(git rev-parse "$ref")" == "$target" ]] || { echo "Upstream tag moved: $tag" >&2; exit 1; }
else
    git update-ref "$ref" "$target" ''
fi
if git merge-base --is-ancestor "$target" "$base"; then
    echo "Already contains $tag"
    exit 0
fi
name="sync/$tag-${base:0:12}"
if git show-ref --verify --quiet "refs/heads/$name"; then
    echo "Candidate already prepared: $name"
    exit 0
fi
tmp=$(mktemp -d)
git worktree add -q --detach "$tmp" "$base"
trap 'git worktree remove --force "$tmp"' EXIT
if ! git -C "$tmp" -c user.name="Arke sync" -c user.email="sync@localhost" merge --no-ff --no-edit -m "Merge stable $tag into candidate" "$target"; then
    git -C "$tmp" diff --name-only --diff-filter=U >&2
    exit 1
fi
(
    cd "$tmp"
    cargo test --locked -p arke-core workbench
    cargo check --locked -p arke-app
)
git branch "$name" "$(git -C "$tmp" rev-parse HEAD)"
printf 'Ready for Windows memory comparison: %s\n' "$name"
