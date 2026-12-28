#!/bin/sh
# Installs Loski on Linux and macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/scripts/install.sh | sh
#
# It puts Loski's files in ~/loski and starts it, which opens the setup page.
# It needs Docker, but no root and no git, and changes nothing outside that
# folder. For another folder, put it before sh: ... | LOSKI_DIR=/srv/loski sh
#
# Running it again brings the files up to date; your keys, history and
# settings stay as they are. "./loski.sh update" runs it with --update, which
# does only that.

set -u

ARCHIVE=https://github.com/LucaBarbaLata/Loski/archive/refs/heads/main.tar.gz
# Says that this script made the folder, so it may replace files in it.
MARKER=.installed

if [ -t 1 ]; then
    YELLOW=$(printf '\033[33m') GREEN=$(printf '\033[32m') RED=$(printf '\033[31m') PLAIN=$(printf '\033[0m')
else
    YELLOW='' GREEN='' RED='' PLAIN=''
fi
step() { printf '%s> %s%s\n' "$YELLOW" "$1" "$PLAIN"; }
done_() { printf '%s  %s%s\n' "$GREEN" "$1" "$PLAIN"; }
problem() { printf '%s  %s%s\n' "$RED" "$1" "$PLAIN" >&2; }

# Downloads Loski's files into $1, over the ones from last time. .env and
# data aren't among them, so they stay.
get_files() (
    folder=$1
    temp=$(mktemp -d) || exit 1
    trap 'rm -rf "$temp"' EXIT
    if ! curl -fsSL "$ARCHIVE" -o "$temp/loski.tar.gz"; then
        problem "Couldn't download Loski from GitHub (see above)."
        exit 1
    fi
    mkdir "$temp/files"
    # GitHub puts everything in one folder, named after the branch.
    if ! tar -xzf "$temp/loski.tar.gz" -C "$temp/files" --strip-components=1 ||
        [ ! -f "$temp/files/docker-compose.yml" ]; then
        problem "The download doesn't look like Loski."
        exit 1
    fi
    chmod +x "$temp/files/loski.sh" "$temp/files/scripts/install.sh" 2>/dev/null
    {
        echo 'Made by scripts/install.sh. "loski.sh update" sees this file and brings'
        echo "Loski's own files up to date too. Delete it to keep your changes to them."
    } >"$temp/files/$MARKER"
    # Through tar rather than cp: it puts new files in place of the old ones
    # instead of writing into them, and loski.sh may be running.
    if ! mkdir -p "$folder" ||
        ! tar -cf "$temp/ready.tar" -C "$temp/files" . ||
        ! tar -xf "$temp/ready.tar" -C "$folder"; then
        problem "Couldn't put Loski's files in $folder (see above)."
        exit 1
    fi
)

# The folder of a Loski that's on this computer already, or nothing.
other_loski() {
    docker inspect -f '{{index .Config.Labels "com.docker.compose.project.working_dir"}}{{if not (index .Config.Labels "com.docker.compose.project.working_dir")}}a container named loski{{end}}' loski 2>/dev/null
}

# In a function, so a download cut short runs nothing.
main() {
    if [ "${1:-}" = --update ]; then
        get_files "$(cd "$(dirname "$0")/.." && pwd)"
        return
    fi

    folder=${LOSKI_DIR:-$HOME/loski}
    case "$folder" in
    /*) ;;
    *) folder=$(pwd)/$folder ;;
    esac
    folder=${folder%/}

    if ! command -v docker >/dev/null 2>&1; then
        problem "Loski runs in Docker, which isn't on this computer yet."
        if [ "$(uname)" = Darwin ]; then
            problem 'Get Docker Desktop from https://www.docker.com/products/docker-desktop/ and open it once.'
        else
            problem 'See https://docs.docker.com/engine/install/ for how to install it.'
        fi
        problem 'Then run this again.'
        return 1
    fi

    other=$(other_loski)
    if [ -n "$other" ] && [ "$other" != "$folder" ]; then
        problem "Loski is on this computer already: $other"
        problem 'Go to that folder and run: ./loski.sh start   (or: ./loski.sh update)'
        return 1
    fi

    if [ -e "$folder/.git" ]; then
        problem "$folder is a git clone, so it updates itself. Run there: ./loski.sh update"
        return 1
    fi
    if [ -f "$folder/$MARKER" ]; then
        step "Bringing the files in $folder up to date"
    elif [ -d "$folder" ] && [ -n "$(ls -A "$folder")" ]; then
        problem "There's something in $folder already, so nothing was touched."
        problem 'Pick another folder, like: ... | LOSKI_DIR=/srv/loski sh'
        return 1
    else
        step "Putting Loski in $folder"
    fi
    get_files "$folder" || return 1
    done_ 'Done'

    # Its own input, so it doesn't read the rest of this script instead.
    "$folder/loski.sh" start </dev/null
    started=$?
    step 'From now on, Loski answers to these:'
    printf '    cd "%s"\n' "$folder"
    printf '    ./loski.sh start      also stop, update, logs, status and backup\n'
    return "$started"
}

main "$@"
