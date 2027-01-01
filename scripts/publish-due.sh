#!/bin/sh
# Publishes the draft releases whose date has come (.github/workflows/publish.yml). Needs gh, signed in.
#   scripts/publish-due.sh --check <releases.json> <yyyy-mm-dd>   only prints what would be done
set -eu

# Installers and the Update button take these from the newest release, so one without them is not published.
due='.[] | select(.draft) | .tag_name as $tag
  | ((.body // "") | capture("<!-- publish: (?<d>[0-9]{4}-[0-9]{2}-[0-9]{2}) -->") | .d) as $date
  | select($date <= $today)
  | (["Knit-\($tag | ltrimstr("v")).apk", "knit-x86_64-linux.tar.gz", "knit-x86_64-linux.tar.gz.sha256",
      "knit-x86_64-windows.zip", "knit-x86_64-windows.zip.sha256"] - [.assets[].name]) as $missing
  | "\(.id) \($tag) \(if $missing == [] then "ok" else "missing:" + ($missing | join(",")) end)"'

if [ "${1:-}" = --check ]; then
    jq -r --arg today "$3" "$due" "$2"
    exit
fi
list=$(mktemp)
trap 'rm -f "$list"' EXIT
gh api "repos/$GH_REPO/releases?per_page=100" >"$list"
status=0
jq -r --arg today "$(TZ=Asia/Kolkata date +%F)" "$due" "$list" >"$list.due"
while read -r id tag state; do
    if [ "$state" = ok ]; then
        gh api -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false -f make_latest=true --jq '"published " + .html_url'
    else
        echo "::error::$tag was not published, $state"
        status=1
    fi
done <"$list.due"
rm -f "$list.due"
exit "$status"
