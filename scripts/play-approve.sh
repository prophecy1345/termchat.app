#!/bin/sh
# play-approve.sh <tag> <draft|completed>...: asks the owner in termchat.app
# about each waiting Google Play upload and gives GitHub the answer (ADR-105,
# amendment 1). Needs gh signed in as the owner, and a running daemon.
# "draft completed" asks about the second as soon as the first is uploaded.
# TERMCHAT_TO: the contact to ask. TERMCHAT_HOME: the identity that asks.
# TERMCHAT_REPORT: what was checked before the release, for the question.
# Exits 0 when all is uploaded, 1 on no or a failed upload; without an
# answer in 12 hours the upload keeps waiting.
set -eu
tag=$1
shift
[ $# -gt 0 ] || { echo "which upload: draft or completed" >&2; exit 2; }
: "${TERMCHAT_TO:?the contact to ask}"
repo=prophecy1345/termchat.app
version=${tag#v}
echo "$version" | grep -Eqx '[0-9]+\.[0-9]{1,4}\.[0-9]{1,2}' || { echo "not a version: $tag" >&2; exit 2; }
code=$(echo "$version" | awk -F. '{ print $1 * 1000000 + $2 * 100 + $3 }')

# The run says what it will do in its name (run-name in play.yml).
# All of them now, while somebody is here to see what is missing.
runs=
for status; do
    run=$(gh run list -R $repo --workflow play.yml --branch "$tag" --status waiting \
        --json databaseId,displayTitle |
        jq -r --arg name "$tag $status" '.[] | select(.displayTitle == $name) | .databaseId')
    case $run in '' | *[!0-9]*) echo "not exactly one waiting upload \"$tag $status\": ${run:-none}" >&2; exit 2 ;; esac
    runs="$runs $run"
done

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
aab=termchat-$tag-android.aab
gh release download "$tag" -R $repo -D "$tmp" -p "$aab" -p SHA256SUMS
(cd "$tmp" && sha256sum -c --ignore-missing --strict SHA256SUMS) >&2
gh attestation verify "$tmp/$aab" -R $repo --source-ref "refs/tags/$tag" \
    --signer-workflow $repo/.github/workflows/release.yml >&2
notes=$(gh api -H 'Accept: application/vnd.github.raw' \
    "repos/$repo/contents/fastlane/metadata/android/en-US/changelogs/$code.txt?ref=refs/tags/$tag")

env=$(gh api "repos/$repo/environments/google-play" -q .id)

for run in $runs; do
    status=$1
    shift
    answer=0
    termchat ask --timeout 720m -- "$TERMCHAT_TO" "Google Play: termchat.app $version ($code), $status in production?
Hash and attestation checked.${TERMCHAT_REPORT:+
$TERMCHAT_REPORT}

$notes" || answer=$?
    case $answer in
    0) state=approved ;;
    1) state=rejected ;;
    *) echo "no answer ($answer), the upload keeps waiting" >&2; exit "$answer" ;;
    esac

    jq -n --argjson env "$env" --arg state $state \
        '{ environment_ids: [$env], state: $state, comment: "Answered in termchat.app" }' |
        gh api -X POST "repos/$repo/actions/runs/$run/pending_deployments" --input - >/dev/null || {
        termchat send "$TERMCHAT_TO" "Google Play $version: GitHub did not take your answer. The upload still waits."
        exit 6
    }
    [ $state = approved ] || { echo "rejected" >&2; exit 1; }

    gh run watch "$run" -R $repo --interval 15 >/dev/null || true
    result=$(gh run view "$run" -R $repo --json conclusion -q .conclusion) || result=
    termchat send "$TERMCHAT_TO" "Google Play $version ($status): ${result:-not known yet}
https://github.com/$repo/actions/runs/$run"
    [ "$result" = success ] || exit 1
done
