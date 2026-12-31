#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

usage() {
    cat <<'END'
Removes Lustrum for the current user. Its data stays, unless you say otherwise.

Usage: uninstall.sh [--delete-data]

  --delete-data  Delete the configuration, the database and the logs too, without asking
  -h, --help     Show this help
END
}

releases=https://github.com/DrBarnabus/lustrum/releases
deletes_data=false
on_windows=false
exe=''
has_tried_skill=false
has_app=false
app_was_open=false
is_changing=false
has_problem=false
staging=''
app_id=io.github.drbarnabus.lustrum
# The first line of the AGENTS.md that lustrumd writes. A file of that name without it is somebody else's.
guide_line='<!-- Lustrum writes this file at every start, so changes to it are lost. -->'

say() { printf '%s\n' "$*"; }
complain() { printf '%s\n' "$*" >&2; }
fail() {
    complain "error: $*"
    exit 1
}

parse_options() {
    local option
    for option in "$@"; do
        case $option in
            --delete-data) deletes_data=true ;;
            -h | --help)
                usage
                exit 0
                ;;
            *)
                complain "error: there is no option $option"
                usage >&2
                exit 2
                ;;
        esac
    done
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
    state=$home/.local/state/lustrum
    marker=$programs/lustrumd.upgrading
    config=$home/.config/lustrum
    data=$home/.local/share/lustrum
    if [[ -e $state/folders.toml ]]; then
        config=$(saved_folder config)
        data=$(saved_folder data)
    fi
}

# The unexpanded value, because the system's own answer leads to the real Start menu whatever the home folder is.
start_menu() {
    local key='HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders' folder
    folder=$(MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' reg.exe query "$key" /v Programs 2>/dev/null |
        sed -n 's/^ *Programs  *REG_[A-Z_]*  *\([^\r]*\).*/\1/p') || true
    if [[ $folder == %[Uu][Ss][Ee][Rr][Pp][Rr][Oo][Ff][Ii][Ll][Ee]%* ]]; then
        folder=$USERPROFILE${folder:13}
    fi
    [[ $folder == [A-Za-z\\]*\\* && $folder != *%* ]] && folder=$(cygpath -u "$folder") && [[ -d $folder ]] ||
        folder="$home/AppData/Roaming/Microsoft/Windows/Start Menu/Programs"
    printf '%s\n' "$folder"
}

find_launcher_entry() {
    app_icons=$home/.local/share/icons/hicolor
    case $(uname -s) in
        Darwin) entry=$home/Applications/Lustrum.app ;;
        Linux) entry=$home/.local/share/applications/$app_id.desktop ;;
        *) entry=$(start_menu)/Lustrum.lnk ;;
    esac
}

is_own_entry() {
    [[ ! -L $entry ]] || return 1
    case $entry in
        *.app) grep -q "<string>$app_id</string>" "$entry/Contents/Info.plist" 2>/dev/null ;;
        *.desktop) grep -q '^Exec=.*/lustrum-app"$' "$entry" 2>/dev/null ;;
        # Some of the text in a shortcut has two bytes for each character.
        *) [[ $(tr -d '\0' <"$entry" 2>/dev/null | LC_ALL=C grep -ac '\\[.]local\\bin\\lustrum-app[.]exe') != 0 ]] ;;
    esac
}

ignore_separate_copy() {
    if [[ -n ${LUSTRUM_HOME:-} ]]; then
        say "LUSTRUM_HOME is set, which is for a separate copy of Lustrum. This script leaves that copy alone."
    fi
    unset LUSTRUM_HOME
}

