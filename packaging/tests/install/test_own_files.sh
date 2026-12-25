# What an uninstall, an upgrade and `eitri sidecar update` leave alone: anything in Eitri's directories that this
# installer did not put there, and what other programs share, where the data directory is a link out of $HOME.
# Sourced by harness.sh.
# shellcheck shell=sh
# shellcheck disable=SC2034 # RC, TH and the like are read by harness.sh's helpers

# own_home HOW: a fresh HOME for this round of a loop, whose data directory is a real one (HOW=plain) or a link to a
# directory outside it (HOW=linked). Sets OWN_REAL, where the data really is.
own_home() {
	use_home "$T/home-$1"
	OWN_REAL=$TH/.local/share
	if [ "$1" = linked ]; then
		OWN_REAL=$T/disk/share
		mkdir -p "$OWN_REAL"
		ln -s "$OWN_REAL" "$TH/.local/share"
	fi
}

# own_plant FILE...: a file of the user's at each path, its text the path; and OWN_WANT, what own_mine must then say.
own_plant() {
	for _op_f do
		mkdir -p "${_op_f%/*}"
		printf 'mine: %s\n' "$_op_f" >"$_op_f"
	done
	OWN_WANT=$(own_mine)
}

# own_mine: every file of the user's under the data directory (own_plant's), by content: a name may hold a line break.
own_mine() { grep -rh -e '^mine: ' "$OWN_REAL" | LC_ALL=C sort; }

# own_rest: how many entries under the data directory are neither a directory nor a file of the user's.
own_rest() { find "$OWN_REAL" ! -type d ! -exec grep -q -e '^mine: ' {} \; -print; }

# mk_pid_stub DIR COMMANDS: an mkdir that, the first time a process calls it, also runs COMMANDS (shell text), where
# $PPID is that process: the installer, so a name with its process id in it can be there before it is used. The
# files own_pid_kept then looks for are the ones COMMANDS hands to plant.
mk_pid_stub() {
	mkdir -p "$1"
	cat >"$1/mkdir" <<PID_STUB
#!/bin/sh
PATH=/usr/bin:/bin
mkdir "\$@" || exit
if grep -qx "\$PPID" "$T/pids" 2>/dev/null; then exit 0; fi
echo "\$PPID" >>"$T/pids"
plant() {
	mkdir -p "\${1%/*}"
	echo mine >"\$1"
	echo "\$1" >>"$T/pid-files"
}
$2
PID_STUB
	chmod 0755 "$1/mkdir"
	rm -f "$T/pids" "$T/pid-files"
}

# own_pid_kept WHAT: every file mk_pid_stub's mkdir planted is there, and is the user's.
own_pid_kept() {
	if [ ! -s "$T/pid-files" ]; then fail "$1: nothing was planted"; fi
	while IFS= read -r _op_f; do
		if [ "$(cat "$_op_f" 2>/dev/null)" != mine ]; then fail "$1: $_op_f of the user's is gone"; fi
	done <"$T/pid-files"
}

TESTS="$TESTS t_own_uninstall_keeps_what_a_person_added"
t_own_uninstall_keeps_what_a_person_added() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		d=$(data_of)
		plant_sidecar aaaaaaa
		plant_sidecar eeeeeee
		mkdir -p "$d/eitri/nvim/0.11.4/bin" "$d/eitri/apparmor" "$d/eitri/sidecar/updates/0.3.0" "$d/eitri/sidecar/updates/0.3.1"
		echo nvim >"$d/eitri/nvim/0.11.4/bin/nvim"
		echo profile >"$d/eitri/apparmor/eitri-user-$(id -u)"
		echo binary >"$d/eitri/sidecar/updates/0.3.0/verdandi-claude-sidecar"
		echo build >"$d/eitri/sidecar/updates/0.3.1/BUILD"
		echo 'version=0.3.0' >"$d/eitri/sidecar/selected"
		echo tags >"$d/eitri/eitri.nvim/doc/tags"
		# What killed runs left is Eitri's too.
		echo half >"$d/licenses/eitri/.LICENSE.tmp.4242"
		echo half >"$d/licenses/eitri/.installed-version.tmp.4242"
		echo half >"$d/eitri/eitri.nvim/lua/eitri/.init.lua.tmp.4242"
		echo half >"$d/eitri/sidecar/aaaaaaa/.verdandi-claude-sidecar.tmp.4242"
		echo half >"$d/eitri/sidecar/.selected.tmp.4242"
		own_plant "$d/licenses/eitri/notes.txt" "$d/licenses/eitri/.LICENSE.tmp.old" "$d/gnome-shell/extensions/$EXT_ID/prefs.js" \
			"$d/eitri/eitri.nvim/.git/config" "$d/eitri/eitri.nvim/lua/eitri/mine.lua" "$d/eitri/eitri.nvim/after/x.lua" \
			"$d/eitri/apparmor/other" "$d/eitri/nvim/notes" "$d/eitri/nvim/my build/bin/nvim" \
			"$d/eitri/sidecar/aaaaaaa/my config" "$d/eitri/sidecar/updates/notes" "$d/eitri/sidecar/updates/0.3.0/sub/x"
		inst -- --uninstall
		expect_rc 0 "$how"
		expect_out 'Eitri is uninstalled'
		expect_out "kept $d/eitri/eitri.nvim: something in it is not Eitri's"
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after --uninstall, $how"
		expect_eq "$(own_rest)" '' "files of Eitri's left, $how"
		for gone in eitri/sidecar/eeeeeee eitri/sidecar/updates/0.3.1 eitri/nvim/0.11.4 eitri/eitri.nvim/plugin eitri/eitri.nvim/doc \
			eitri/eitri.nvim/lua/eitri/remote; do
			expect_absent "$d/$gone"
		done
		# Again: nothing left of Eitri's.
		inst -- --uninstall
		expect_rc 0 "$how, again"
		expect_out 'nothing to remove'
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after a second --uninstall, $how"
	done
}

