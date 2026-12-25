# A property, not a list of cases: whatever a person has put into any directory of a home Eitri is installed in, under
# whatever name, is there afterwards with its content; and after an uninstall nothing of Eitri's is left but the
# directories that hold it. The directories are the ones the install made: they are found by walking the home, so a
# new one is covered without a change here, and so are the names, which are made from the names Eitri's own files have.
# Sourced by harness.sh.
# shellcheck shell=sh
# shellcheck disable=SC2034 # RC, TH and the like are read by harness.sh's helpers

# st_tool COMMAND ARG...: strangers.py on this round's home ($ST_D). Its output says what is wrong, one line each.
#   baseline           note what is in the home before Eitri: none of it is Eitri's
#   plant KIND         put strangers of KIND (file, folder, link-file, link-folder, mixed) into every directory not yet seen
#   plant-sparse KIND  one stranger, in every second directory
#   move N             every directory at the depths N, N + 3, N + 6 goes out of the home, and a link to it takes its place
#   check STEP         every stranger is as it was planted; STEP is what ran, and the exceptions below name it
#   rest               nothing else is left, but what the baseline has and directories that hold a stranger
#   temp PID           strangers at the temporary names process PID would write everything of Eitri's under
#   refused STEP OUT   check STEP; then the one of those names OUT, the installer's output, refused is not planted again
st_tool() {
	if [ ! -f "$S/strangers/strangers.py" ]; then
		mkdir -p "$S/strangers"
		cat >"$S/strangers/strangers.py" <<'STRANGERS_PY'
import json, os, re, shutil, sys

INSTALLER, HOME, WORK, COMMAND = sys.argv[1:5]
THEIRS = os.path.join(WORK, "theirs")  # what the strangers' links lead to
MOVED = os.path.join(WORK, "moved")  # directories of the home that are links now
KINDS = ("link-file", "file", "link-folder", "folder")

DATA = r"\.local/share/eitri/"
VERSION = r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)"
UPDATE = "(%s|\\.%s\\.tmp\\.\\d+\\.aside)" % (VERSION, VERSION)  # and what one has set aside
SIDECAR = "(verdandi-claude-sidecar|BUILD|LICENSE.md|NODE-LICENSE)"
OWN = r"(%s|\.%s\.tmp\.[1-9]\d*)" % (SIDECAR, SIDECAR)
INSTALLS = ("install", "upgrade", "downgrade")  # "install" is one again of the version that is there

# What of a person's may be lost: a name, the steps that may take it, where (a pattern on the path in the home, a folder's
# with a / at its end), and what (kinds of stranger). Nothing else may be, so each of these is a decision with its reason,
# and one that only makes a failure go away does not belong. In the first three, whose content goes whole, fewer
# strangers are planted.
EXCEPTIONS = [
    # The program's own directory: an install puts the release's in its place in one rename, and keeps nothing of the old.
    ("the program", INSTALLS + ("uninstall",), r"\.local/lib/eitri/.+", KINDS),
    # A private nvim is its release's tree, which this installer has no list of, so a folder with exactly a version's name
    # is taken for one. A file or a link of such a name is not.
    ("a private nvim", ("uninstall",), DATA + "nvim/" + VERSION + "/.*", KINDS),
    # The build trees --keep-build leaves are scratch: an uninstall clears them.
    ("a kept build", ("uninstall",), r"\.cache/eitri/sidecar-build/.+", KINDS),
    # A file with the very name, in the very directory, that Eitri's own file has there. Only a file: a folder or a link of
    # that name stays. And what a killed run leaves of it, known by the whole of its name, a process id and all.
    ("a sidecar's file", INSTALLS + ("uninstall",), DATA + "sidecar/[0-9a-f]{7}/" + OWN, ("file",)),
    ("an update's file", ("sidecar-update", "uninstall"), DATA + "sidecar/updates/" + UPDATE + "/" + OWN, ("file",)),
    # A link an update has set aside, of the same kind of name: the link, and not what it leads to.
    ("an update's set-aside link", ("sidecar-update",), DATA + r"sidecar/updates/\." + VERSION + r"\.tmp\.[1-9]\d*\.aside", ("link-file", "link-folder")),
    # The profile Eitri writes for a package's install; for this one it is eitri-user-UID.
    ("a package's profile", ("uninstall",), DATA + "apparmor/eitri", ("file",)),
    # --purge says that it removes the settings and the state.
    ("the settings", ("purge",), r"\.config/eitri/.+", KINDS),
    ("the state", ("purge",), r"\.local/state/eitri/.+", KINDS),
]

