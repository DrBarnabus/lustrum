#!/usr/bin/env bash
set -euo pipefail
unset CDPATH

usage() {
    cat <<'END'
Installs Lustrum for the current user, or upgrades it. Without an option, it gets the latest release.

Usage: install.sh [--version VERSION] [--from PLACE]
       install.sh --from-source

  --version VERSION  Get this release, such as 0.2.0
  --from PLACE       Get the files of a release from this folder, or releases from this address in place of
                     https://github.com/DrBarnabus/lustrum/releases
  --from-source      Build the checkout that this script is in
  -h, --help         Show this help
END
}

repository=https://github.com/DrBarnabus/lustrum
releases=https://github.com/DrBarnabus/lustrum/releases
from_source=false
wanted_version=''
place=''
on_windows=false
exe=''
is_upgrade=false
has_app=false
is_changing=false
is_installed=false
has_advice_left=false
to_do=''
staging=''
scratch=''
checkout=''
installed_version=''
has_tried_entry=false
names='lustrumd lustrum lustrum-app'
app_id=io.github.drbarnabus.lustrum
app_need=needs
app_packages='libfontconfig1, libxcb1, libxkbcommon0 and libxkbcommon-x11-0'
app_libraries='libfontconfig.so.1 libfreetype.so.6 libxcb.so.1 libxkbcommon.so.0 libxkbcommon-x11.so.0'
notice_names='LICENSE-APACHE LICENSE-MIT LICENSE-LITELLM LICENSE-INTER THIRD-PARTY-NOTICES'

say() { printf '%s\n' "$*"; }
complain() { printf '%s\n' "$*" >&2; }
fail() {
    complain "error: $*"
    exit 1
}

misuse() {
    complain "error: $*"
    usage >&2
    exit 2
}

parse_options() {
    local pattern='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
    while (($# > 0)); do
        case $1 in
            --from-source) from_source=true ;;
            --version | --from)
                [[ -n ${2:-} ]] || misuse "$1 needs a value"
                if [[ $1 == --version ]]; then
                    wanted_version=${2#v}
                    [[ $wanted_version =~ $pattern ]] || misuse "$2 isn't a version, such as 0.2.0"
                else
                    place=$2
                fi
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) misuse "there is no option $1" ;;
        esac
        shift
    done
    ! $from_source || [[ -z $wanted_version && -z $place ]] ||
        misuse "--from-source builds what is in the checkout, so it goes with no other option"
    [[ -z $wanted_version || -z $place ]] || is_address "$place" ||
        misuse "a folder has the files of only one release, so --version doesn't go with it"
}