# A killed run's leftovers are known by the whole of a name this installer makes, each kind by its own.
TESTS="$TESTS t_own_uninstall_knows_only_its_own_temporary_names"
t_own_uninstall_knows_only_its_own_temporary_names() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		d=$(data_of)
		n=$d/eitri/nvim
		u=$d/eitri/sidecar/updates
		aa=$d/eitri/apparmor
		plant_sidecar aaaaaaa
		mkdir -p "$n/0.11.4.tmp.42/bin" "$u/.0.3.0.tmp.42" "$u/.0.3.0-rc.1.tmp.42.aside" "$aa"
		echo half >"$n/0.11.4.tmp.42/bin/nvim"
		echo half >"$u/.0.3.0.tmp.42/BUILD"
		echo half >"$u/.0.3.0-rc.1.tmp.42.aside/BUILD"
		echo half >"$aa/eitri-user-$(id -u).tmp.42"
		echo half >"$d/eitri/sidecar/.selected.tmp.42"
		own_plant "$d/licenses/eitri/.LICENSE.tmp.notes.tmp.42" "$d/eitri/sidecar/.selected.tmp.mine.tmp.42" \
			"$d/eitri/eitri.nvim/lua/eitri/.init.lua.tmp.my.tmp.42" "$d/eitri/sidecar/aaaaaaa/.verdandi-claude-sidecar.tmp.x.tmp.42" \
			"$aa/.eitri-user-$(id -u).tmp.42" "$aa/eitri-user-$(id -u).tmp.x.tmp.42" \
			"$n/0.11.4.tmp.42.aside/x" "$n/.0.11.4.tmp.42/x" "$n/0.11.4-rc.1/x" "$n/0.11.4.tmp.x.tmp.42/x" \
			"$n/0.011.4/x" "$n/0.11.04.tmp.42/x" \
			"$u/0.3.0.tmp.42/BUILD" "$u/0.3.0.tmp.42.aside/BUILD" "$u/0.3.0.aside/BUILD" "$u/.0.3.0/BUILD" "$u/.0.3.0.tmp.x.tmp.42/BUILD"
		inst -- --uninstall
		expect_rc 0 "$how"
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after --uninstall, $how"
		expect_eq "$(own_rest)" '' "files of Eitri's left, $how"
	done
}

TESTS="$TESTS t_own_uninstall_through_a_link_leaves_nothing_of_eitris"
t_own_uninstall_through_a_link_leaves_nothing_of_eitris() {
	own_home linked
	populate
	populate_updates
	inst -- --uninstall
	expect_rc 0
	expect_eq "$(find "$OWN_REAL" ! -type d)" '' "files left behind the link"
	expect_absent "$OWN_REAL/eitri"
	expect_absent "$OWN_REAL/licenses/eitri"
	expect_absent "$OWN_REAL/gnome-shell/extensions/$EXT_ID"
	if [ ! -L "$(data_of)" ]; then fail "the link itself was removed"; fi
}

# A line break in a name: by itself, after a name of Eitri's, or before one.
TESTS="$TESTS t_own_a_line_break_in_a_name"
t_own_a_line_break_in_a_name() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		d=$(data_of)
		plant_sidecar aaaaaaa
		mkdir -p "$d/eitri/sidecar/updates/0.3.0" "$d/eitri/nvim/0.11.4"
		echo build >"$d/eitri/sidecar/updates/0.3.0/BUILD"
		own_plant "$d/licenses/eitri/$NL" "$d/licenses/eitri/LICENSE$NL" "$d/gnome-shell/extensions/$EXT_ID/${NL}metadata.json" \
			"$d/eitri/eitri.nvim/$NL/x" "$d/eitri/sidecar/aaaaaaa/BUILD$NL" "$d/eitri/sidecar/updates/0.3.0$NL/BUILD" \
			"$d/eitri/sidecar/updates/0.3.0/$NL" "$d/eitri/nvim/0.11.4$NL/bin/nvim" "$d/eitri/sidecar/.selected.tmp.42$NL"
		inst -- --uninstall
		expect_rc 0 "$how"
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after --uninstall, $how"
		expect_eq "$(own_rest)" '' "files of Eitri's left, $how"
	done
}

# A folder of the plugin linked to the user's own checkout: the link stays, and nothing behind it is touched.
TESTS="$TESTS t_own_a_link_inside_the_plugin"
t_own_a_link_inside_the_plugin() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		p=$(data_of)/eitri/eitri.nvim
		rm -rf "$T/checkout"
		mkdir -p "$T/checkout"
		mv "$p/lua/eitri" "$T/checkout/lua"
		mv "$p/doc" "$T/checkout/doc"
		mkdir "$T/checkout/empty"
		ln -s "$T/checkout/lua" "$p/lua/eitri"
		ln -s "$T/checkout/doc" "$p/doc"
		before=$(snap "$T/checkout")
		inst -- --uninstall
		expect_rc 0 "$how"
		expect_eq "$(snap "$T/checkout")" "$before" "the checkout after --uninstall, $how"
		if [ ! -L "$p/lua/eitri" ] || [ ! -L "$p/doc" ]; then fail "$how: a link in the plugin was removed"; fi
		expect_absent "$p/plugin"
	done
}

# plugin_is_the_releases [FILE...]: each file of the plugin, or each named one, is the one this installer ships.
plugin_is_the_releases() {
	if [ "$#" -eq 0 ]; then
		for _pr_f in $(plugin_files); do set -- "$@" "$_pr_f"; done
	fi
	for _pr_f do
		if ! cmp -s "$PKG/../nvim/eitri.nvim/$_pr_f" "$(data_of)/eitri/eitri.nvim/$_pr_f"; then fail "$_pr_f of the plugin was not updated"; fi
	done
}

