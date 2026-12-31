#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'END'
Makes the draft of a release on GitHub, or deletes it again. Nothing here publishes one or makes a tag.

Usage: draft.sh check-unused NAME
       draft.sh make NAME VERSION FILES NOTES
       draft.sh delete NAME

NAME is the tag of the release, or starts with trial- for one that is only tried out. FILES is the folder with the files
of the release, and NOTES the one with a file of notes for each version.

It needs GH_TOKEN and GH_REPO.
END
}

scratch=''
trap '[[ -z $scratch ]] || rm -rf "$scratch"' EXIT

fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

# Prints none, or draft or published and the ID. `gh release view` also finds nothing if it can't ask for drafts.
state_of() {
    local answer name state id found=none tries=3
    until answer=$(gh api --paginate "repos/$GH_REPO/releases?per_page=100" \
        --jq '.[] | [.tag_name, if .draft then "draft" else "published" end, .id] | @tsv'); do
        ((--tries > 0)) || fail "GitHub can't be asked about its releases, for the reason above."
        sleep 2
    done
    while IFS=$'\t' read -r name state id; do
        [[ $name == "$1" ]] || continue
        [[ $found == none ]] || fail "there is more than one release $1, so somebody has to look at them."
        found="$state $id"
    done <<<"$answer"
    echo "$found"
}

# GitHub can take a moment to show what was just changed.
wait_until() {
    local state tries=10
    while true; do
        state=$(state_of "$1")
        [[ ${state% *} != "$2" ]] || return 0
        ((--tries > 0)) || fail "the release $1 should be $2, and is ${state% *}."
        sleep 2
    done
}

check_unused() {
    local state
    state=$(state_of "$1")
    [[ $state == none ]] ||
        fail "there is a release $1 already, which is ${state% *}. If it is a draft that nobody needs, delete it first."
}

has_text() { grep -q '[^[:space:]]' "$1" 2>/dev/null; }

make() {
    local name=$1 version=$2 files=$3 notes=$4/${2%%[-+]*}.md
    local -a options
    scratch=$(mktemp -d)
    if [[ $name == trial-* ]]; then
        # Even if somebody publishes it by mistake, nobody gets it as the latest release.
        options=(--title "Trial of $version, which isn't a release" --prerelease)
        if ! has_text "$notes"; then
            echo "::warning::$notes is missing or empty. A tag on this commit would fail, and can't be moved."
            notes=$scratch/notes.md
            echo 'There are no notes for this version yet.' >"$notes"
        fi
    else
        options=(--title "Lustrum $version" --verify-tag)
        has_text "$notes" || fail "$notes is missing or empty, and has to say what is new."
    fi
    gh release create "$name" --draft "${options[@]}" --notes-file "$notes" "$files"/*
    wait_until "$name" draft
    gh release download "$name" --dir "$scratch/downloaded"
    diff -r "$files" "$scratch/downloaded" || fail "the draft $name doesn't have the files that it was made from."
    echo "The draft $name has all files, as they were made."
}

delete() {
    local state tries=5
    state=$(state_of "$1")
    # It can have been made a moment ago.
    while [[ $state == none ]] && ((--tries > 0)); do
        sleep 2
        state=$(state_of "$1")
    done
    tries=3
    while [[ $state == draft* ]]; do
        if gh api --method DELETE "repos/$GH_REPO/releases/${state#* }"; then
            wait_until "$1" none
            echo "The draft $1 is deleted."
            return
        fi
        ((--tries > 0)) || fail "the draft $1 can't be deleted, for the reason above."
        sleep 2
        # Only the answer can have been lost.
        state=$(state_of "$1")
    done
    [[ $state == none ]] || fail "the release $1 is published, so it stays."
    echo "There is no draft $1."
}

case ${1:-}:$# in
    check-unused:2) check_unused "$2" ;;
    make:5) make "${@:2}" ;;
    delete:2) delete "$2" ;;
    *)
        usage >&2
        exit 2
        ;;
esac