is_address() { [[ $1 == http://* || $1 == https://* ]]; }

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

registry_value() {
    MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' reg.exe query "$1" /v "$2" 2>/dev/null |
        sed -n "s/^ *$2  *REG_[A-Z_]*  *\([^\r]*\).*/\1/p"
}

# The unexpanded value, because the system's own answer leads to the real Start menu whatever the home folder is.
start_menu() {
    local folder
    folder=$(registry_value 'HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders' Programs) ||
        true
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
    for program in lustrumd lustrum lustrum-app; do
        file=$programs/$program$exe
        if [[ -e $file || -L $file ]]; then
            found=$(version_of "$program" "$file") ||
                fail "$file doesn't answer as Lustrum's own does, so it may be something else. Move it away first."
            if [[ -z $installed_version ]] || is_older "$installed_version" "$found"; then
                installed_version=$found
            fi
            if [[ $program == lustrum-app ]]; then
                has_app=true
            else
                is_upgrade=true
            fi
        fi
    done
}

# Everything after this only needs `new_programs` and `new_notices`, which are lists of files, and `new_icons`.
get_release() {
    local target archive folder name
    check_system
    if [[ $(uname -s) == Linux ]] && ! has_app_libraries; then
        leave_out_app
    fi
    find_release
    make_scratch
    say "Getting $archive from $place."
    fetch SHA256SUMS
    fetch "$archive" shows_progress
    check_download "$archive"
    unpack "$archive"
    folder=$scratch/lustrum-$target
    new_programs=()
    for name in $names; do
        new_programs+=("$folder/$name$exe")
    done
    new_notices=("$folder/THIRD-PARTY-NOTICES" "$folder/LICENSE-APACHE" "$folder/LICENSE-MIT")
    for name in "${new_programs[@]}" "${new_notices[@]}"; do
        [[ -f $name ]] || fail "$archive has no ${name##*/}."
    done
    new_icons=$folder/icons
}

make_scratch() { scratch=$(mktemp -d "${TMPDIR:-/tmp}/lustrum-XXXXXX"); }

discard_scratch() {
    if [[ -n $scratch ]] && rm -rf "${scratch:?}" 2>/dev/null; then
        scratch=''
    fi
}

# Sets `target` and `archive`. The programs themselves could only fail to start on such a computer.
check_system() {
    local processor system pattern='^glibc ([0-9]+)\.([0-9]+)'
    processor=$(uname -m)
    case $(uname -s) in
        Linux)
            target=x86_64-unknown-linux-gnu
            [[ $processor == x86_64 ]] || refuse_system "has the processor $processor, and releases are for x86_64"
            system=$(getconf GNU_LIBC_VERSION 2>/dev/null) || system=''
            [[ $system =~ $pattern ]] || refuse_system "doesn't use glibc, which releases need"
            ((BASH_REMATCH[1] > 2 || (BASH_REMATCH[1] == 2 && BASH_REMATCH[2] >= 28))) ||
                refuse_system "has $system, and releases need glibc 2.28 or later"
            ;;
        Darwin)
            target=aarch64-apple-darwin
            # A shell that runs under Rosetta says x86_64.
            [[ $processor == arm64 || $(sysctl -n hw.optional.arm64 2>/dev/null) == 1 ]] ||
                refuse_system "has an Intel processor, and releases are for Apple silicon"
            system=$(sw_vers -productVersion)
            ((${system%%.*} >= 15)) || refuse_system "has macOS $system, and releases need macOS 15 or later"
            ;;
        *)
            target=x86_64-pc-windows-msvc
            # Programs for x64 are told that they run on such a processor, wherever they run.
            processor=$(registry_value 'HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' \
                PROCESSOR_ARCHITECTURE) || processor=''
            [[ ${processor:-AMD64} == AMD64 ]] ||
                refuse_system "has the processor $processor, and releases are for x64"
            ;;
    esac
    archive=lustrum-$target.tar.gz
    ! $on_windows || archive=lustrum-$target.zip
}

refuse_system() {
    fail "there is no release for this computer, because it $1. You can try to build Lustrum yourself:" \
        "get the source from $repository, and run its scripts/install.sh --from-source."
}

libraries_of_system() {
    # It isn't on every user's PATH.
    PATH=$PATH:/usr/sbin:/sbin ldconfig -p 2>/dev/null
}

has_app_libraries() {
    local found library
    found=$(libraries_of_system) || return 0
    for library in $app_libraries; do
        [[ $found == *"$library (libc6,x86-64"* ]] || return 1
    done
}

leave_out_app() {
    ! $has_app ||
        fail "lustrum-app is installed, but some of the libraries that it $app_need are missing. Install them," \
            "such as the packages $app_packages on Debian and Ubuntu."
    names='lustrumd lustrum'
    say "Some of the libraries that the desktop app $app_need are missing, so only the command line is installed."
}

find_release() {
    if [[ -n $place ]] && ! is_address "$place"; then
        ! $on_windows || place=$(cygpath -u "$place")
        [[ -d $place ]] || fail "there is no folder $place."
        return
    fi
    command -v curl >/dev/null || fail "curl is missing, which this needs to download Lustrum. Install it first."
    place=${place:-$releases}
    if [[ -n $wanted_version ]]; then
        place=${place%/}/download/v$wanted_version
    else
        place=${place%/}/latest/download
    fi
}