# An install and an upgrade write nothing through a folder of the plugin that is a link, at any depth: they name it, update the
# rest, and count the install as complete.
TESTS="$TESTS t_own_install_writes_through_no_link_in_the_plugin"
t_own_install_writes_through_no_link_in_the_plugin() {
	for how in plain linked; do
		for folder in lua lua/eitri lua/eitri/remote doc; do
			own_home "$how-$folder"
			if [ "$how" = linked ]; then
				rm -rf "$T/disk"
				mkdir -p "$T/disk/share"
				ln -s "$T/disk/share" "$TH/.local/share"
			fi
			p=$(data_of)/eitri/eitri.nvim
			serve 1.0.0
			inst_net
			expect_rc 0
			# The user's checkout: a changed file of ours, one of theirs, and one of ours that is missing.
			rm -rf "$T/checkout"
			mv "$p/$folder" "$T/checkout"
			ln -s "$T/checkout" "$p/$folder"
			# shellcheck disable=SC2016 # expanded by the inner shell
			find "$T/checkout" -type f -exec sh -c 'for f do echo "-- my edit" >>"$f"; done' sh {} +
			echo mine >"$T/checkout/mine.lua"
			if [ "$folder" != doc ]; then rm "$(find "$T/checkout" -name init.lua | sed -n 1p)"; fi
			echo stale >"$p/plugin/eitri.lua"
			before=$(snap "$T/checkout")
			said="$p/$folder is a symlink, so that folder of the plugin was not updated"
			serve 1.1.0 1.0.0
			inst_net --dry-run
			expect_rc 0 "$how, $folder, dry run"
			expect_out "would leave $p/$folder alone: it is a symlink"
			expect_no_out "would write $p/$folder/"
			inst_net
			expect_rc 0 "$how, $folder"
			expect_count "$said" 1
			expect_eq "$(installed_version)" 1.1.0 "the version after the upgrade, $how, $folder"
			expect_eq "$(snap "$T/checkout")" "$before" "the checkout after an upgrade, $how, $folder"
			if [ ! -L "$p/$folder" ]; then fail "$how, $folder: the link was replaced"; fi
			for f in $(plugin_files); do
				case $f in "$folder"/*) ;; *) plugin_is_the_releases "$f" ;; esac
			done
			expect_eq "$(find "$p" "$T/checkout" -name '*.tmp.*')" '' "temporary files, $how, $folder"
			# Nothing is left to finish, though a file behind the link is missing.
			plant_sidecar bbbbbbb
			inst_net
			expect_rc 0
			expect_out 'Eitri 1.1.0 is up to date'
			expect_eq "$(snap "$T/checkout")" "$before" "the checkout after another run, $how, $folder"
		done
	done
}

# Without a link in the plugin an upgrade updates all of it, through a linked data directory too.
TESTS="$TESTS t_own_upgrade_updates_the_whole_plugin"
t_own_upgrade_updates_the_whole_plugin() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		for f in $(plugin_files); do echo stale >"$(data_of)/eitri/eitri.nvim/$f"; done
		serve 1.1.0 1.0.0
		inst_net
		expect_rc 0 "$how"
		expect_no_out 'was not updated'
		expect_eq "$(installed_version)" 1.1.0 "the version after the upgrade, $how"
		plugin_is_the_releases
	done
}

# A link where one of Eitri's files would be is the user's, and so is a directory there.
TESTS="$TESTS t_own_a_link_or_a_directory_in_place_of_a_file"
t_own_a_link_or_a_directory_in_place_of_a_file() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		d=$(data_of)
		plant_sidecar aaaaaaa
		echo mine >"$T/binary"
		ln -sf "$T/binary" "$d/eitri/sidecar/aaaaaaa/verdandi-claude-sidecar"
		rm "$d/applications/cn.huntergrey.eitri.Panel.desktop"
		own_plant "$d/applications/cn.huntergrey.eitri.Panel.desktop/x" "$d/eitri/sidecar/selected/x" \
			"$d/eitri/sidecar/.selected.tmp.4242/x" "$d/eitri/sidecar/.selected.tmp.mine" "$d/eitri/sidecar/aaaaaaa/BUILD.d/x"
		inst -- --uninstall
		expect_rc 0 "$how"
		expect_out "$d/applications/cn.huntergrey.eitri.Panel.desktop was left alone: it is not as this installer writes it"
		expect_out "$d/eitri/sidecar/selected was left alone: it is a directory"
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after --uninstall, $how"
		if [ ! -L "$d/eitri/sidecar/aaaaaaa/verdandi-claude-sidecar" ]; then fail "$how: the link to a sidecar of the user's own was removed"; fi
		expect_absent "$d/applications/cn.huntergrey.eitri.desktop"
	done
}

# A desktop entry or an icon of the user's own, at the path where an override of a package's has to be: none of it is what this
# installer writes, so an uninstall leaves and names it. An installed one with any line changed is theirs too.
TESTS="$TESTS t_own_uninstall_leaves_their_desktop_entry_and_icon"
t_own_uninstall_leaves_their_desktop_entry_and_icon() {
	d=$(data_of)
	a=$d/applications
	i=$d/icons/hicolor
	mkdir -p "$a" "$i/48x48/apps"
	sed 's|^Exec=.*|Exec=env GTK_THEME=mine /usr/bin/eitri %F|' "$PKG/cn.huntergrey.eitri.desktop" >"$a/cn.huntergrey.eitri.desktop"
	echo mine >"$i/48x48/apps/cn.huntergrey.eitri.png"
	before=$(snap "$d")
	inst -- --uninstall
	expect_rc 0
	expect_out "$a/cn.huntergrey.eitri.desktop was left alone: it is not as this installer writes it"
	expect_out "$i/48x48/apps/cn.huntergrey.eitri.png was left alone: it is not as this installer writes it"
	expect_eq "$(snap "$d")" "$before" "a package's user's own entry and icon"
	rm -rf "$a" "$d/icons"
	serve 1.0.0
	inst_net
	expect_rc 0
	sed 's|^Exec=|Exec=env GTK_THEME=mine |' "$a/cn.huntergrey.eitri.desktop" >"$T/main"
	sed 's|^Name=.*|Name=mine|' "$a/cn.huntergrey.eitri.Panel.desktop" >"$T/panel"
	cp "$T/main" "$a/cn.huntergrey.eitri.desktop"
	cp "$T/panel" "$a/cn.huntergrey.eitri.Panel.desktop"
	echo mine >"$i/scalable/apps/cn.huntergrey.eitri.svg"
	ln -sf "$T/panel" "$i/64x64/apps/cn.huntergrey.eitri.png"
	inst -- --uninstall
	expect_rc 0
	expect_count 'was left alone: it is not as this installer writes it' 4
	expect_eq "$(cat "$a/cn.huntergrey.eitri.desktop")" "$(cat "$T/main")" "the entry with another Exec line"
	expect_eq "$(cat "$a/cn.huntergrey.eitri.Panel.desktop")" "$(cat "$T/panel")" "the entry with another name"
	expect_eq "$(cat "$i/scalable/apps/cn.huntergrey.eitri.svg")" mine "the user's own icon"
	if [ ! -L "$i/64x64/apps/cn.huntergrey.eitri.png" ]; then fail "the link at an icon was removed"; fi
	expect_eq "$(find "$a" "$d/icons" ! -type d | wc -l)" 4 "the files left"
}

# An install and an upgrade put Eitri's entry and icon in place, and what the user had there is kept beside them under a new name.
TESTS="$TESTS t_own_upgrade_keeps_their_desktop_entry_and_icon"
t_own_upgrade_keeps_their_desktop_entry_and_icon() {
	d=$(data_of)
	e=$d/applications/cn.huntergrey.eitri.desktop
	p=$d/applications/cn.huntergrey.eitri.Page.desktop
	i=$d/icons/hicolor/48x48/apps/cn.huntergrey.eitri.png
	PRE_STUBS=$T/date
	mkdir -p "$PRE_STUBS" "${e%/*}" "${i%/*}"
	# shellcheck disable=SC2016 # expanded by the stub
	printf '#!/bin/sh\nPATH=/usr/bin:/bin\nif [ "$1" = +%%Y%%m%%d-%%H%%M%%S ]; then echo now; else exec date "$@"; fi\n' >"$PRE_STUBS/date"
	chmod 0755 "$PRE_STUBS/date"
	echo 'my entry' >"$e"
	echo 'my icon' >"$i"
	serve 1.0.0
	inst_net
	expect_rc 0
	expect_out "$e is not as this installer writes it, so it is moved to $e.bak-now rather than overwritten"
	expect_eq "$(cat "$e.bak-now")" 'my entry' "the entry an install found"
	expect_eq "$(cat "$i.bak-now")" 'my icon' "the icon an install found"
	if ! cmp -s "$i" "$PKG/icons/hicolor/48x48/apps/cn.huntergrey.eitri.png"; then fail "the icon was not installed"; fi
	cp "$e" "$T/entry"
	# Edited since, and a backup of the same second there already.
	echo 'X-Mine=1' >>"$e"
	echo linked >"$T/page"
	ln -sf "$T/page" "$p"
	serve 1.1.0 1.0.0
	plant_sidecar bbbbbbb
	inst_net
	expect_rc 0
	expect_eq "$(cat "$e.bak-now")" 'my entry' "the backup that was there"
	expect_eq "$(cat "$e.bak-now-"*)" "$(cat "$T/entry"; echo 'X-Mine=1')" "the edited entry"
	if ! cmp -s "$e" "$T/entry"; then fail "the entry was not put in place"; fi
	if [ ! -L "$p.bak-now" ] || [ -L "$p" ]; then fail "the user's link at an entry was not kept beside the new entry"; fi
	expect_eq "$(cat "$T/page")" linked "the file behind the link"
	# An untouched install says nothing of this and gets no backup.
	use_home "$T/home-untouched"
	serve 1.0.0
	inst_net
	expect_rc 0
	serve 1.1.0 1.0.0
	plant_sidecar bbbbbbb
	for args in --dry-run ''; do
		inst_net $args
		expect_rc 0
		expect_no_out 'as this installer writes it'
	done
	expect_eq "$(installed_version)" 1.1.0 "the version after an untouched upgrade"
	expect_eq "$(find "$TH" -name '*.bak-*')" '' "backups in an untouched install"
}

# An entry with an empty Exec= line, for its own or beside it, or whose last line lost its end, is an edited one: kept by an upgrade and an uninstall.
TESTS="$TESTS t_own_an_entry_with_an_emptied_line_is_theirs"
t_own_an_entry_with_an_emptied_line_is_theirs() {
	a=$(data_of)/applications
	main=$a/cn.huntergrey.eitri.desktop
	page=$a/cn.huntergrey.eitri.Page.desktop
	panel=$a/cn.huntergrey.eitri.Panel.desktop
	serve 1.0.0
	inst_net
	expect_rc 0
	{ cat "$panel"; echo 'Exec='; } >"$T/panel"
	sed 's|^Exec=.*|Exec=|' "$main" >"$T/main"
	printf %s "$(cat "$page")" >"$T/page"
	if cmp -s "$T/main" "$main" || cmp -s "$T/page" "$page"; then fail "an edit changed nothing"; fi
	cp "$T/main" "$main"
	cp "$T/page" "$page"
	cp "$T/panel" "$panel"
	serve 1.1.0 1.0.0
	plant_sidecar bbbbbbb
	inst_net
	expect_rc 0
	expect_count 'is not as this installer writes it, so it is moved to' 3
	if ! cmp -s "$T/main" "$main".bak-*; then fail "the entry with an empty Exec line was not kept by an upgrade"; fi
	if ! cmp -s "$T/page" "$page".bak-*; then fail "the entry without its last line end was not kept by an upgrade"; fi
	if ! cmp -s "$T/panel" "$panel".bak-*; then fail "the entry with a second, empty Exec line was not kept by an upgrade"; fi
	cp "$T/main" "$main"
	cp "$T/page" "$page"
	cp "$T/panel" "$panel"
	inst -- --uninstall
	expect_rc 0
	expect_count 'was left alone: it is not as this installer writes it' 3
	if ! cmp -s "$T/main" "$main"; then fail "the entry with an empty Exec line was not kept by an uninstall"; fi
	if ! cmp -s "$T/page" "$page"; then fail "the entry without its last line end was not kept by an uninstall"; fi
	if ! cmp -s "$T/panel" "$panel"; then fail "the entry with a second, empty Exec line was not kept by an uninstall"; fi
}

# A link at an entry or an icon is the user's though it leads to the very bytes the installer puts there.
TESTS="$TESTS t_own_a_link_to_the_same_bytes_is_kept"
t_own_a_link_to_the_same_bytes_is_kept() {
	d=$(data_of)
	serve 1.0.0
	inst_net
	expect_rc 0
	mkdir "$T/dotfiles"
	for at in applications/cn.huntergrey.eitri.desktop icons/hicolor/48x48/apps/cn.huntergrey.eitri.png; do
		mv "$d/$at" "$T/dotfiles/${at##*/}"
		ln -s "$T/dotfiles/${at##*/}" "$d/$at"
	done
	before=$(snap "$T/dotfiles")
	serve 1.1.0 1.0.0
	plant_sidecar bbbbbbb
	inst_net
	expect_rc 0
	for at in applications/cn.huntergrey.eitri.desktop icons/hicolor/48x48/apps/cn.huntergrey.eitri.png; do
		expect_eq "$(readlink "$d/$at".bak-*)" "$T/dotfiles/${at##*/}" "the user's link at $at"
		if [ -L "$d/$at" ]; then fail "$at was not installed"; fi
	done
	expect_eq "$(snap "$T/dotfiles")" "$before" "the files behind the links"
}