# Directories of Eitri's that go as one name when a person has made them a link: only the link, never what is behind it.
LINKS = [
    ("sidecar-update", DATA + "sidecar/updates/" + VERSION),
    ("uninstall", DATA + "(nvim|apparmor|sidecar/updates)"),
    ("uninstall", r"\.local/share/licenses/eitri"),
]

# What an install that needs the name moves to NAME.bak-<date>, with everything in it.
BACKED_UP = r"\.local/lib/eitri\.(old|new)"

# What an uninstall may leave with nothing in it: these are every program's, and it does not ask who made them.
SHARED = (".local/lib", ".local/share/applications")

# What may be moved, and not lost: a folder or a link where an update writes its own file of that name, in a damaged copy of
# the very version it takes again. It stays in the directory the update set aside, which the update names.
ASIDE = "(" + DATA + "sidecar/updates/)(" + VERSION + ")/(" + SIDECAR + ")"


def load():
    with open(os.path.join(WORK, "state.json")) as f:
        return json.load(f)


def save(state):
    with open(os.path.join(WORK, "state.json"), "w") as f:
        json.dump(state, f)


def text(path):
    return "mine: %r\n" % path


def write(path, name):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "x") as f:
        f.write(text(name))


def walk(state, top=HOME, rel=""):
    """Every entry of the home that is not a stranger's, and whether it is a directory; a moved directory is followed."""
    for name in sorted(os.listdir(top)):
        path = os.path.join(rel, name)
        if path in state["strangers"]:
            continue
        full = os.path.join(top, name)
        inside = os.path.isdir(full) and (not os.path.islink(full) or os.readlink(full).startswith(MOVED + "/"))
        yield path, inside
        if inside:
            yield from walk(state, full, path)


def endings():
    """What the installer adds to a name to make another (.new, .old, .part): read out of it, so a new one is seen here."""
    with open(INSTALLER) as f:
        code = [line for line in f if not line.lstrip().startswith("#")]
    found = sorted(set(re.findall(r"\$\{?\w+\}?(\.[A-Za-z][\w-]*)", "".join(code))))
    assert ".new" in found and ".old" in found, found
    return found


def near(name):
    """Names that look like Eitri's own NAME and are not it, and the ones it makes from NAME for a while."""
    bare = name.lstrip(".")
    for end in ENDINGS:
        yield name + end
    yield name + "x"
    yield name + "f"
    yield name + "\n"
    yield "\n" + name
    yield name + " (copy)"
    yield name[:-1]
    yield name.upper()
    yield re.sub(r"\.(\d)", r".0\1", name, count=1)  # 0.11.4: 0.011.4
    yield name + ".tmp.x.tmp.42"
    yield "." + bare + ".tmp.x.tmp.42"
    yield "." + bare + ".tmp.42x"


def plant_one(state, kind, path, like=None):
    """A stranger at PATH; a folder also has files named as the ones in LIKE, a directory of Eitri's."""
    if kind == "mixed":
        kind = KINDS[len(state["strangers"]) % 4]
    full = os.path.join(HOME, path)
    if os.path.lexists(full) or os.path.basename(path) in ("", ".", ".."):
        return
    at, link = full, None
    if kind.startswith("link-"):
        state["links"] += 1
        at = link = os.path.join(THEIRS, str(state["links"]))
    files = {"": path}
    if kind.endswith("folder"):
        files = {"keep": path + "/keep"}
        for f in files_in(state, like) if like else ():
            files[f] = path + "/" + f
    for f, name in files.items():
        write(os.path.join(at, f) if f else at, name)
    if link:
        os.symlink(link, full)
    state["strangers"][path] = {"kind": kind, "files": files, "link": link}


