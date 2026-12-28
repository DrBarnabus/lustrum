#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

usage() {
    cat <<'END'
Builds the checkout that this script is in, and installs Lustrum for the current user, or upgrades it.

Usage: install.sh
END
}

on_windows=false
exe=''
is_upgrade=false
is_changing=false
is_installed=false
has_advice_left=false
to_do=''
staging=''
scratch=''
installed_version=''

say() { printf '%s\n' "$*"; }
complain() { printf '%s\n' "$*" >&2; }
fail() {
    complain "error: $*"
    exit 1
}

parse_options() {
    case ${1:-} in
        '') ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            complain "error: there is no option $1"
            usage >&2
            exit 2
            ;;
    esac
}

find_folders() {
    case $(uname -s) in
        MINGW* | MSYS* | CYGWIN*)
            on_windows=true
            exe=.exe
            [[ -n ${USERPROFILE:-} ]] || fail "USERPROFILE isn't set, so your home folder can't be found."
            home=$(cygpath -u "$USERPROFILE")
            unset MSYS_NO_PATHCONV MSYS2_ARG_CONV_EXCL
            ;;
        *) home=${HOME:-} ;;
    esac
    [[ $home == /* && -d $home ]] || fail "your home folder can't be found, because HOME is '$home'."
    if ! $on_windows && [[ $(id -u) == 0 && ! -O $home ]]; then
        fail "this runs as root, but $home belongs to another user. Run it without sudo."
    fi
    home=${home%/}
    programs=$home/.local/bin
    notices=$home/.local/share/doc/lustrum
    marker=$programs/lustrumd.upgrading
    lustrum=$programs/lustrum$exe
}

ignore_separate_copy() {
    separate_copy=${LUSTRUM_HOME:-}
    unset LUSTRUM_HOME
    if [[ -n $separate_copy ]]; then
        say "LUSTRUM_HOME is set, which is for a separate copy of Lustrum. This script ignores it."
    fi
}

# Anything else with these names belongs to somebody else, and is never moved or deleted.
version_of() {
    local answer pattern="^$1 ([0-9]+\.[0-9]+\.[0-9]+([-+][^[:space:]]+)?)$"
    answer=$("$2" --version </dev/null 2>/dev/null) || return 1
    [[ $answer =~ $pattern ]] || return 1
    printf '%s\n' "${BASH_REMATCH[1]}"
}

check_installed_programs() {
    local program file found
    for program in lustrumd lustrum; do
        file=$programs/$program$exe
        if [[ -e $file || -L $file ]]; then
            found=$(version_of "$program" "$file") ||
                fail "$file doesn't answer as Lustrum's own does, so it may be something else. Move it away first."
            if ! $is_upgrade || is_older "$installed_version" "$found"; then
                installed_version=$found
            fi
            is_upgrade=true
        fi
    done
}

# Everything after this only needs `new_programs` and `new_notices`, which are lists of files.
build_checkout() {
    local checkout program file
    checkout=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
    cd -- "$checkout"
    scratch=$(mktemp -d)
    check_build_tools "$checkout"
    if [[ -e .git && -n $(git status --porcelain --untracked-files=no 2>/dev/null) ]]; then
        say "This checkout has uncommitted changes, which the version to install says nothing about."
    fi
    say "Building Lustrum in $checkout. The first time takes several minutes."
    cargo build --release --locked --package lustrum-daemon --package lustrum-cli \
        --message-format json-render-diagnostics >"$scratch/build.json" || fail "the build failed, for the reason above."
    new_programs=()
    for program in lustrumd lustrum; do
        # Cargo's configuration can put them anywhere.
        file=$(LC_ALL=C sed -n "s/.*\"executable\":\"\([^\"]*[\\\\/]$program$exe\)\".*/\1/p" "$scratch/build.json")
        if $on_windows; then
            file=$(cygpath -u "${file//\\\\/\\}")
        fi
        [[ -f $file ]] || fail "the build has made no $program."
        new_programs+=("$file")
    done
    new_notices=(
        "$checkout/LICENSE-APACHE"
        "$checkout/LICENSE-MIT"
        "$checkout/crates/lustrum-prices/prices/LICENSE-LITELLM"
    )
}

check_build_tools() {
    local needed found compiler
    PATH=$PATH:$home/.cargo/bin
    command -v cargo >/dev/null && command -v rustc >/dev/null ||
        fail "Rust isn't installed. Get it from https://rustup.rs, open a new terminal and run this again."
    needed=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
    found=$(RUSTUP_AUTO_INSTALL=0 rustc --version 2>/dev/null) || found='none that works'
    [[ $found == "rustc $needed "* ]] ||
        fail "Rust $needed is needed, but found $found. Run 'rustup toolchain install' in $1, and then this again."

    if $on_windows; then
        # Programs of the other one need libraries that are missing when Windows starts them.
        [[ $(rustc -vV) == *-pc-windows-msvc* ]] ||
            fail "the Rust that was found isn't the one for MSVC. Get that one from https://rustup.rs."
        compiler="Install 'Desktop development with C++' with the Visual Studio Installer"
    elif [[ $(uname -s) == Darwin ]]; then
        compiler="Run 'xcode-select --install'"
        xcode-select -p >/dev/null 2>&1 || fail "the command line tools of Xcode are missing. $compiler."
    else
        compiler="Install one, such as the package build-essential on Debian and Ubuntu"
        [[ -n ${CXX:-} ]] || command -v c++ >/dev/null || fail "a C++ compiler is missing. $compiler."
    fi
    printf 'fn main() {}\n' | rustc --crate-name probe -o "$scratch/probe$exe" - ||
        fail "the tools for C and C++, which Rust needs too, are missing or don't work. $compiler."
}

# A release comes after all of its previews, which are numbered.
order_of() {
    local pattern='^([0-9.]+)-preview\.([0-9]+)([+]|$)'
    if [[ $1 =~ $pattern ]]; then
        say "${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
    else
        say "${1%%[-+]*}.999999999"
    fi
}

is_older() {
    local part IFS=.
    local -a left right
    left=($(order_of "$1"))
    right=($(order_of "$2"))
    for part in 0 1 2 3; do
        if ((10#${left[part]} != 10#${right[part]})); then
            ((10#${left[part]} < 10#${right[part]}))
            return
        fi
    done
    return 1
}

# In the same file system as the programs, so that replacing them can't run out of space.
stage_programs() {
    local program
    mkdir -p "$programs"
    staging=$(mktemp -d "$programs/.lustrum-XXXXXX")
    mkdir "$staging/new" "$staging/old"
    cp "${new_programs[@]}" "$staging/new/"
    for program in lustrumd lustrum; do
        version=$(version_of "$program" "$staging/new/$program$exe") ||
            fail "the new $program doesn't run on this computer."
    done
    # Again, because a build takes long enough for somebody to have put something else there.
    check_installed_programs
    if $is_upgrade && is_older "$version" "$installed_version"; then
        complain "error: Lustrum $installed_version is installed, and this is the older $version."
        fail "It may not be able to use the database any more, so get a newer checkout, and run this again."
    fi
}

# On Windows, a virus scanner or a client can hold a program for a moment.
move() {
    local tries=20
    until mv -f "$1" "$2" 2>/dev/null; do
        ((--tries > 0)) || return 1
        sleep 0.5
    done
}

replace_programs() {
    local program
    is_changing=true
    touch "$marker"
    "$staging/new/lustrum$exe" service stop || fail "the service that runs now can't be stopped."
    touch "$marker"
    for program in lustrumd lustrum; do
        if [[ -e $programs/$program$exe ]]; then
            move "$programs/$program$exe" "$staging/old/$program$exe" ||
                fail "$programs/$program$exe can't be replaced. Close whatever uses it, and run this again."
        fi
        move "$staging/new/$program$exe" "$programs/$program$exe" ||
            fail "$programs/$program$exe can't be written."
    done
    mkdir -p "$notices"
    cp "${new_notices[@]}" "$notices/"
    to_do="\"$lustrum\" service restart"
    $is_upgrade || to_do="\"$lustrum\" service enable && $to_do"
    rm -f "$marker"
    # In one command, because a signal can come between two.
    is_installed=true is_changing=false
    say "Installed lustrum and lustrumd $version in $programs."
    discard_staging
    discard_older_staging
}

put_back() {
    local program is_whole=true
    for program in lustrumd lustrum; do
        if [[ ! -e $staging/new/$program$exe ]]; then
            move "$programs/$program$exe" "$staging/new/$program$exe" || is_whole=false
        fi
        if [[ -e $staging/old/$program$exe ]]; then
            move "$staging/old/$program$exe" "$programs/$program$exe" || is_whole=false
        fi
    done
    is_changing=false
    rm -f "$marker"
    if ! $is_whole; then
        complain "The programs couldn't be put back. The old ones are in $staging/old. Run this script again."
        staging=''
    elif $is_upgrade; then
        complain "Nothing was changed. What was installed before is still there."
        "$lustrum" service start >&2 || complain "It doesn't run now."
    else
        rm -f "$notices/LICENSE-APACHE" "$notices/LICENSE-MIT" "$notices/LICENSE-LITELLM"
        rmdir "$notices" 2>/dev/null
        complain "Nothing was installed."
    fi
}

discard_staging() {
    local tries=10
    [[ -n $staging ]] || return 0
    until rm -rf "$staging" 2>/dev/null; do
        if ((--tries == 0)); then
            say "The old programs are still in use, so they stay in $staging until the next upgrade."
            break
        fi
        sleep 0.5
    done
    staging=''
}

# They can hold the only copy of a program, so this must wait until the new ones are in place.
discard_older_staging() {
    local old
    for old in "$programs"/.lustrum-??????; do
        if [[ -d $old && -n $(find "$old" -maxdepth 0 -mmin +10) ]]; then
            rm -rf "$old" 2>/dev/null || true
        fi
    done
}

start_service() {
    local try login_start_works=true
    if ! $is_upgrade; then
        "$lustrum" service enable || login_start_works=false
    fi
    to_do="\"$lustrum\" service restart"
    # An update of the database can take longer than one try.
    for try in 1 2 3 4 5; do
        if "$lustrum" service restart 2>/dev/null; then
            break
        fi
        sleep 1
        if ((try == 5)); then
            "$lustrum" service restart || fail "the service hasn't answered yet. If it is still updating its database," \
                "that is no problem. Wait for some minutes and try again. Otherwise, its latest log says why it stopped." \
                "It is in the folder logs beside the database."
        fi
    done
    if ! $login_start_works; then
        to_do="\"$lustrum\" service enable"
        fail "Lustrum runs, but can't be started when you log in, for the reason above."
    fi
}

is_on_path() (
    if $on_windows; then
        shopt -s nocasematch
    fi
    [[ :$original_path: == *":$programs:"* || :$original_path: == *":$programs/:"* ]]
)

shell_file() {
    local file
    case ${SHELL:-} in
        */zsh) say "${ZDOTDIR:-$home}/.zshrc" ;;
        */bash)
            if [[ $(uname -s) != Darwin ]]; then
                say "$home/.bashrc"
                return
            fi
            # Terminals on macOS start a login shell, which only reads the first of these.
            for file in "$home/.bash_profile" "$home/.bash_login" "$home/.profile"; do
                if [[ -e $file ]]; then
                    say "$file"
                    return
                fi
            done
            say "$home/.bash_profile"
            ;;
    esac
}

explain_path() {
    local folder=$programs file advice
    if is_on_path; then
        return
    fi
    file=$(shell_file)
    if $on_windows; then
        folder=$(cygpath -w "$programs")
        advice="Search the Start menu for 'environment variables', choose 'Edit environment variables for your account',"
        advice+=" add this folder to Path, and open a new terminal."
    elif [[ -n $file ]]; then
        advice="Add this line to $file, and open a new terminal: export PATH=\"\$HOME/.local/bin:\$PATH\""
    elif [[ ${SHELL:-} == */fish ]]; then
        advice="Run this once in fish: fish_add_path ~/.local/bin"
    else
        advice="Add this folder to it in the way of your shell."
    fi
    say "$folder isn't on your PATH. $advice"
    if $on_windows && ! $is_upgrade && command -v pacman >/dev/null; then
        say "A shell of MSYS2 only has the PATH of Windows if MSYS2_PATH_TYPE is set to inherit."
    fi
}

finish() {
    if $is_upgrade; then
        say "Lustrum is upgraded to $version. Whether it starts when you log in, and its folders, are as they were."
    else
        say "Lustrum $version is installed. Run this script again to upgrade it, and uninstall.sh to remove it."
    fi
    if [[ -n $separate_copy ]]; then
        say "In this shell, lustrum uses the separate copy in $separate_copy, until you unset LUSTRUM_HOME."
    fi
}

# A line for each source: its name, state and folder, between tabs, from what `lustrum status` prints into a pipe.
sources_in() {
    local line rest is_in_table=false header=$'name\tstate\tfollowed by\tprogress\tpath'
    while IFS= read -r line; do
        if [[ $line == "$header" ]]; then
            is_in_table=true
        elif [[ $line != *$'\t'* ]]; then
            is_in_table=false
        elif $is_in_table; then
            rest=${line#*$'\t'}
            printf '%s\t%s\t%s\n' "${line%%$'\t'*}" "${rest%%$'\t'*}" "${line##*$'\t'}"
        fi
    done <<<"$1"
}

# As it has to be typed in a command.
quoted() {
    local quote="'" escaped="'\\''"
    if [[ $1 =~ ^[A-Za-z0-9_.-]+$ ]]; then
        say "$1"
    else
        say "'${1//$quote/$escaped}'"
    fi
}

install_skill() {
    # A shell of Windows would otherwise take a name that looks like a path for one.
    MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' "$lustrum" skill install "--source=$1" ||
        say "The agent skill for source $1 wasn't installed or updated, for the reason above." \
            "To try again, run: \"$lustrum\" skill install --source=$(quoted "$1")"
}

asks_for() {
    local answer=''
    read -r -p "$1 [y/N] " answer || return 1
    [[ $answer == [yY]* ]]
}

# Sets `sources`. One that is still starting is given a while, because a share can take that long to answer.
find_sources() {
    local status deadline=$((SECONDS + 30)) is_waiting=false
    while true; do
        status=$("$lustrum" status) || return 1
        sources=$(sources_in "$status")
        if [[ $sources != *$'\tstarting\t'* ]] || ((SECONDS >= deadline)); then
            return
        fi
        $is_waiting || say "Waiting up to 30 seconds for the sources to answer."
        is_waiting=true
        sleep 1
    done
}

# The installation is complete by now, so nothing here may make it fail.
set_up_skill() {
    local command="\"$lustrum\" skill install" sources source name state path folder
    local how="To install the agent skill, which tells agents when to use Lustrum, run: $command"
    local has_skill=false is_declined=false is_unreachable=false
    if ! $is_upgrade && ! [[ -t 0 && -t 1 && -t 2 ]]; then
        say "$how"
        return
    fi
    if ! find_sources; then
        say "The agent skill wasn't set up, because the sources can't be listed. To install it, run: $command"
        return
    fi
    if [[ -z $sources ]]; then
        say "$how"
        return
    fi
    $is_upgrade || say "The agent skill tells agents when to use Lustrum."
    while IFS= read -r source <&3; do
        name=${source%%$'\t'*}
        path=${source##*$'\t'}
        state=${source#*$'\t'}
        state=${state%%$'\t'*}
        # Looking into a folder that is out of reach can take for ever, so only the service does that.
        if [[ $state != online ]]; then
            is_unreachable=true
            say "The folder of source $name can't be reached: $path." \
                "To install or update the agent skill there later, run: $command --source=$(quoted "$name")"
        elif $is_upgrade; then
            # An upgrade only brings up to date what is there.
            folder=$path
            if $on_windows; then
                folder=$(cygpath -u "$path")
            fi
            if [[ -e $folder/skills/lustrum/SKILL.md ]]; then
                has_skill=true
                install_skill "$name"
            fi
        elif asks_for "Install the agent skill for source $name, in $path?"; then
            install_skill "$name"
        else
            is_declined=true
        fi
    done 3<<<"$sources"
    if $is_declined || { $is_upgrade && ! $has_skill && ! $is_unreachable; }; then
        say "$how"
    fi
}

clean_up() {
    local status=$?
    # Not ignored, because whatever is started here would then ignore them too.
    trap : INT TERM HUP PIPE
    trap - EXIT
    set +e
    if $is_changing; then
        put_back
    elif ((status != 0)) && ! $is_installed; then
        complain "Nothing was changed."
    elif ((status != 0)) && $is_installed && [[ -n $to_do ]]; then
        complain "Lustrum $version is installed, but this is left to do: $to_do"
    fi
    # It was interrupted after the installation, and some of this is only said after a first one.
    if $has_advice_left; then
        say ''
        explain_path
    fi
    discard_staging
    [[ -z $scratch ]] || rm -rf "$scratch"
    exit "$status"
}

main() {
    original_path=$PATH
    parse_options "$@"
    find_folders
    trap clean_up EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
    trap 'exit 141' PIPE
    ignore_separate_copy
    check_installed_programs
    build_checkout
    stage_programs
    replace_programs
    start_service
    to_do=''
    finish
    has_advice_left=true
    set_up_skill || true
    has_advice_left=false
    explain_path
}

# Read as a whole before it runs, so that changing this file can't change a run.
{
    main "$@"
    exit
}