# --build-sidecar-into a directory with a LICENSE.md of its own: refused before anything is built, and not after an earlier build.
TESTS="$TESTS t_own_build_sidecar_into_keeps_their_licence"
t_own_build_sidecar_into_keeps_their_licence() {
	serve 1.0.0
	sc_setup_release 1.0.0 "$REV_A"
	mkdir "$T/project"
	echo mine >"$T/project/LICENSE.md"
	before=$(snap "$T/project")
	set -- --node "$NODE_FIXTURE_TARBALL" --verdandi-source "$(served 1.0.0)/verdandi-aaaaaaa-source.tar.gz"
	inst -- --build-sidecar-into "$T/project" "$@"
	expect_fail "a LICENSE.md of the user's"
	expect_out "$T/project/LICENSE.md is already there, and the build would replace it"
	expect_eq "$(snap "$T/project")" "$before" "the user's directory"
	for again in first second; do
		inst -- --build-sidecar-into "$T/sidecar-out" "$@"
		expect_rc 0 "$again build"
	done
}

# A sidecar build writes through no link: --build-sidecar-into refuses one, before anything is built and after an earlier build too,
# and the installer's own sidecar directory gets files in the place of links.
TESTS="$TESTS t_own_sidecar_builds_write_through_no_link"
t_own_sidecar_builds_write_through_no_link() {
	serve 1.0.0
	mkdir "$T/mine"
	for f in LICENSE.md NODE-LICENSE BUILD verdandi-claude-sidecar.rev; do echo mine >"$T/mine/$f"; done
	before=$(snap "$T/mine")
	r=$(data_of)/eitri/sidecar/aaaaaaa
	mkdir -p "$r"
	for f in LICENSE.md BUILD; do ln -s "$T/mine/$f" "$r/$f"; done
	sc_inst_net
	expect_rc 0
	expect_eq "$(snap "$T/mine")" "$before" "the files behind the links in a sidecar's directory"
	for f in LICENSE.md BUILD; do
		if [ -L "$r/$f" ] || [ ! -s "$r/$f" ]; then fail "$f of the sidecar was not written"; fi
	done
	sc_setup_release 1.0.0 "$REV_A"
	set -- --node "$NODE_FIXTURE_TARBALL" --verdandi-source "$(served 1.0.0)/verdandi-aaaaaaa-source.tar.gz"
	inst -- --build-sidecar-into "$T/sidecar-out" "$@"
	expect_rc 0
	for f in LICENSE.md NODE-LICENSE verdandi-claude-sidecar.rev; do
		mv "$T/sidecar-out/$f" "$T/held"
		ln -s "$T/mine/$f" "$T/sidecar-out/$f"
		inst -- --build-sidecar-into "$T/sidecar-out" "$@"
		expect_fail "a link at $f"
		expect_out "$T/sidecar-out/$f is a symlink, and the build would write through it"
		expect_no_out 'claude-agent-sdk'
		expect_eq "$(snap "$T/mine")" "$before" "the files behind the links, $f"
		rm "$T/sidecar-out/$f"
		mv "$T/held" "$T/sidecar-out/$f"
	done
}

