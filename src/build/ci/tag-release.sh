#!/usr/bin/env bash
# [RELEASE-DISPATCH] The manual start of release.yml: tags the commit the run started on, then starts the release on that
# tag. Pushing a tag starts the same release, so this serves a machine that may push branches only:
#   gh api -X POST repos/OWNER/REPO/actions/workflows/release.yml/dispatches -f ref=main -f 'inputs[tag]=v1.2.3'
# A tag that exists is refused first. Then the commit must be on main with green CI, and release.yml's own gates follow.
# A release that fails after its tag is there: start release.yml with that tag as its ref instead of main.
set -euo pipefail
repo=$GITHUB_REPOSITORY commit=$GITHUB_SHA tag=${TAG-}
refuse() { echo "::error::$1"; exit 1; }

tags=$(gh api "repos/$repo/git/matching-refs/tags/$tag" -q '.[].ref')
if grep -qxF "refs/tags/$tag" <<< "$tags"; then refuse "$tag exists already"; fi
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || refuse "'$tag' is not a version such as v1.2.3"
[ "$GITHUB_REF" = refs/heads/main ] || refuse "Start this on main, not on $GITHUB_REF"
place=$(gh api "repos/$repo/compare/$commit...main" -q .status)
[ "$place" = identical ] || [ "$place" = ahead ] || refuse "$commit is not on main ($place)"

green() {
  local runs
  runs=$(gh api "repos/$repo/actions/workflows/ci.yml/runs?head_sha=$1&status=completed" -q '.workflow_runs[].conclusion')
  grep -qx success <<< "$runs"
}
# CI runs on a pull request's last commit; the squash merge that puts it on main has another id.
head=$(gh api "repos/$repo/commits/$commit/pulls" \
  -q ".[] | select(.merged_at != null and .merge_commit_sha == \"$commit\" and .base.ref == \"main\") | .head.sha")
green "$commit" || { [ -n "$head" ] && green "${head%%$'\n'*}"; } || refuse "CI hasn't passed on $commit or the pull request it merged"

gh api -X POST "repos/$repo/git/refs" -f "ref=refs/tags/$tag" -f "sha=$commit" > /dev/null
# A tag made with a workflow's token starts no workflow by itself.
gh api -X POST "repos/$repo/actions/workflows/release.yml/dispatches" -f "ref=$tag" -f "inputs[tag]=$tag"
echo "$tag is $commit, and its release has started"