def files_in(state, path):
    top = os.path.join(HOME, path)
    return [f for f, is_dir in walk(state, top, "") if not is_dir][:12]


def whole(path):
    return any(re.fullmatch(where, path + "/x", re.S) for _, _, where, _ in EXCEPTIONS[:3])


def plant(state, kind, sparse):
    found = list(walk(state))
    names = sorted({os.path.basename(p) for p, _ in found})
    dirs = [""] + [p for p, is_dir in found if is_dir]
    for n, d in enumerate(dirs):
        new = d not in state["seen"]
        state["seen"][d] = 1
        if sparse:
            if new and n % 2:
                plant_one(state, kind, os.path.join(d, "stranger"))
            continue
        if new:
            for name in ("stranger", ".stranger", "a stranger\nof mine", "0.011.4", "nvim-0.11", "x"):
                plant_one(state, kind, os.path.join(d, name))
        if whole(d):
            continue
        for p, is_dir in found:
            if os.path.dirname(p) == d and p not in state["near"]:
                state["near"][p] = 1
                for name in near(os.path.basename(p)):
                    plant_one(state, kind, os.path.join(d, name), p if is_dir else None)
        if new:
            for name in names:  # a name Eitri has elsewhere
                plant_one(state, kind, os.path.join(d, name))


def intact(path, stranger, link=True):
    full = os.path.join(HOME, stranger.get("behind", path))
    if link and stranger["link"] and (not os.path.islink(full) or os.readlink(full) != stranger["link"]):
        return False
    for f, name in stranger["files"].items():
        at = stranger["link"] or full
        try:
            with open(os.path.join(at, f) if f else at) as g:
                if g.read() != text(name):
                    return False
        except (OSError, ValueError):
            return False
    if "keep" in stranger["files"]:  # and nothing was put into a folder of theirs
        for top, _, names in os.walk(stranger["link"] or full):
            if any(os.path.relpath(os.path.join(top, n), stranger["link"] or full) not in stranger["files"] for n in names):
                return False
    return True


def behind(state, step, path, stranger):
    """Whether only the link at a moved directory of LINKS is gone, and STRANGER is where that directory really is."""
    for d in sorted(state["moved"], key=len, reverse=True):
        if path.startswith(d + "/") and any(step == by and re.fullmatch(at, d) for by, at in LINKS):
            stranger["behind"] = os.path.join(state["moved"][d], path[len(d) + 1 :])
            return intact(path, stranger)
    return False


def aside(state, path, stranger):
    """Where an update of the sidecar has put STRANGER, or None."""
    at = re.fullmatch(ASIDE, path)
    if not at or stranger["kind"] == "file":
        return None
    updates = at[1]
    for name in os.listdir(os.path.join(HOME, updates)):
        there = updates + name + "/" + os.path.basename(path)
        if re.fullmatch(r"\.%s\.tmp\.\d+\.aside" % re.escape(at[2]), name) and intact(there, stranger):
            return there
    return None


def check(state, step):
    if not state["strangers"]:
        print("no stranger was planted")
    backups = {}
    for path, stranger in list(state["strangers"].items()):
        if intact(path, stranger) or behind(state, step, path, stranger):
            continue
        del state["strangers"][path]
        there = aside(state, path, stranger) if step == "sidecar-update" else None
        if there:
            state["strangers"][there] = stranger
            continue
        if step in INSTALLS and re.fullmatch(BACKED_UP, path):
            there = [os.path.join(os.path.dirname(path), n) for n in os.listdir(os.path.dirname(os.path.join(HOME, path)))]
            there = [p for p in there if p.startswith(path + ".bak-") and p not in state["strangers"] and intact(p, stranger)]
            if there:
                backups[there[0]] = stranger
                # Its name is free again, for another.
                state["near"] = {p: 1 for p in state["near"] if os.path.dirname(p) != os.path.dirname(path)}
                continue
        kind, at = stranger["kind"], path + "/" * (stranger["kind"] == "folder")
        if stranger["link"] and not intact(path, stranger, link=False):
            print("%s: what the link at %r leads to is lost or changed" % (step, path))
        if whole(os.path.dirname(path)):
            state["seen"].pop(os.path.dirname(path), None)  # made anew, so it gets strangers again
        if not any(step in by and kind in kinds and re.fullmatch(where, at, re.S) for _, by, where, kinds in EXCEPTIONS):
            print("%s: %r is lost or changed (a %s)" % (step, path, kind))
    state["strangers"].update(backups)