TESTS="$TESTS t_own_upgrade_prunes_only_eitris_files"
t_own_upgrade_prunes_only_eitris_files() {
	for how in plain linked; do
		own_home "$how"
		serve 1.0.0
		inst_net
		expect_rc 0
		d=$(data_of)
		# The next release's own sidecar is there, so nothing is built.
		plant_sidecar bbbbbbb
		plant_sidecar 1234567
		plant_sidecar 7654321
		own_plant "$d/eitri/sidecar/1234567/notes" "$d/eitri/sidecar/1234567/$NL"
		serve 1.1.0 1.0.0
		inst_net
		expect_rc 0 "$how"
		expect_out 'removing the sidecar for verdandi 1234567: no installed Eitri uses it'
		expect_out "kept $d/eitri/sidecar/1234567: something in it is not Eitri's"
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after an upgrade, $how"
		expect_absent "$d/eitri/sidecar/1234567/verdandi-claude-sidecar"
		expect_absent "$d/eitri/sidecar/1234567/BUILD"
		expect_absent "$d/eitri/sidecar/7654321"
		expect_exec "$d/eitri/sidecar/bbbbbbb/verdandi-claude-sidecar"
	done
}

# ~/.local/share/eitri linked to a directory of another name, whose sidecar/ is the user's: as an uninstall does, an upgrade and
# a sidecar update remove and replace nothing in it.
TESTS="$TESTS t_own_nothing_is_pruned_behind_a_foreign_link"
t_own_nothing_is_pruned_behind_a_foreign_link() {
	own_home plain
	serve 1.0.0
	inst_net
	expect_rc 0
	d=$(data_of)
	plant_sidecar bbbbbbb
	mv "$d/eitri" "$T/store"
	ln -s "$T/store" "$d/eitri"
	mkdir -p "$T/store/sidecar/abcdef0"
	echo mine >"$T/store/sidecar/abcdef0/BUILD"
	before=$(snap "$T/store/sidecar")
	serve 1.1.0 1.0.0
	inst_net
	expect_rc 0
	expect_eq "$(installed_version)" 1.1.0 "the version after the upgrade"
	expect_out "$d/eitri leads to $T/store, not to a directory named eitri"
	expect_eq "$(snap "$T/store/sidecar")" "$before" "sidecar/ behind the link after an upgrade"
	upd_setup
	plant_update 0.2.8
	mkdir -p "$UPD_ROOT/updates/0.3.1"
	echo mine >"$UPD_ROOT/updates/0.3.1/BUILD"
	before=$(snap "$UPD_ROOT/updates/")
	mk_sidecar_release 0.3.1
	upd_update
	expect_fail "a directory of the version behind the link"
	expect_out "$UPD_ROOT/updates/0.3.1 is already there, and it may not be Eitri's"
	expect_eq "$(snap "$UPD_ROOT/updates/")" "$before" "updates/ after a refusal"
	mk_sidecar_release 0.3.2
	upd_update
	expect_rc 0
	expect_exec "$UPD_ROOT/updates/0.2.8/verdandi-claude-sidecar"
	expect_eq "$(cat "$UPD_ROOT/updates/0.3.1/BUILD")" mine "the user's directory after an update"
}

