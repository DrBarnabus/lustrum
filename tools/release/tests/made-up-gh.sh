#!/usr/bin/env bash
# Answers as `gh` does, for releases that are folders in MADE_UP_GITHUB. The name of a folder is also the ID.
set -euo pipefail

list() {
    local release state
    for release in "$MADE_UP_GITHUB"/releases/*/; do
        [[ -d $release ]] || continue
        release=${release%/}
        [[ -e $release/published ]] && state=published || state=draft
        printf '%s\t%s\t%s\n' "$(<"$release/tag")" "$state" "${release##*/}"
    done
}

# Whether something that is to happen a number of times has to happen now.
is_due() {
    local left
    [[ -e $MADE_UP_GITHUB/$1 ]] || return 1
    left=$(<"$MADE_UP_GITHUB/$1")
    ((left > 0)) || return 1
    echo "$((left - 1))" >"$MADE_UP_GITHUB/$1"
}

fail() {
    echo 'gh: HTTP 502' >&2
    exit 1
}

case "$*" in
    'api --paginate repos/made-up/lustrum/releases?per_page=100 --jq '*)
        # What it got before the fault is printed too.
        if is_due list-fails; then
            printf 'v0.0.9\tpublished\t9\n'
            fail
        fi
        is_due list-is-late || list
        exit
        ;;
    'api --method DELETE repos/made-up/lustrum/releases/'*)
        ! is_due deletion-fails || fail
        rm -r "$MADE_UP_GITHUB/releases/${4##*/}"
        ! is_due answer-is-lost || fail
        exit
        ;;
esac

[[ $1 == release ]]
release=$MADE_UP_GITHUB/releases/$3

if [[ $2 == create ]]; then
    mkdir -p "$release/files"
    touch "$release/published"
    echo "$3" >"$release/tag"
    shift 3
    while (($# > 0)); do
        case $1 in
            --draft) rm "$release/published" ;;
            --verify-tag) touch "$release/tag-was-verified" ;;
            --prerelease) touch "$release/prerelease" ;;
            --title)
                echo "$2" >"$release/title"
                shift
                ;;
            --notes-file)
                cp "$2" "$release/notes"
                shift
                ;;
            *) cp "$1" "$release/files/" ;;
        esac
        shift
    done
    exit
fi

[[ -d $release ]] || {
    echo 'release not found' >&2
    exit 1
}
case $2 in
    download)
        cp -r "$release/files" "$5"
        [[ -z ${MADE_UP_DAMAGE:-} ]] || echo damaged >"$5/SHA256SUMS"
        ;;
esac