def rest(state):
    held = set()
    for path in state["strangers"]:
        while path:
            path = os.path.dirname(path)
            held.add(path)
    for path, is_dir in walk(state):
        if path not in state["baseline"] and not (is_dir and (path in held or path in SHARED)):
            print("left of Eitri's: %r" % path)


def move(state, first):
    for path, is_dir in reversed(list(walk(state))):  # what is in a directory before the directory
        full = os.path.join(HOME, path)
        depth = path.count("/") + 1
        # Not the cache's: an install refuses one that is a link before it does anything.
        if is_dir and path.startswith(".local/") and depth >= first and (depth - first) % 3 == 0 and not whole(path):
            out = os.path.join(MOVED, str(len(os.listdir(MOVED))), os.path.basename(path))
            os.makedirs(os.path.dirname(out))
            os.rename(full, out)
            os.symlink(out, full)
            state["moved"][path] = out


def temp(state, pid):
    ours = [p for p, _ in walk(state) if not whole(os.path.dirname(p))]
    for n, path in enumerate(ours):
        d, name = os.path.split(path)
        for stem in sorted({name, "." + name.lstrip(".")}):
            for end in (".tmp.%s", ".tmp.%s.aside"):
                at = os.path.join(d, stem + end)
                if at not in state["refused"]:
                    plant_one(state, KINDS[n % 4], at % pid)
                    state["temp"][at % pid] = at


def refused(state, step, out):
    check(state, step)
    with open(out, errors="replace") as f:
        said = f.read()
    named = [p for p in state["temp"] if re.search(re.escape(os.path.join(HOME, p)) + r"(?![\w.])", said)]
    for p in named:
        state["refused"].append(state["temp"][p])
    # A name no process has any more is what a killed run left, and Eitri's.
    for p in state["temp"]:
        full = os.path.join(HOME, p)
        if os.path.isdir(full) and not os.path.islink(full):
            shutil.rmtree(full)
        elif os.path.lexists(full):
            os.remove(full)
        state["strangers"].pop(p, None)
    state["temp"] = {}
    if not named:
        print("%s: it failed, and names none of what was in its way" % step)


if COMMAND == "baseline":
    os.makedirs(THEIRS)
    os.makedirs(MOVED)
    new = {"strangers": {}, "seen": {}, "near": {}, "links": 0, "moved": {}, "temp": {}, "refused": []}
    new["baseline"] = [p for p, _ in walk(new)]
    save(new)
else:
    state = load()
    ENDINGS = endings() if COMMAND == "plant" else []
    if COMMAND in ("plant", "plant-sparse"):
        plant(state, sys.argv[5], COMMAND == "plant-sparse")
    elif COMMAND == "move":
        move(state, int(sys.argv[5]))
    elif COMMAND == "check":
        check(state, sys.argv[5])
    elif COMMAND == "rest":
        rest(state)
    elif COMMAND == "temp":
        temp(state, sys.argv[5])
    elif COMMAND == "refused":
        refused(state, sys.argv[5], sys.argv[6])
    save(state)
STRANGERS_PY
	fi
	_st_c=$1
	shift
	_st_out=$(python3 -I "$S/strangers/strangers.py" "$INSTALLER" "$TH" "$ST_D" "$_st_c" "$@" 2>&1) || fail "strangers.py $_st_c $* failed"
	if [ -n "$_st_out" ]; then fail "$ST_WHAT: $_st_c $*:$NL$(printf '%s\n' "$_st_out" | sed 's/^/      /')"; fi
}

