#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'END'
Runs the programs of a release on this system, which should be one of the oldest that they are for. On Linux it installs
the packages that the app needs, so it has to be root of a fresh container.

Usage: try-programs.sh ARCHIVE VERSION
END
}

(($# == 2)) || {
    usage >&2
    exit 2
}
archive=$1
version=$2

if [[ $(uname -s) == Darwin ]]; then
    sw_vers
elif command -v apt-get >/dev/null; then
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends libfontconfig1 libfreetype6 libxcb1 libxkbcommon0 libxkbcommon-x11-0
else
    dnf install -y -q fontconfig freetype gzip libxcb libxkbcommon libxkbcommon-x11 tar
fi

# Lustrum puts a socket there, whose path can't be as long as those of macOS's usual temporary folder.
folder=$(mktemp -d /tmp/lustrum-XXXXXX)
tar -xzf "$archive" -C "$folder"
cd "$folder"/lustrum-*

for program in lustrumd lustrum lustrum-app; do
    answer=$("./$program" --version)
    echo "$answer"
    [[ $answer == "$program $version" ]] || {
        echo "error: it should be $version" >&2
        exit 1
    }
done

export LUSTRUM_HOME=$folder/home CLAUDE_CONFIG_DIR=$folder/claude
mkdir "$LUSTRUM_HOME" "$CLAUDE_CONFIG_DIR"
report=$(./lustrum report --by model)
echo "$report"
[[ $report == *'nothing matched: no usage'* ]]
./lustrum service stop
