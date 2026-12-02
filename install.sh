#!/bin/sh
# ritz-get-spec: 1
# install.sh for a program managed by ritz-get.  Spec: https://github.com/Ritze03/ritz-get/blob/main/SPEC.md
# ritz-get runs it from the clone root, stdin /dev/null:
#     ./install.sh --install --yes     first install AND every update/repair (idempotent, safe while running)
#     ./install.sh --remove  --yes     never touches config or user data
# By hand:  ./install.sh --install | --remove
# Copy this file to the repo root and edit ONLY the per-program section. If this file and SPEC.md disagree, SPEC.md wins.
set -eu

# Available everywhere below: $dir (the clone, absolute, from pwd -P), $bin (~/.local/bin), $cfg (XDG config), $data (XDG data),
# $first (non-empty on a first install), $yes (1 under --yes).
dir=$(cd "$(dirname "$0")" && pwd -P)
cd "$dir"
bin=$HOME/.local/bin
cfg=${XDG_CONFIG_HOME:-$HOME/.config}
data=${XDG_DATA_HOME:-$HOME/.local/share}

# ---- per-program section (edit) --------------------------------------------------------
NAME=ForzaTelemetryV3                # the manifest NAME; the command will be ~/.local/bin/NAME
TARGET=build/$NAME              # the executable inside the clone that ~/.local/bin/NAME points to
ROOT_LINK=no                    # yes: also link /usr/local/bin/NAME (needs root once, first install only; SPEC rules R32-R36)

# Name every tool and library the build needs; ALL are checked before anything changes (exit 3).
#   need TOOL     pacman:PKG dnf:PKG apt:PKG        a command; PKG may be several packages joined by commas
#   need_pc LIB   pacman:PKG dnf:PKG apt:PKG        a pkg-config library (adds pkg-config itself as a tool)
# Leave out a package manager you do not know. Do not detect the distro here: ritz-get does that.
check_tools() {
	need cargo pacman:rust dnf:cargo apt:cargo
	need cc pacman:gcc dnf:gcc apt:gcc
}

# Global hotkeys and the automatic gearbox / backfire key presses read and write /dev/input and /dev/uinput (evdev),
# which needs the input group. Joining a group needs root and a re-login, so so this only prints a note, and only while you are not in the group.
input_note() {
	case " $(id -nG) " in *" input "*) ;; *) echo "note: Forza Telemetry reads and sends key presses (hotkeys, gearbox, backfire); for that add yourself to the input group (as root: usermod -aG input \$USER), then log in again" ;; esac
}

# Build into build/ under a temporary name, then mv it over the final name (atomic: a running
# program keeps its old file, and a failed build never reaches the mv, because of set -e).
build() {
	# rustup with no default toolchain (fresh rustup): build with stable, never touch the user's default
	if command -v rustup >/dev/null 2>&1 && ! cargo --version >/dev/null 2>&1; then
		d=$(rustup default 2>/dev/null) || d=
		rustup toolchain install stable --profile minimal --no-self-update
		[ -n "$d" ] || rustup default none || :     # rustup makes the first toolchain the default; undo that
		export RUSTUP_TOOLCHAIN=stable
	fi
	cargo build --release --locked --color never --target-dir build/target
	cp build/target/release/forza-telemetry "build/.$NAME.new"
	mv -f "build/.$NAME.new" "build/$NAME"
}

# Second step, after the app is in place: the helper forza-web that the overlay themes need (Chromium, built from
# source: cmake, ninja, a C++ compiler; a 340 MB download the first time, about 5 GB of disk in build/). It is never fatal: the app is
# already installed and runs without it, so a missing tool or a failed build only prints a note and keeps an older helper.
# CEF_PATH (the user's, else build/cef) holds the Chromium files, so every update reuses them instead of downloading again.
build_helper() {
	h=
	for t in cmake ninja c++; do command -v "$t" >/dev/null 2>&1 || h="$h $t"; done
	if [ -n "$h" ]; then helper_note "missing:$h"; return 0; fi
	[ -n "${CEF_PATH:-}" ] || export CEF_PATH=$dir/build/cef
	echo "building the theme helper forza-web (the first time this downloads 340 MB and takes a few minutes)"
	if cargo build --release --locked --color never -p forza-web --target-dir build/target &&
		cp build/target/release/forza-web build/.forza-web.new && mv -f build/.forza-web.new build/forza-web; then
		return 0
	fi
	rm -f build/.forza-web.new
	helper_note "the build failed, see above"
}
helper_note() {
	k=; [ ! -f build/forza-web ] || k="; the helper from an earlier install is kept"
	echo "note: $NAME is installed and works, but overlay themes need the helper forza-web, which was not built ($1$k). It needs cmake, ninja and a C++ compiler (pacman: cmake ninja gcc | dnf: cmake ninja-build gcc-c++ | apt: cmake ninja-build g++) and about 5 GB of disk; install them and run the install or update again"
}