# st_inst ARG...: an install that makes every directory it can: the sidecar, a private nvim and the AppArmor profile are
# put in place.
st_inst() {
	inst --set "EITRI_INSTALL_TEST_NODE_BASE_URL=http://127.0.0.1:$PORT/dist" \
		--set "EITRI_INSTALL_TEST_NVIM_BASE_URL=http://127.0.0.1:$PORT/nvim-releases" \
		--set "EITRI_INSTALL_TEST_PROC=$(aa_proc 1)" --set "EITRI_INSTALL_TEST_APPARMOR_D=$T/apparmor.d" \
		-- --with-nvim "$@" --base-url "http://127.0.0.1:$PORT" --release-signers "$SIGNERS"
}

# st_home HOW: a home with Eitri 1.1.0, a sidecar update, a private nvim, and the build trees kept. HOW=older has an older
# version of each beside it, and an update a killed run left half done. Each is made once, at one path for every test here,
# and copied back for the next.
st_home() {
	ST_D=$S/strangers/work
	rm -rf "$ST_D" "$S/strangers/home"
	mkdir -p "$ST_D" "$T/apparmor.d"
	PRE_STUBS=$(old_nvim_stubs)
	if [ ! -d "$S/strangers/$1" ]; then
		st_make_home "$1"
		if [ "$FAILS" != 0 ]; then return; fi
		mkdir "$S/strangers/$1"
		cp -a "$TH" "$ST_D" "$S/strangers/$1/"
	else
		cp -a "$S/strangers/$1/home" "$S/strangers/$1/work" "$S/strangers/"
		use_home "$S/strangers/home"
	fi
}

st_make_home() {
	use_home "$S/strangers/home"
	mkdir -p "$TH/.config/eitri" "$TH/.local/state/eitri/layout"
	echo '-- mine' >"$TH/.config/eitri/init.lua"
	echo '{}' >"$TH/.local/state/eitri/layout/0123456789abcdef.json"
	st_tool baseline
	if [ "$1" = older ]; then
		serve 1.0.0
		st_inst
		expect_rc 0 "$ST_WHAT: the older install"
	fi
	serve 1.1.0 1.0.0
	st_inst --keep-build
	expect_rc 0 "$ST_WHAT: the install"
	upd_setup
	mk_sidecar_release 0.3.0
	upd_update
	expect_rc 0 "$ST_WHAT: the sidecar update"
	INSTALLER_UNDER_TEST=
	if [ "$1" = older ]; then
		plant_update 0.2.8
		plant_update 0.3.1
		rm "$UPD_ROOT/updates/0.3.1/BUILD"
		mkdir -p "$(data_of)/eitri/nvim/0.11.4/bin"
		echo nvim >"$(data_of)/eitri/nvim/0.11.4/bin/nvim"
	fi
}

# st_step NAME: what ran has succeeded and cost no stranger; and what it made gets strangers too.
st_step() {
	expect_rc 0 "$ST_WHAT: $1"
	st_tool check "$1"
	if [ "$1" != uninstall ] && [ "$1" != purge ]; then st_tool "$ST_PLANT" "$ST_KIND"; fi
}

# st_refused_link PATH: when PATH is a link the last run has refused, as it should.
st_refused_link() {
	if [ -L "$1" ]; then
		expect_fail "$ST_WHAT: a link at $1"
		RC=0
	fi
}

# st_life: an update of Eitri and of the sidecar, a downgrade of both, and an uninstall.
st_life() {
	serve 1.2.0 1.1.0 1.0.0
	st_inst
	st_step upgrade
	upd_setup
	mk_sidecar_release 0.3.1
	upd_update
	# In a directory that is a link nothing is replaced.
	st_refused_link "$UPD_ROOT/updates"
	st_step sidecar-update
	for to in 0.3.0 bundled; do
		upd_inst -- --sidecar-use "$to"
		# An update whose directory is a link is not one that was built here.
		st_refused_link "$UPD_ROOT/updates/$to"
		st_step sidecar-use
	done
	INSTALLER_UNDER_TEST=
	st_inst --version 1.0.0
	st_step downgrade
	expect_eq "$(installed_version)" 1.0.0 "$ST_WHAT: the version after the downgrade"
	inst -- --uninstall
	st_step uninstall
}