fetch() {
    local answer
    local -a options
    if ! is_address "$place"; then
        cp "$place/$1" "$scratch/" || fail "$1 can't be copied from $place, for the reason above."
        return
    fi
    options=(--fail --location --connect-timeout 30 --speed-limit 1 --speed-time 60 --retry 3)
    if [[ $place == https://* ]]; then
        options+=(--proto '=https')
    else
        options+=(--proto '=http,https')
    fi
    if [[ -n ${2:-} && -t 2 ]]; then
        options+=(--progress-bar)
    else
        options+=(--silent --show-error)
    fi
    # Written without its folder, because a curl made for Windows can't use every path of this shell.
    if ! answer=$(cd "$scratch" && curl "${options[@]}" --output "$1" --write-out '%{http_code}' "$place/$1"); then
        [[ $answer != 404 ]] ||
            fail "there is no $place/$1, so there is no such release, or it isn't complete."
        fail "$place/$1 can't be downloaded, for the reason above."
    fi
}

check_download() {
    local sum name expected='' found
    while read -r sum name; do
        [[ ${name#\*} != "$1" ]] || expected=$sum
    done <"$scratch/SHA256SUMS"
    [[ -n $expected ]] || fail "the SHA256SUMS from $place doesn't name $1."
    if command -v sha256sum >/dev/null; then
        found=$(sha256sum <"$scratch/$1")
    else
        found=$(shasum -a 256 <"$scratch/$1")
    fi
    [[ ${found%% *} == "$expected" ]] ||
        fail "the checksum of $1 isn't the one in SHA256SUMS, so the file is damaged or was changed. Run this again."
}

unpack() {
    if $on_windows; then
        # That of Windows, because the one of this shell can't read such an archive.
        (cd "$scratch" && "$(cygpath -S)/tar.exe" -xf "$1")
    else
        tar -xzf "$scratch/$1" -C "$scratch"
    fi || fail "$1 can't be unpacked, for the reason above."
}

build_checkout() {
    local program file
    local -a packages
    find_checkout
    cd -- "$checkout"
    make_scratch
    check_build_tools "$checkout"
    if [[ -e .git && -n $(git status --porcelain --untracked-files=no 2>/dev/null) ]]; then
        say "This checkout has uncommitted changes, which the version to install says nothing about."
    fi
    say "Building Lustrum in $checkout. The first time takes several minutes."
    packages=(--package lustrum-daemon --package lustrum-cli)
    ! installs_app || packages+=(--package lustrum-app)
    cargo build --release --locked "${packages[@]}" \
        --message-format json-render-diagnostics >"$scratch/build.json" || fail "the build failed, for the reason above."
    new_programs=()
    for program in $names; do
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
    ! installs_app || new_notices+=("$checkout/crates/lustrum-app/fonts/inter/LICENSE-INTER")
    new_icons=$checkout/crates/lustrum-app/icons/logo
}

find_checkout() {
    local script=${BASH_SOURCE[0]:-}
    # Piped into Bash, it has no file, and what Bash says instead depends on its version.
    if [[ -f $script ]]; then
        checkout=$(cd -- "$(dirname -- "$script")/.." && pwd)
    fi
    [[ -n $checkout && -f $checkout/scripts/install.sh && -f $checkout/rust-toolchain.toml ]] ||
        fail "--from-source builds the checkout that this script is in, and it isn't in one. Get one with" \
            "'git clone $repository.git', and run its scripts/install.sh --from-source."
}

installs_app() { [[ $names == *lustrum-app ]]; }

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
    if [[ $(uname -s) == Linux ]] && ! pkg-config --exists fontconfig xcb xkbcommon xkbcommon-x11 2>/dev/null; then
        app_need='is built with'
        app_packages='pkg-config, libfontconfig-dev, libxcb1-dev, libxkbcommon-dev and libxkbcommon-x11-dev'
        leave_out_app
    fi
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
    for program in $names; do
        version=$(version_of "$program" "$staging/new/$program$exe") ||
            fail "the new $program doesn't run on this computer."
    done
    # Again, because a build or a download takes long enough for somebody to have put something else there.
    check_installed_programs
    if [[ -n $installed_version ]] && is_older "$version" "$installed_version"; then
        complain "error: Lustrum $installed_version is installed, and this is the older $version."
        fail "It may not be able to use the database any more, so only a newer one can be installed."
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

replace_programs() {
    local program app_was_open=false
    is_changing=true
    touch "$marker"
    "$staging/new/lustrum$exe" service stop || fail "the service that runs now can't be stopped."
    touch "$marker"
    # On Linux, a client that runs already looks for the service where its own program has been moved to.
    touch "$staging/old/lustrumd.upgrading"
    ! app_is_open || app_was_open=true
    for program in $names; do
        if [[ -e $programs/$program$exe ]]; then
            move "$programs/$program$exe" "$staging/old/$program$exe" ||
                fail "$programs/$program$exe can't be replaced. Close whatever uses it, and run this again."
        fi
        move "$staging/new/$program$exe" "$programs/$program$exe" ||
            fail "$programs/$program$exe can't be written."
    done
    mkdir -p "$notices"
    cp "${new_notices[@]}" "$notices/"
    discard_notices "${new_notices[@]##*/}"
    to_do="\"$lustrum\" service restart"
    $is_upgrade || to_do="\"$lustrum\" service enable && $to_do"
    rm -f "$marker"
    # In one command, because a signal can come between two.
    is_installed=true is_changing=false
    if installs_app; then
        say "Installed lustrum, lustrumd and lustrum-app $version in $programs."
    else
        say "Installed lustrum and lustrumd $version in $programs."
    fi
    if $app_was_open; then
        say "The app is still open, with the version from before. To use the new one, close its window and open it again."
    fi
    discard_staging
    discard_older_staging
}

# All that any version has installed, except those that are named.
discard_notices() {
    local notice
    for notice in $notice_names; do
        [[ " $* " == *" $notice "* ]] || rm -f "${notices:?}/${notice:?}"
    done
}

put_back() {
    local program is_whole=true
    for program in $names; do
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
        discard_notices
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

# The programs work without it, so nothing here may make the installation fail.
add_launcher_entry() {
    has_tried_entry=true
    installs_app || return 0
    if [[ -e $entry || -L $entry ]] && ! is_own_entry; then
        say "$entry isn't Lustrum's, so it was left as it is. Start the app with $programs/lustrum-app$exe instead."
    elif ! mkdir -p "$(dirname -- "$entry")" || ! write_launcher_entry; then
        complain "The app couldn't be added to your applications, for the reason above." \
            "Start it with $programs/lustrum-app$exe instead."
    elif $on_windows; then
        say "The app is in the Start menu, as Lustrum."
    elif [[ $(uname -s) == Darwin ]]; then
        say "The app is $entry."
    elif [[ ${XDG_DATA_HOME:-$home/.local/share} != "$home/.local/share" ]]; then
        say "The app's entry is $entry. XDG_DATA_HOME leads to another folder, so your desktop may not show it."
    else
        say "The app is among the applications of your desktop, as Lustrum."
    fi
}

write_launcher_entry() {
    case $entry in
        *.app) write_app_bundle ;;
        *.desktop) write_desktop_entry ;;
        *) "$programs/lustrum-app$exe" --write-shortcut "$(cygpath -w "$entry")" ;;
    esac
}

# Written beside it first, because half an entry would later be taken for somebody else's.
write_app_bundle() {
    local new=${entry%/*}/.lustrum-new.app
    local contents=$new/Contents
    rm -rf "$new" &&
        mkdir -p "$contents/MacOS" "$contents/Resources" &&
        cat >"$contents/Info.plist" <<END &&
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>$app_id</string>
    <key>CFBundleName</key>
    <string>Lustrum</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleExecutable</key>
    <string>lustrum-app</string>
    <key>CFBundleIconFile</key>
    <string>lustrum.icns</string>
    <key>CFBundleShortVersionString</key>
    <string>${version%%[-+]*}</string>
    <key>CFBundleVersion</key>
    <string>${version%%[-+]*}</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
END
        cp "$new_icons/lustrum.icns" "$contents/Resources/" &&
        ln -sf "$programs/lustrum-app" "$contents/MacOS/lustrum-app" &&
        rm -rf "$entry" &&
        mv "$new" "$entry"
}

write_desktop_entry() {
    local program size new=${entry%/*}/.lustrum-new
    # Quoted as an argument, and then as a value.
    program=$(printf '%s\n' "$programs/lustrum-app" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')
    for size in 16 24 32 48 64; do
        copy_icon "tile-$size.svg" "${size}x$size" || return 1
    done
    copy_icon tile-64.svg scalable &&
        # Desktops only look for new icons once the folder itself has changed.
        touch "$app_icons" &&
        cat >"$new" <<END &&
[Desktop Entry]
Type=Application
Name=Lustrum
Comment=Local analytics for Claude Code
Exec="$program"
Icon=$app_id
Terminal=false
Categories=Development;
StartupWMClass=$app_id
END
        mv -f "$new" "$entry"
}

# A link there is somebody else's, and so is what it leads to.
copy_icon() {
    local icon=$app_icons/$2/apps/$app_id.svg
    [[ -L $icon ]] || { mkdir -p "${icon%/*}" && cp "$new_icons/$1" "$icon"; }
}

explain_app_needs() {
    if ! installs_app; then
        say "To install the desktop app too, install the libraries that it $app_need, such as the packages" \
            "$app_packages on Debian and Ubuntu, and run this again."
    elif [[ $(uname -s) == Linux ]] && ! has_graphics; then
        say "The app needs a graphics driver for Vulkan or OpenGL, and none was found. Install one, such as the packages" \
            "libvulkan1 and mesa-vulkan-drivers on Debian and Ubuntu."
    fi
}

has_graphics() {
    local libraries
    libraries=$(libraries_of_system) || return 0
    [[ $libraries == *libvulkan.so.1* || $libraries == *libEGL.so.1* ]]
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
    elif $from_source; then
        say "Lustrum $version is installed. To upgrade it, run: \"$checkout/scripts/install.sh\" --from-source"
        say "To remove it, run: \"$checkout/scripts/uninstall.sh\""
    else
        say "Lustrum $version is installed. To upgrade it, run: curl -fsSL $releases/latest/download/install.sh | bash"
        say "To remove it, run: curl -fsSL $releases/latest/download/uninstall.sh | bash"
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

# Standard input doesn't count, because this script itself can come from there.
can_ask() { [[ -t 1 && -t 2 ]] && { true </dev/tty; } 2>/dev/null; }

asks_for() {
    local answer=''
    read -r -p "$1 [y/N] " answer </dev/tty || return 1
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
    if ! $is_upgrade && ! can_ask; then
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
        # Not after a signal, whose number is added to 128.
        if ! $has_tried_entry && ((status < 128)); then
            add_launcher_entry
        fi
    fi
    # It was interrupted after the installation, and some of this is only said after a first one.
    if $has_advice_left; then
        say ''
        explain_path
    fi
    discard_staging
    discard_scratch
    exit "$status"
}

main() {
    original_path=$PATH
    parse_options "$@"
    find_folders
    find_launcher_entry
    trap clean_up EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    trap 'exit 129' HUP
    trap 'exit 141' PIPE
    ignore_separate_copy
    check_installed_programs
    if $from_source; then
        build_checkout
    else
        get_release
    fi
    stage_programs
    replace_programs
    start_service
    to_do=''
    add_launcher_entry
    discard_scratch
    finish
    explain_app_needs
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