# A damaged copy of the version that is taken again: Eitri's files are replaced, and the user's stay where they were.
TESTS="$TESTS t_own_update_replaces_only_eitris_files"
t_own_update_replaces_only_eitris_files() {
	for how in plain linked term; do
		own_home "$how"
		upd_setup
		plant_update 0.3.1
		plant_update 0.2.8
		u=$UPD_ROOT/updates
		rm "$u/0.3.1/BUILD"
		mkdir -p "$u/.0.3.4.tmp.4242"
		echo half >"$u/.0.3.4.tmp.4242/verdandi-claude-sidecar"
		own_plant "$u/0.3.1/notes" "$u/0.3.1/.hidden" "$u/0.3.1/my dir/x" "$u/0.3.1/$NL"
		if [ "$how" != term ]; then
			own_plant "$u/0.2.8/notes" "$u/.0.3.4.tmp.4242/notes" "$u/.my.tmp.dir/x" "$u/.0.3.4.tmp.mine/x" \
				"$UPD_ROOT/.selected.tmp.dir/x" "$UPD_ROOT/.selected.tmp.4242/x" "$UPD_ROOT/.selected.tmp.mine.tmp.42" \
				"$u/0.2.8/.verdandi-claude-sidecar.tmp.mine.tmp.42" "$u/0.2.8.tmp.42/BUILD" "$u/0.2.8.tmp.42.aside/BUILD"
		fi
		mk_sidecar_release 0.3.1
		if [ "$how" = term ]; then
			# Stopped right after the new directory landed: what was set aside is settled on the way out.
			# shellcheck disable=SC2016 # expanded by the stub
			mk_mv_stub "$T/mvterm" ':' 'kill -TERM "$PPID"'
			upd_update --stubs "$T/mvterm"
			expect_fail "terminated after the directory landed"
		else
			upd_update
			expect_rc 0 "$how"
			expect_eq "$(cat "$UPD_ROOT/selected")" 'version=0.3.1' "selected, $how"
			expect_absent "$u/0.2.8/verdandi-claude-sidecar"
			expect_absent "$u/0.2.8/BUILD"
			expect_absent "$u/.0.3.4.tmp.4242/verdandi-claude-sidecar"
		fi
		expect_eq "$(own_mine)" "$OWN_WANT" "the user's files after an update, $how"
		expect_file "$u/0.3.1/notes"
		expect_file "$u/0.3.1/my dir/x"
		expect_file "$u/0.3.1/BUILD"
		expect_exec "$u/0.3.1/verdandi-claude-sidecar"
		expect_eq "$(find "$u" -name '.*.aside')" '' "what was set aside, $how"
	done
}

# A directory behind an `updates` the user linked, or a file at the version, is not replaced, and nothing is spent.
TESTS="$TESTS t_own_update_leaves_what_it_cannot_own"
t_own_update_leaves_what_it_cannot_own() {
	for how in linked file; do
		own_home plain
		upd_setup
		if [ "$how" = linked ]; then
			mkdir -p "$T/releases/0.3.1"
			echo mine >"$T/releases/0.3.1/LICENSE.md"
			ln -s "$T/releases" "$UPD_ROOT/updates"
		else
			mkdir -p "$UPD_ROOT/updates"
			echo mine >"$UPD_ROOT/updates/0.3.1"
		fi
		before=$(snap "$UPD_ROOT/updates/")
		mk_sidecar_release 0.3.1
		upd_update
		expect_fail "$how"
		expect_out "$UPD_ROOT/updates/0.3.1 is already there, and it may not be Eitri's"
		expect_no_out 'then building the sidecar'
		expect_eq "$(snap "$UPD_ROOT/updates/")" "$before" "updates/ after a refusal, $how"
		expect_absent "$UPD_ROOT/selected"
		rm -rf "$UPD_ROOT"
	done
}