# st_round HOW KIND [PLANT]: st_life in a home of that HOW, with strangers of KIND.
st_round() {
	ST_KIND=$2
	ST_PLANT=${3:-plant}
	ST_WHAT="$1, $ST_PLANT $ST_KIND"
	st_home "$1"
	st_tool "$ST_PLANT" "$ST_KIND"
	st_life
	st_tool rest
	inst -- --uninstall --purge
	st_step purge
}

TESTS="$TESTS t_strangers_stay"
t_strangers_stay() { st_round fresh mixed; }

TESTS="$TESTS t_strangers_files_stay_beside_an_older_version"
t_strangers_files_stay_beside_an_older_version() { st_round older file; }

TESTS="$TESTS t_strangers_folders_stay_beside_an_older_version"
t_strangers_folders_stay_beside_an_older_version() { st_round older folder; }

TESTS="$TESTS t_strangers_links_to_files_stay_beside_an_older_version"
t_strangers_links_to_files_stay_beside_an_older_version() { st_round older link-file; }

TESTS="$TESTS t_strangers_links_to_folders_stay_beside_an_older_version"
t_strangers_links_to_folders_stay_beside_an_older_version() { st_round older link-folder; }

# With strangers in every second directory only: a directory that holds none goes.
TESTS="$TESTS t_strangers_keep_only_their_own_directories"
t_strangers_keep_only_their_own_directories() { st_round older file plant-sparse; }

# Eitri's own directories moved out of the home and linked back, with the strangers in them: every third depth, so that each
# is once a link with real directories in it and around it.
TESTS="$TESTS t_strangers_behind_a_moved_directory_stay"
t_strangers_behind_a_moved_directory_stay() {
	ST_KIND=mixed
	ST_PLANT=plant
	for first in 2 3 4; do
		ST_WHAT="moved from depth $first"
		st_home older
		st_tool plant mixed
		st_tool move "$first"
		st_life
	done
}

# st_temp STEP COMMAND...: runs COMMAND, an installer run, with strangers at every temporary name it could write one of
# Eitri's files under, put there by its own first mkdir. It refuses the first it meets; without that one it meets the next,
# until none is in its way. ST_REFUSED is how many it met.
st_temp() {
	_stt_step=$1
	shift
	mkdir -p "$T/temp-stub"
	cat >"$T/temp-stub/mkdir" <<TEMP_STUB
#!/bin/sh
PATH=/usr/bin:/bin
if [ ! -e "$ST_D/planted" ]; then
	: >"$ST_D/planted"
	python3 -I "$S/strangers/strangers.py" "$INSTALLER" "$TH" "$ST_D" temp "\$PPID" || exit
fi
exec mkdir "\$@"
TEMP_STUB
	chmod 0755 "$T/temp-stub/mkdir"
	_stt_n=0
	while [ "$_stt_n" -lt 90 ]; do
		rm -f "$ST_D/planted"
		"$@"
		if [ "$RC" = 0 ]; then break; fi
		_stt_was=$FAILS
		st_tool refused "$_stt_step" "$OUT"
		if [ "$FAILS" != "$_stt_was" ]; then
			fail "its output:$NL$(sed 's/^/      | /' "$OUT")"
			return
		fi
		_stt_n=$((_stt_n + 1))
	done
	expect_rc 0 "$ST_WHAT: $_stt_step"
	st_tool check "$_stt_step"
	ST_REFUSED=$_stt_n
}

# st_update: the update of the sidecar to 0.3.1, which stops half way when it cannot select what it has built; what is left
# to do is then to select it.
st_update() {
	if [ -f "$UPD_ROOT/updates/0.3.1/BUILD" ]; then upd_inst -- --sidecar-use 0.3.1; else upd_update; fi
}