# Empty if it can't be understood, or can't be one that Lustrum chose, whose folders are all named after it.
saved_folder() {
    local line folder
    line=$(grep "^$1 = " "$state/folders.toml") || return 0
    folder=${line#*= }
    case $folder in
        "'''"*"'''") folder=${folder#"'''"} folder=${folder%"'''"} ;;
        '"""'*'"""') folder=${folder#'"""'} folder=${folder%'"""'} ;;
        "'"*"'") folder=${folder#"'"} folder=${folder%"'"} ;;
        '"'*'"')
            folder=${folder#'"'} folder=${folder%'"'}
            [[ $folder != *\\* ]] || return 0
            ;;
        *) return 0 ;;
    esac
    [[ -n $folder ]] || return 0
    if $on_windows; then
        folder=$(cygpath -u "$folder")
    fi
    [[ $folder == /* ]] || folder=$home/$folder
    case $folder/ in
        */../*) return 0 ;;
        */lustrum/) printf '%s\n' "$folder" ;;
    esac
}

# On Windows, a virus scanner or a client can hold a program for a moment.
move() {
    local tries=20
    until mv -f "$1" "$2" 2>/dev/null; do
        ((--tries > 0)) || return 1
        sleep 0.5
    done
}

# Anything else with these names belongs to somebody else, and is never moved or deleted.
version_of() {
    local answer pattern="^$1 ([0-9]+\.[0-9]+\.[0-9]+([-+][^[:space:]]+)?)$"
    answer=$("$2" --version </dev/null 2>/dev/null) || return 1
    [[ $answer =~ $pattern ]] || return 1
    printf '%s\n' "${BASH_REMATCH[1]}"
}

check_installed_programs() {
    local program file
    for program in lustrumd lustrum lustrum-app; do
        file=$programs/$program$exe
        if [[ -e $file || -L $file ]]; then
            version_of "$program" "$file" >/dev/null ||
                fail "$file doesn't answer as Lustrum's own does, so it may be something else. Move it away first."
        fi
    done
}

# An installation or a removal that was cut off can have left the programs in its own folder.
recover_programs() {
    local program folder
    for program in lustrumd lustrum lustrum-app; do
        for folder in "$programs"/.lustrum-??????{,/old,/new}; do
            [[ ! -e $programs/$program$exe ]] || break
            if version_of "$program" "$folder/$program$exe" >/dev/null; then
                move "$folder/$program$exe" "$programs/$program$exe" || fail "$folder/$program$exe can't be moved."
            fi
        done
    done
}

find_login_start() {
    case $(uname -s) in
        Darwin)
            local agent=$home/Library/LaunchAgents/io.github.drbarnabus.lustrumd.plist
            [[ ! -e $agent ]] || printf '%s\n' "rm '$agent'"
            ;;
        Linux)
            local unit=$home/.config/systemd/user/lustrumd.service
            [[ ! -e $unit ]] || printf '%s\n' "systemctl --user disable lustrumd.service; rm '$unit'"
            ;;
        *)
            local key='HKCU\Software\Microsoft\Windows\CurrentVersion\Run'
            if [[ $(MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' reg.exe query "$key" /v Lustrum 2>/dev/null) == *lustrumd* ]]; then
                printf '%s\n' "MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' reg.exe delete '$key' /v Lustrum /f"
            fi
            ;;
    esac
}

report_login_start() {
    local command
    command=$(find_login_start)
    if [[ -n $command ]]; then
        has_problem=true
        complain "Lustrum is still set to start when you log in, and its programs, which could change that, are gone."
        complain "To remove it yourself, run: $command"
    fi
}

# It needs the service, so this comes before that is stopped.
remove_skill() {
    local lustrum=$programs/lustrum$exe
    # Older versions have no skill.
    "$lustrum" skill --help >/dev/null 2>&1 || return 0
    # Without it, Lustrum has no data, and the service would make some.
    [[ -e $state/folders.toml ]] || return 0
    has_tried_skill=true
    say "Removing the agent skill from every source. One that is out of reach can take half a minute."
    "$lustrum" skill uninstall ||
        say "The agent skill couldn't be removed everywhere, for the reason above. What is left is in" \
            "skills/lustrum in the source's folder, so delete it yourself if you don't want it."
}

app_is_open() {
    local app=$programs/lustrum-app$exe
    $has_app || return 1
    if $on_windows; then
        # This shell can move and even delete a program that runs, but nobody can write to it.
        [[ -w $app ]] && ! { : >>"$app"; } 2>/dev/null
    else
        pgrep -u "$(id -u)" -x lustrum-app >/dev/null 2>&1
    fi
}

remove_programs() {
    local program removed='lustrum and lustrumd'
    check_installed_programs
    recover_programs
    [[ ! -e $programs/lustrum-app$exe ]] || has_app=true
    ! app_is_open || app_was_open=true
    if [[ ! -e $programs/lustrum$exe && ! -e $programs/lustrumd$exe ]]; then
        if $has_app; then
            staging=$(mktemp -d "$programs/.lustrum-XXXXXX")
            move "$programs/lustrum-app$exe" "$staging/lustrum-app$exe" ||
                fail "$programs/lustrum-app$exe can't be removed. Close whatever uses it, and run this again."
            say "Removed lustrum-app from $programs. The other programs weren't there any more."
        else
            say "Lustrum isn't installed in $programs."
        fi
        report_login_start
        return
    fi
    for program in lustrumd lustrum; do
        [[ -f $programs/$program$exe ]] ||
            fail "$programs/$program$exe is missing, and removing Lustrum needs it. Install Lustrum again first."
    done
    # One that a run that was cut off has left would keep the service from starting.
    rm -f "$marker"
    remove_skill
    staging=$(mktemp -d "$programs/.lustrum-XXXXXX")
    is_changing=true
    touch "$marker"
    "$programs/lustrum$exe" service stop || fail "the service can't be stopped."
    touch "$marker"
    # On Linux, a client that runs already looks for the service where its own program has been moved to.
    touch "$staging/lustrumd.upgrading"
    if $has_app; then
        removed='lustrum, lustrumd and lustrum-app'
    fi
    for program in lustrumd lustrum lustrum-app; do
        # Older versions have no app, and some systems can't build it.
        [[ $program != lustrum-app ]] || $has_app || continue
        move "$programs/$program$exe" "$staging/$program$exe" ||
            fail "$programs/$program$exe can't be removed. Close whatever uses it, and run this again."
    done
    # A client can have started another one just before the programs went away.
    "$staging/lustrum$exe" service stop >/dev/null || fail "the service can't be stopped."
    # `lustrum service disable` would wait for the marker to go.
    "$staging/lustrumd$exe" login-start disable || fail "Lustrum can't be kept from starting when you log in."
    rm -f "$marker"
    is_changing=false
    say "Removed $removed from $programs."
}

put_back() {
    local program is_whole=true
    for program in lustrumd lustrum lustrum-app; do
        if [[ -e $staging/$program$exe ]]; then
            move "$staging/$program$exe" "$programs/$program$exe" || is_whole=false
        fi
    done
    is_changing=false
    rm -f "$marker"
    if ! $is_whole; then
        complain "The programs couldn't be put back in $programs. They are in $staging."
        staging=''
    else
        complain "The programs weren't removed."
        "$programs/lustrum$exe" service start >&2 || complain "The service doesn't run now."
        if $has_tried_skill; then
            complain "The agent skill may be gone already. To install it again, run:" \
                "\"$programs/lustrum$exe\" skill install"
        fi
    fi
}

remove_launcher_entry() {
    if $app_was_open; then
        say "The app is still open. Close its window too."
    fi
    remove_icons
    # What an installation that was cut off has left.
    rm -rf "${entry%/*}/.lustrum-new" "${entry%/*}/.lustrum-new.app"
    if [[ ! -e $entry && ! -L $entry ]]; then
        return
    elif ! is_own_entry; then
        say "$entry isn't Lustrum's, so it was kept."
    elif rm -rf "$entry"; then
        say "Removed $entry."
        # On Windows it is the Start menu, which stays.
        $on_windows || remove_empty "${entry%/*}"
    else
        has_problem=true
        complain "$entry can't be deleted, for the reason above. Delete it yourself."
    fi
}

remove_icons() {
    local size icon
    for size in 16x16 24x24 32x32 48x48 64x64 scalable; do
        icon=$app_icons/$size/apps/$app_id.svg
        # A link there is somebody else's.
        if [[ -e $icon && ! -L $icon ]]; then
            rm -f "$icon" || has_problem=true
            remove_empty "$app_icons/$size/apps" "$app_icons/$size" "$app_icons"
        fi
    done
}

remove_empty() {
    local folder
    for folder in "$@"; do
        rmdir "$folder" 2>/dev/null || true
    done
}

remove_leftovers() {
    local tries=10 notice
    until rm -rf "$programs"/.lustrum-?????? 2>/dev/null; do
        if ((--tries == 0)); then
            has_problem=true
            complain "A program that was removed is still in use. Close it, and delete $programs/.lustrum-*"
            break
        fi
        sleep 0.5
    done
    staging=''
    rm -f "$marker"
    for notice in LICENSE-APACHE LICENSE-MIT LICENSE-LITELLM LICENSE-INTER THIRD-PARTY-NOTICES; do
        rm -f "${notices:?}/${notice:?}"
    done
    remove_if_empty "$notices"
}

remove_if_empty() {
    [[ -d $1 ]] || return 0
    if [[ -L $1 ]]; then
        say "$1 is a link, so it was kept."
    else
        rmdir "$1" 2>/dev/null || say "$1 holds something else, so it was kept."
    fi
}

# Standard input doesn't count, because this script itself can come from there.
can_ask() { [[ -t 1 && -t 2 ]] && { true </dev/tty; } 2>/dev/null; }

asks_for() {
    local answer=''
    can_ask || return 1
    read -r -p "$1 [y/N] " answer </dev/tty || return 1
    [[ $answer == [yY]* ]]
}

a_service_runs() {
    local name
    if command -v pgrep >/dev/null; then
        pgrep -x lustrumd >/dev/null
        return
    fi
    for name in /proc/[0-9]*/comm; do
        if [[ $(cat "$name" 2>/dev/null) == lustrumd ]]; then
            return 0
        fi
    done
    return 1
}

offer_to_delete_data() {
    if [[ ! -d $state && ! -d $data && ! -d $config ]]; then
        say "There is no data of Lustrum."
        return
    fi
    say "The data of Lustrum is in these folders:"
    say "  Configuration: ${config:-unknown}"
    say "  Database and logs: ${data:-unknown}"
    say "  State: $state"
    if [[ -e $state/app-filter.json ]]; then
        say "  The filter that the app remembers: $state/app-filter.json"
    fi
    if [[ -z $config || -z $data ]]; then
        $deletes_data || return 0
        fail "$state/folders.toml names a folder that can't be one of Lustrum's, so no data was deleted."
    fi
    if ! $deletes_data; then
        say "Sessions that Claude Code has deleted since they were collected are only in this database."
        if ! asks_for "Delete the data for good?"; then
            say "The data was kept. To delete it, run this script with --delete-data, or this command:" \
                "curl -fsSL $releases/latest/download/uninstall.sh | bash -s -- --delete-data"
            return
        fi
    fi
    if [[ -S $state/lustrumd.sock ]] && a_service_runs; then
        fail "a lustrumd still runs and may use this data, so it was kept. Stop it, and run this again."
    fi
    delete_data
}

remove_agent_guide() {
    local file=$config/AGENTS.md first=''
    [[ -f $file && ! -L $file ]] || return 0
    IFS= read -r first <"$file" || true
    first=${first#$'\xef\xbb\xbf'}
    [[ ${first%$'\r'} != "$guide_line" ]] || rm -f "$file" || fail "the agent guide in $config can't be deleted."
}

# Names the files, because a folder with this name can also hold something else, such as a checkout of Lustrum.
delete_data() {
    local folder random='[A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9][A-Za-z0-9]'
    rm -rf "$data"/lustrum.db "$data"/lustrum.db-{wal,shm,journal} "$data"/analytics.duckdb "$data"/analytics.duckdb.* "$data"/data.lock ||
        fail "the database in $data can't be deleted."
    rm -f "$config"/config.toml "$config"/.lustrum-??????.new || fail "the configuration in $config can't be deleted."
    remove_agent_guide
    for folder in "$data/logs" "$state/logs"; do
        rm -f "$folder"/lustrumd.????-??-??.log "$folder"/worker.????-??-??.log \
            "$folder"/lustrum-app.????-??-??.log ||
            fail "the logs in $folder can't be deleted."
        remove_if_empty "$folder"
    done
    rm -f "$state"/lustrumd.lock "$state"/lustrumd.pipe "$state"/lustrumd.pipe.new "$state"/lustrumd.sock \
        "$state"/folders.toml.new "$state"/.lustrum-??????.new \
        "$state"/app-filter.json "$state"/app-filter.json$random \
        "$state"/app-window.json "$state"/app-window.json$random || fail "the state in $state can't be deleted."
    # Last, because it names the other folders, and this may have to be run again.
    rm -f "$state"/folders.toml || fail "the state in $state can't be deleted."
    for folder in "$data" "$config" "$state"; do
        remove_if_empty "$folder"
    done
    say "The data was deleted."
}

clean_up() {
    local status=$?
    # Not ignored, because whatever is started here would then ignore them too.
    trap : INT TERM HUP PIPE
    trap - EXIT
    set +e
    if $is_changing; then
        put_back
    fi
    [[ -z $staging ]] || rm -rf "$staging" 2>/dev/null
    exit "$status"
}

main() {
    parse_options "$@"
    find_folders
    find_launcher_entry
    trap clean_up EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
    trap 'exit 141' PIPE
    ignore_separate_copy
    remove_programs
    remove_launcher_entry
    remove_leftovers
    offer_to_delete_data
    ! $has_problem || exit 1
}

# Read as a whole before it runs, so that changing this file can't change a run.
{
    main "$@"
    exit
}