# A directory that already has the temporary name an update would make fails the update, and keeps what is in it.
TESTS="$TESTS t_own_update_removes_no_directory_it_did_not_make"
t_own_update_removes_no_directory_it_did_not_make() {
	own_home plain
	upd_setup
	mv "$(data_of)/eitri" "$T/store"
	ln -s "$T/store" "$(data_of)/eitri"
	mk_sidecar_release 0.3.1
	mk_pid_stub "$T/pidstub" "plant '$UPD_ROOT/updates/.0.3.1.tmp.'\$PPID/BUILD"
	upd_update --stubs "$T/pidstub"
	expect_fail "a directory of the temporary name"
	expect_out "cannot create $UPD_ROOT/updates/.0.3.1.tmp."
	own_pid_kept "an update"
	expect_absent "$UPD_ROOT/selected"
}

# What other programs share stays where the data directory leads out of $HOME: empty directories and the icon cache.
TESTS="$TESTS t_own_shared_places_outside_home_stay"
t_own_shared_places_outside_home_stay() {
	own_home linked
	mkdir -p "$OWN_REAL/icons/hicolor/22x22/apps" "$OWN_REAL/icons/hicolor/48x48/apps" "$OWN_REAL/licenses" \
		"$OWN_REAL/gnome-shell/extensions"
	echo cache >"$OWN_REAL/icons/hicolor/icon-theme.cache"
	serve 1.0.0
	inst_net
	expect_rc 0
	: >"$S/logs/icon-cache.log"
	inst -- --uninstall
	expect_rc 0
	for kept in icons/hicolor/22x22/apps icons/hicolor/48x48/apps licenses gnome-shell/extensions; do expect_dir "$OWN_REAL/$kept"; done
	expect_eq "$(cat "$OWN_REAL/icons/hicolor/icon-theme.cache")" cache "the icon cache"
	expect_eq "$(cat "$S/logs/icon-cache.log")" '' "the icon cache tool's runs in the uninstall"
	expect_absent "$OWN_REAL/icons/hicolor/48x48/apps/cn.huntergrey.eitri.png"
	expect_absent "$OWN_REAL/licenses/eitri"
	# The same with a data directory plainly outside, and nothing of Eitri's in it but an empty directory.
	mkdir -p "$OWN_REAL/eitri/sidecar"
	before=$(snap "$OWN_REAL")
	inst --set "XDG_DATA_HOME=$OWN_REAL" -- --uninstall
	expect_rc 0
	expect_eq "$(snap "$OWN_REAL")" "$before" "a data directory outside HOME with nothing of Eitri's"
}

# With nothing of Eitri's to remove, an uninstall tidies nothing of other programs' either.
TESTS="$TESTS t_own_nothing_removed_nothing_tidied"
t_own_nothing_removed_nothing_tidied() {
	d=$(data_of)
	mkdir -p "$d/icons/hicolor/22x22/apps" "$d/licenses" "$d/gnome-shell/extensions"
	echo cache >"$d/icons/hicolor/icon-theme.cache"
	before=$(snap "$d")
	inst -- --uninstall
	expect_rc 0
	expect_out 'nothing to remove'
	expect_eq "$(snap "$d")" "$before" "the data directory after an uninstall that found nothing"
	# After a real one the cache goes when it is the last thing there, however this shell's ls quotes names.
	serve 1.0.0
	inst_net
	expect_rc 0
	inst --set QUOTING_STYLE=c -- --uninstall
	expect_rc 0
	expect_absent "$d/icons"
}

# ~/.local/share/eitri linked to a directory of another name: a version directory in its nvim/ is not replaced.
TESTS="$TESTS t_own_private_nvim_behind_a_foreign_link"
t_own_private_nvim_behind_a_foreign_link() {
	serve 1.0.0
	PRE_STUBS=$(old_nvim_stubs)
	own_home plain
	mkdir -p "$TH/.config/nvim/$NVIM_FIXTURE_VERSION" "$(data_of)"
	echo mine >"$TH/.config/nvim/$NVIM_FIXTURE_VERSION/init.lua"
	ln -s "$TH/.config" "$(data_of)/eitri"
	nv_inst_net --with-nvim
	expect_rc 0
	expect_out "is really in $TH/.config/nvim, which is not Eitri's, so it was not replaced"
	expect_eq "$(cat "$TH/.config/nvim/$NVIM_FIXTURE_VERSION/init.lua")" mine "the user's own directory"
	# Through a linked data directory a broken copy is replaced as before.
	own_home linked
	mkdir -p "$(data_of)/eitri/nvim/$NVIM_FIXTURE_VERSION"
	nv_inst_net --with-nvim
	expect_rc 0
	expect_exec "$(nvim_private_bin "$NVIM_FIXTURE_VERSION")"
}

# What stands at a private nvim's version is replaced only when it is a directory, and in a directory of Eitri's; what stands at
# the temporary name it is moved in by never is.
TESTS="$TESTS t_own_private_nvim_replaces_only_a_directory"
t_own_private_nvim_replaces_only_a_directory() {
	serve 1.0.0
	PRE_STUBS=$(old_nvim_stubs)
	for what in file link temporary temporary-folder foreign; do
		use_home "$T/home-$what"
		n=$(data_of)/eitri/nvim
		at=$n/$NVIM_FIXTURE_VERSION
		mkdir -p "$(data_of)"
		case $what in
		file)
			mkdir -p "$n"
			echo mine >"$at"
			;;
		link)
			mkdir -p "$n" "$T/my-nvim"
			ln -s "$T/my-nvim" "$at"
			;;
		temporary) mk_pid_stub "$PRE_STUBS" "plant '$at.tmp.'\$PPID" ;;
		temporary-folder) mk_pid_stub "$PRE_STUBS" "plant '$at.tmp.'\$PPID/notes" ;;
		foreign)
			mkdir -p "$TH/.config/nvim"
			ln -s "$TH/.config" "$(data_of)/eitri"
			mk_pid_stub "$PRE_STUBS" "plant '$TH/.config/nvim/$NVIM_FIXTURE_VERSION.tmp.'\$PPID/init.lua"
			;;
		esac
		nv_inst_net --with-nvim
		expect_rc 0 "$what"
		expect_out "so it was not replaced: move it away yourself"
		case $what in
		file) expect_eq "$(cat "$at")" mine "the user's file at the version" ;;
		link) if [ ! -L "$at" ]; then fail "the user's link at the version was replaced"; fi ;;
		*)
			own_pid_kept "$what"
			expect_absent "$at"
			;;
		esac
	done
}