# Strangers' files, folders and links at the temporary names a run writes under before it renames.
TESTS="$TESTS t_strangers_at_temporary_names_stay"
t_strangers_at_temporary_names_stay() {
	ST_WHAT="temporary names"
	st_home older
	# Everything is written again: the install is not finished, and its sidecar and nvim are damaged, as the update 0.3.1 is.
	rm "$(data_of)/licenses/eitri/.installed-version" "$(data_of)/eitri/sidecar/bbbbbbb/BUILD" "$(nvim_private_bin "$NVIM_FIXTURE_VERSION")"
	mkdir -p "$T/temp-stub"
	cp "$PRE_STUBS/nvim" "$T/temp-stub/nvim"
	PRE_STUBS=$T/temp-stub
	st_temp install st_inst
	if [ "$ST_REFUSED" -lt 2 ]; then fail "the install met $ST_REFUSED of its temporary names"; fi
	upd_setup
	mk_sidecar_release 0.3.1
	st_temp sidecar-update st_update
	if [ "$ST_REFUSED" -lt 2 ]; then fail "the update met $ST_REFUSED of its temporary names"; fi
	# One that gets as far as removing older updates.
	mk_sidecar_release 0.3.2
	st_temp sidecar-update upd_update
	sc_setup_release 1.0.0 "$REV_A"
	st_build_into
	expect_rc 0 "$ST_WHAT: --build-sidecar-into"
	st_temp build-into st_build_into
	if [ "$ST_REFUSED" = 0 ]; then fail "--build-sidecar-into met none of its temporary names"; fi
}

st_build_into() {
	inst -- --build-sidecar-into "$TH/out" --node "$NODE_FIXTURE_TARBALL" --verdandi-source "$(served 1.0.0)/verdandi-aaaaaaa-source.tar.gz"
}

# The RELEASE a build of a checkout writes for itself, in the cache, has a process id in its name too.
TESTS="$TESTS t_strangers_at_a_source_builds_release_stay"
t_strangers_at_a_source_builds_release_stay() {
	FS_FORK_REV=eeeeeee111111111111111111111111111111111
	fs_verdandi_checkout "$T/verdandi-src"
	fs_repo 1.0.0 https://github.com/HunterGrey-cyber/verdandi.git "$FS_VC_HEAD"
	mkdir "$T/pidstub"
	cp "$S/stubs-cargo"/* "$T/pidstub/"
	# The installer's first mkdir in its cache also puts a file, or a link to one, at that name.
	cat >"$T/pidstub/mkdir" <<PID_STUB
#!/bin/sh
PATH=/usr/bin:/bin
mkdir "\$@" || exit
if [ -s "$T/planted" ] || [ ! -d "$TH/.cache/eitri" ]; then exit 0; fi
echo "$TH/.cache/eitri/from-source-RELEASE.\$PPID" >"$T/planted"
\$(cat "$T/how") "\$(cat "$T/planted")"
PID_STUB
	chmod 0755 "$T/pidstub/mkdir"
	PRE_STUBS=$T/pidstub
	for how in cp 'ln -s'; do
		echo mine >"$T/theirs"
		echo "$how $T/theirs" >"$T/how"
		: >"$T/planted"
		inst --set "EITRI_INSTALL_TEST_VERDANDI_REPO_URL=$T/verdandi-src" \
			--set "EITRI_INSTALL_TEST_NODE_BASE_URL=http://127.0.0.1:$PORT/dist" \
			--set "EITRI_INSTALL_TEST_SKIA_BASE_URL=http://127.0.0.1:$PORT/skia" \
			-- --from-source --checkout "$FS_DIR"
		expect_fail "$how"
		expect_out "$(cat "$T/planted") is already there"
		expect_eq "$(cat "$(cat "$T/planted")" 2>&1)" mine "what was there, $how"
		expect_eq "$(cat "$T/theirs")" mine "what the link leads to"
	done
}