# Everything created outside the clone is made with link TARGET LINK (a symlink into the clone).
# Optional extras (autostart, systemd unit): see SPEC.md patterns P4 and P5.
install_files() {
	link "$dir/$TARGET" "$bin/$NAME"
	input_note
	build_helper
}

# Remove exactly what install_files created, with unlink_ours. Must work with the build tools gone.
remove_files() {
	unlink_ours "$bin/$NAME"
}
# ---- end per-program section -----------------------------------------------------------

# ---- ritz-get plumbing: do not edit below ----------------------------------------------
usage() { echo "usage: $0 --install | --remove [--yes]" >&2; exit 2; }
mode= yes=
for a; do
	case $a in
	--install|--remove) [ -z "$mode" ] || usage; mode=$a ;;
	--yes) yes=1 ;;
	*) usage ;;
	esac
done
[ -n "$mode" ] || usage
[ "$(id -u)" -ne 0 ] || { echo "$NAME: do not run install.sh as root" >&2; exit 1; }

first=; [ -L "$bin/$NAME" ] || first=1      # first install = no ~/.local/bin/NAME link yet (decided before anything changes)
stable=$HOME/.local/share/ritz-get/links/$NAME    # fixed path (not XDG): the system link points here, so it never needs root again
sys=/usr/local/bin/$NAME
need_root= missing= pcdone=
# $yes is 1 under --yes: if you ever ask a question, ask only when it is empty. With --yes never read stdin.

link() { mkdir -p "$(dirname "$2")"; ln -sfn "$1" "$2"; }       # link TARGET LINK  (absolute TARGET)
unlink_ours() {                                                  # delete LINK only if it points into this clone
	case $(readlink "$1" 2>/dev/null || true) in "$dir"/*) rm -f "$1"; echo "removed $1" ;; esac
}
miss() { echo "missing: $1 (try: $2)" >&2; missing=1; }
need() {
	t=$1; shift
	command -v "$t" >/dev/null 2>&1 || miss "$t" "$*"
}
need_pc() {
	if [ -z "$pcdone" ]; then pcdone=1; need pkg-config pacman:pkgconf dnf:pkgconf-pkg-config apt:pkg-config; fi
	command -v pkg-config >/dev/null 2>&1 || return 0
	l=$1; shift
	pkg-config --exists "$l" 2>/dev/null || miss "$l" "$*"
}

# The only root: one call, ln -sfn / rm -f, values as arguments (pkexec drops the environment).
run_root() {                                                     # run_root 'SCRIPT using "$1" "$2"' ARG...
	r=0; s=$1; shift
	$RITZ_GET_SUDO /bin/sh -c "$s" sh "$@" || r=$?
	case $r in
	0) ;;
	126) echo "cancelled: no root permission was given" >&2; exit 1 ;;
	127) echo "needs root: no password agent running; run ritz-get ${mode#--} $NAME in a terminal" >&2; exit 4 ;;
	*) echo "$NAME: the root step failed (exit $r)" >&2; exit 1 ;;
	esac
}
root_check() {                                                   # before the build: exit 1 / 4 now, nothing changed yet
	[ "$ROOT_LINK" = yes ] || return 0
	cur=$(readlink "$sys" 2>/dev/null || true)
	[ "$cur" = "$stable" ] && return 0
	if [ -e "$sys" ] || [ -L "$sys" ]; then
		# only a dead ritz-get link may be replaced; a user file, a distro file or a live link is never ours
		if [ -L "$sys" ] && [ ! -e "$sys" ]; then
			case $cur in */ritz-get/links/"$NAME") ;; *) cur= ;; esac
		else cur=; fi
		[ -n "$cur" ] || { echo "$NAME: $sys exists and is not ours; not replacing it" >&2; exit 1; }
	fi
	need_root=1
	[ -n "${RITZ_GET_SUDO:-}" ] || { echo "needs root: run ritz-get install $NAME" >&2; exit 4; }
}
root_link() {                                                    # after the build
	[ "$ROOT_LINK" = yes ] || return 0
	link "$dir/$TARGET" "$stable"                                # user level: follows the clone wherever it moves
	[ -n "$need_root" ] || return 0
	run_root 'ln -sfn "$1" "$2"' "$stable" "$sys"
}
root_unlink() {                                                  # first thing in --remove
	[ "$ROOT_LINK" = yes ] || return 0
	[ "$(readlink "$sys" 2>/dev/null || true)" = "$stable" ] || return 0
	[ -n "${RITZ_GET_SUDO:-}" ] || { echo "needs root: run ritz-get remove $NAME" >&2; exit 4; }
	run_root 'rm -f "$1"' "$sys"
}

case $mode in
--install)
	check_tools
	[ -z "$missing" ] || exit 3
	root_check
	mkdir -p build
	build
	install_files
	root_link
	echo "$NAME installed"
	case ":$PATH:" in *":$bin:"*) ;; *) echo "note: $bin is not in your PATH" ;; esac
	;;
--remove)
	root_unlink
	remove_files
	if [ "$ROOT_LINK" = yes ]; then unlink_ours "$stable"; fi
	echo "$NAME removed (config and user data left alone)"
	;;
esac
