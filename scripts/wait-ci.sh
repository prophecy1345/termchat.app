#!/bin/sh
# wait-ci.sh [commit] [workflow]: waits for the CI run of a pushed commit.
# Defaults: HEAD, CI. Run it after the push, never beside it.
#
# Exit 0: passed. 1: a job failed, told at once, the rest may still run.
# 2: no answer: no run for this commit, GitHub not reachable, or an hour.
set -eu
sha=$(git rev-parse --verify "${1:-HEAD}^{commit}") || exit 2
workflow=${2:-CI}

# A run shows up some seconds after the push. By commit, so that an older
# run is never taken for this one.
run=
for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
    run=$(gh run list -w "$workflow" -c "$sha" -L 1 --json databaseId -q '.[0].databaseId // empty') || run=
    [ -n "$run" ] && break
    sleep 10
done
[ -n "$run" ] || { echo "no $workflow run for $sha: is it pushed?" >&2; exit 2; }
echo "$workflow run $run for $sha"

now=
errors=0
end=$(($(date +%s) + 3600))
while [ "$(date +%s)" -lt "$end" ]; do
    # First line: the run's status and conclusion. Then its failed jobs.
    if now=$(gh run view "$run" --json status,conclusion,jobs -q '"\(.status) \(.conclusion)",
        (.jobs[] | select(.conclusion | IN("failure", "cancelled", "timed_out")) | "\(.conclusion): \(.name), job \(.databaseId)")'); then
        errors=0
        case $now in
            "completed success"*) echo "$now"; exit 0 ;;
            completed* | *"
"*) echo "$now"; exit 1 ;;
        esac
    else
        errors=$((errors + 1))
        [ "$errors" -lt 5 ] || { echo "GitHub did not answer 5 times in a row" >&2; exit 2; }
    fi
    sleep 30
done
echo "still running after an hour: $now" >&2
exit 2