# The end of a run removes the temporary names that run wrote, so none behind a link it left alone.
TESTS="$TESTS t_own_exit_removes_only_what_the_run_wrote"
t_own_exit_removes_only_what_the_run_wrote() {
	serve 1.0.0
	d=$(data_of)
	mkdir -p "$d/eitri" "$d/gnome-shell/extensions" "$T/checkout" "$T/extension"
	ln -s "$T/checkout" "$d/eitri/eitri.nvim"
	ln -s "$T/extension" "$d/gnome-shell/extensions/$EXT_ID"
	mk_pid_stub "$T/pidstub" "
		plant '$T/checkout/lua/eitri/.init.lua.tmp.'\$PPID
		plant '$T/checkout/plugin/.eitri.lua.tmp.'\$PPID
		plant '$T/extension/.extension.js.tmp.'\$PPID"
	PRE_STUBS=$T/pidstub
	inst_net
	expect_rc 0
	own_pid_kept "an install"
	# A run that fails while it writes leaves none of its own.
	PRE_STUBS=
	rm "$d/eitri/eitri.nvim"
	chmod 0555 "$d/icons/hicolor/512x512/apps"
	serve 1.1.0 1.0.0
	plant_sidecar bbbbbbb
	inst_net
	chmod 0755 "$d/icons/hicolor/512x512/apps"
	expect_fail "an icon directory that cannot be written"
	expect_eq "$(find "$TH" -name '*.tmp.*')" '' "temporary files after a failed run"
}

# One size directory linked out of $HOME, or the cache file itself.
TESTS="$TESTS t_own_links_among_the_icons"
t_own_links_among_the_icons() {
	serve 1.0.0
	inst_net
	expect_rc 0
	h=$(data_of)/icons/hicolor
	mkdir -p "$T/disk/48x48"
	mv "$h/48x48/apps" "$T/disk/48x48/apps"
	rmdir "$h/48x48"
	ln -s "$T/disk/48x48" "$h/48x48"
	inst -- --uninstall
	expect_rc 0
	expect_dir "$T/disk/48x48/apps"
	expect_absent "$T/disk/48x48/apps/cn.huntergrey.eitri.png"
	if [ ! -L "$h/48x48" ]; then fail "the linked size directory was removed"; fi
	expect_absent "$h/64x64"
	rm "$h/48x48"
	inst_net
	expect_rc 0
	echo cache >"$T/disk/icon-theme.cache"
	ln -s "$T/disk/icon-theme.cache" "$h/icon-theme.cache"
	: >"$S/logs/icon-cache.log"
	inst -- --uninstall
	expect_rc 0
	if [ ! -L "$h/icon-theme.cache" ]; then fail "the linked icon cache was removed"; fi
	expect_eq "$(cat "$T/disk/icon-theme.cache")" cache "the icon cache behind the link"
	expect_eq "$(cat "$S/logs/icon-cache.log")" '' "the icon cache tool's runs in the uninstall"
}

# A run that fails removes a ~/.local/lib it made, and only that.
TESTS="$TESTS t_own_failed_run_leaves_an_empty_lib"
t_own_failed_run_leaves_an_empty_lib() {
	serve 1.0.0
	printf 'corrupted\n' >>"$(served 1.0.0)/verdandi-aaaaaaa-source.tar.gz"
	sc_inst_net
	expect_fail "a corrupted Verdandi source"
	expect_absent "$TH/.local/lib"
	mkdir "$TH/.local/lib"
	sc_inst_net
	expect_fail "a corrupted Verdandi source, with a ~/.local/lib"
	expect_dir "$TH/.local/lib"
	expect_absent "$TH/.local/lib/eitri.new"
}

# <cache>/eitri/sidecar-build linked to another disk: a directory already there under the build's name is not removed.
TESTS="$TESTS t_own_linked_build_directory"
t_own_linked_build_directory() {
	serve 1.0.0
	mkdir -p "$T/big/aaaaaaa" "$TH/.cache/eitri"
	chmod 0700 "$TH/.cache" "$TH/.cache/eitri"
	echo mine >"$T/big/aaaaaaa/keep"
	ln -s "$T/big" "$TH/.cache/eitri/sidecar-build"
	before=$(snap "$T/big")
	sc_inst_net
	expect_fail "a directory of the build's name behind the link"
	expect_out "$TH/.cache/eitri/sidecar-build is a symlink, and $TH/.cache/eitri/sidecar-build/aaaaaaa is already there"
	expect_eq "$(snap "$T/big")" "$before" "the directory behind the link"
	expect_absent "$TH/.local/lib/eitri"
	# With nothing there, the link is used as before, and this run's own scratch goes.
	rm -rf "$T/big/aaaaaaa"
	sc_inst_net
	expect_rc 0
	expect_exec "$(data_of)/eitri/sidecar/aaaaaaa/verdandi-claude-sidecar"
	expect_eq "$(find "$T/big" -mindepth 1)" '' "the build's scratch behind the link"
}

TESTS="$TESTS t_own_dry_run_says_what_stays"
t_own_dry_run_says_what_stays() {
	populate
	before=$(snap "$TH")
	inst -- --uninstall --dry-run
	expect_rc 0
	expect_out "would remove Eitri's own files from $(data_of)/licenses/eitri, and the directory unless something else is in it"
	expect_out "would run: 'rm' '-rf' '--' '$(data_of)/eitri/nvim/0.11.4'"
	expect_eq "$(snap "$TH")" "$before" "the home after a dry-run uninstall"
}
