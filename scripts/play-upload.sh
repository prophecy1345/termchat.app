#!/bin/sh
# play-upload.sh <tag> <file.aab> <draft|completed>: a release for Google
# Play's production track (ADR-105). Run by .github/workflows/play.yml.
# PLAY_TOKEN: an access token with the androidpublisher scope.
#
# Google applies an edit whole at its commit, or not at all: a failure
# before that changes nothing.
set -eu
tag=$1 aab=$2 status=$3
case $status in draft | completed) ;; *) echo "status: draft or completed" >&2; exit 1 ;; esac

version=${tag#v}
echo "$version" | grep -Eqx '[0-9]+\.[0-9]{1,4}\.[0-9]{1,2}' || { echo "not a version: $tag" >&2; exit 1; }
# As android/app/build.gradle.kts has it.
code=$(echo "$version" | awk -F. '{ print $1 * 1000000 + $2 * 100 + $3 }')
notes=$(dirname "$0")/../fastlane/metadata/android/en-US/changelogs/$code.txt
[ -s "$notes" ] || { echo "no release notes: $notes" >&2; exit 1; }
# Google's limit.
jq -en --rawfile text "$notes" '$text | rtrimstr("\n") | length <= 500' >/dev/null ||
    { echo "release notes are over 500 characters" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# In a file: arguments are seen by every process.
(umask 077 && printf 'Authorization: Bearer %s\n' "$PLAY_TOKEN" >"$tmp/auth")
host=${PLAY_HOST:-https://androidpublisher.googleapis.com}
app=androidpublisher/v3/applications/app.termchat/edits
call() {
    method=$1 path=$2
    shift 2
    curl -sS --fail-with-body --max-time 600 -X "$method" -H "@$tmp/auth" "$@" "$host/$path" >"$tmp/out" ||
        { cat "$tmp/out" >&2; exit 1; }
}

call POST "$app" -H 'Content-Type: application/json' -d '{}'
edit=$(jq -er .id "$tmp/out")

# There already after a draft: the same number cannot be uploaded twice.
call GET "$app/$edit/bundles"
bundle=$(jq -c --argjson code "$code" '.bundles // [] | .[] | select(.versionCode == $code)' "$tmp/out")
if [ -z "$bundle" ]; then
    call POST "upload/$app/$edit/bundles?uploadType=media" \
        -H 'Content-Type: application/octet-stream' --data-binary "@$aab"
    bundle=$(cat "$tmp/out")
fi
echo "$bundle" | jq -e --argjson code "$code" --arg sum "$(sha256sum "$aab" | cut -d' ' -f1)" \
    '.versionCode == $code and .sha256 == $sum' >/dev/null ||
    { echo "Google Play has another file as $code: $bundle" >&2; exit 1; }

jq -n --arg name "$version" --arg code "$code" --arg status "$status" --rawfile text "$notes" '{
    track: "production",
    releases: [{
        name: $name, versionCodes: [$code], status: $status,
        releaseNotes: [{ language: "en-US", text: ($text | rtrimstr("\n")) }]
    }]
}' >"$tmp/track"
call PUT "$app/$edit/tracks/production" -H 'Content-Type: application/json' -d "@$tmp/track"
call POST "$app/$edit:validate" -d ''
call POST "$app/$edit:commit" -d ''
echo "termchat.app $version ($code): $status in production"
