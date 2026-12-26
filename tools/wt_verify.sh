#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="/home/ron/src/linum/hyper-tower-server"
TARGET_BRANCH="feat/maat-sovereign-toolchain"
PATCH_FILE="${1:-}"
WORKTREE_DIR="${WORKTREE_DIR:-/tmp/maat-wt-verify}"
TEMP_BRANCH="verify/maat-$(date +%Y%m%d-%H%M%S)"

if [[ -z "$PATCH_FILE" || ! -f "$PATCH_FILE" ]]; then
  echo "Usage: $0 /path/to/agent.patch" >&2
  exit 2
fi

cd "$REPO_ROOT"

if ! git show-ref --verify --quiet "refs/heads/${TARGET_BRANCH}"; then
  echo "Target branch ${TARGET_BRANCH} not found." >&2
  exit 1
fi

cleanup() {
  git -C "$REPO_ROOT" worktree remove --force "$WORKTREE_DIR" >/dev/null 2>&1 || true
  git -C "$REPO_ROOT" branch -D "$TEMP_BRANCH" >/dev/null 2>&1 || true
}
trap cleanup EXIT

git worktree add -b "$TEMP_BRANCH" "$WORKTREE_DIR" "$TARGET_BRANCH"
git -C "$WORKTREE_DIR" apply --check "$PATCH_FILE"
git -C "$WORKTREE_DIR" apply --index "$PATCH_FILE"

(
  cd "$WORKTREE_DIR"
  pytest -q
)

git checkout "$TARGET_BRANCH"
git merge --ff-only "$TEMP_BRANCH"
echo "Fast-forwarded ${TARGET_BRANCH} cleanly via ${TEMP_BRANCH}."
