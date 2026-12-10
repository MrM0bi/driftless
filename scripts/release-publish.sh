#!/usr/bin/env sh
# Create the GitHub release for tag $1 and upload every file in dist/.
# Needs GITHUB_TOKEN (contents: write) and GITHUB_REPO (owner/name); curl and jq.
set -eu
tag="${1:?usage: release-publish.sh TAG}"
: "${GITHUB_TOKEN:?set GITHUB_TOKEN}" "${GITHUB_REPO:?set GITHUB_REPO}"
api="https://api.github.com/repos/$GITHUB_REPO"
auth="Authorization: Bearer $GITHUB_TOKEN"

id=$(curl -fsS -H "$auth" "$api/releases/tags/$tag" 2>/dev/null | jq -r '.id // empty' || true)
if [ -z "$id" ]; then
  body=$(jq -n --arg t "$tag" '{tag_name: $t, name: $t, generate_release_notes: true}')
  id=$(curl -fsS -X POST -H "$auth" -H "Content-Type: application/json" -d "$body" "$api/releases" | jq -r .id)
fi
for f in dist/*; do
  name=$(basename "$f")
  echo "uploading $name"
  curl -fsS -X POST -H "$auth" -H "Content-Type: application/octet-stream" --data-binary "@$f" \
    "https://uploads.github.com/repos/$GITHUB_REPO/releases/$id/assets?name=$name" >/dev/null
done
echo "release $tag: https://github.com/$GITHUB_REPO/releases/tag/$tag"
