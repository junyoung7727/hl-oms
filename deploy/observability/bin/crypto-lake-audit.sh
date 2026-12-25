#!/bin/sh
# crypto-lake-audit.sh <venue>: the daily lake audit of one venue, run by
# crypto-lake-audit@.service under the daily-job lock
# (docs/runbook.md 11.4).
#
# 1. md-lake verify for each of the 9 UTC dates from yesterday back that has
#    a sealed L0 file and no verify result, no verify stamp, a stamp later
#    than now, or a sealed file whose status changed after the stamp.
# 2. The qdp auditor, which reads those results.
# 3. The qdp value check: downloads Bybit's public trade files of the dates
#    not checked yet and compares lake_house with them.
#    The auditor sees form and order only: it missed 73,343 trades of
#    2026-12-20 that were in no gap row either.
# 4. The five data-quality SLIs of the dates not measured yet, which read the
#    result of 3 (qdp docs/crypto/design.md 5.1).
#
# Exit: 2 = usage refused (an empty setting, or no qdp checkout); else the
# auditor's status when it is not 0; else 5 when a verify failed; else 6 when
# the value check found a difference or could not run; else 7 when an SLI was
# not measured or not sent; else 0. A low SLI is no failure.
# Needs GNU find and date, and curl.
#
# The results of the two DAG tasks, verify_raw and audit_tables, go to the
# loopback VictoriaMetrics (md-lake task); one that is not taken
# does not change the exit status.

venue=$1

need() {
	if [ -z "$2" ]; then
		echo "crypto-lake-audit: $1 is empty" >&2
		exit 2
	fi
}
need venue "$venue"
need LAKE "$LAKE"
need STATE_DIRECTORY "$STATE_DIRECTORY"
need QDP_CHECKOUT "$QDP_CHECKOUT"
need UV "$UV"
need MD_LAKE "$MD_LAKE"

root="$LAKE/crypto/l0/venue=$venue"
now=$(date -u +%s) || exit 2
verify_failed=
verified=0
results=

# Records task $1: state $2, value $3, seconds since the time $4.
task() {
	"$MD_LAKE" task --venue "$venue" --vm 127.0.0.1:8428 --task "$1" --result "$2" --value "$3" --seconds "$(($(date -u +%s) - $4))" ||
		echo "crypto-lake-audit: the result of $1 is not recorded" >&2
}

# Prints the first sealed file of date $1 (more find arguments in $2...);
# fails when find fails.
sealed() {
	on=$1
	shift
	find "$root" -path "*/date=$on/*.qraw.zst" -type f "$@" -print -quit
}

i=1
while [ "$i" -le 9 ]; do
	d=$(date -u -d "@$((now - i * 86400))" +%Y-%m-%d) || exit 2
	i=$((i + 1))
	[ -d "$root" ] || continue
	if ! first=$(sealed "$d"); then
		echo "crypto-lake-audit: cannot list the sealed files of $venue $d" >&2
		verify_failed=1
		continue
	fi
	[ -n "$first" ] || continue
	result="$LAKE/crypto/l0/_verify/venue=$venue/date=$d.json"
	results="$results $result"
	stamp="$STATE_DIRECTORY/verify-$venue-$d.stamp"
	if [ -e "$result" ] && [ -e "$stamp" ]; then
		# A stamp later than now (the clock was set back after the touch)
		# would hide the files sealed since: such a stamp counts as missing.
		future=$(find "$stamp" -newermt "@$now" -print) || future=1
		if [ -z "$future" ]; then
			# A rename changes a file's ctime, not its mtime: -cnewer compares
			# the ctime with the stamp's mtime (the touch below).
			if ! changed=$(sealed "$d" -cnewer "$stamp"); then
				echo "crypto-lake-audit: cannot list the sealed files of $venue $d" >&2
				verify_failed=1
				continue
			fi
			[ -n "$changed" ] || continue
		fi
	fi
	# The stamp is taken before verify lists the files: a file sealed while
	# verify runs is newer than the stamp, so the next run verifies again.
	if ! touch "$stamp.new"; then
		echo "crypto-lake-audit: cannot write $stamp.new" >&2
		verify_failed=1
		continue
	fi
	sleep 1
	if "$MD_LAKE" verify --venue "$venue" --lake "$LAKE" --date "$d" --json >/dev/null; then
		verified=$((verified + 1))
		# mv keeps the mtime of the touch.
		if ! mv -f "$stamp.new" "$stamp"; then
			echo "crypto-lake-audit: cannot write $stamp" >&2
			verify_failed=1
		fi
	else
		echo "crypto-lake-audit: md-lake verify failed for $venue $d; the old stamp stays" >&2
		rm -f "$stamp.new"
		verify_failed=1
	fi
done

# verify exits 0 when it finds damage: the task fails then, the exit code is
# the auditor's (its own finding).
# shellcheck disable=SC2086
damaged=$([ -z "$results" ] || grep -lE '"framing_errors":[1-9]|"error":"' $results)
[ -z "$damaged" ] || echo "crypto-lake-audit: damaged files in: $damaged" >&2
if [ -n "$verify_failed" ] || [ -n "$damaged" ]; then
	task verify_raw fail 0 "$now"
else
	task verify_raw ok "$verified" "$now"
fi

audit_start=$(date -u +%s) || audit_start=$now
if ! cd "$QDP_CHECKOUT"; then
	task audit_tables fail 0 "$audit_start"
	echo "crypto-lake-audit: no qdp checkout at $QDP_CHECKOUT" >&2
	exit 2
fi
"$UV" run --no-sync python -m quant_data.crypto audit --lake "$LAKE" --venue "$venue" --state "$STATE_DIRECTORY/audit-$venue.json" --vm-url http://127.0.0.1:8428
status=$?
if [ "$status" -ne 0 ]; then
	task audit_tables fail 0 "$audit_start"
else
	task audit_tables ok 0 "$audit_start"
fi

# The value check runs also after a failed audit: a date the auditor calls
# fail stays so for days. Its result is in the exit status and the journal.
values() {
	"$UV" run --no-sync python -m quant_data.crypto values --lake "$LAKE" --venue "$venue" --state "$STATE_DIRECTORY/values-$venue.json" "$@"
}
values_failed=
files="$STATE_DIRECTORY/venue-files"
rm -rf "$files"
if mkdir "$files" && wanted=$(values --wanted); then
	for url in $wanted; do
		# A file that does not come is missing below: values says so, and
		# fails only when its date is more than 3 days old.
		file="$files/${url##*/}"
		curl -fsS --proto =https --retry 3 --max-time 900 -o "$file.part" "$url" && mv "$file.part" "$file"
	done
	values --files "$files" || values_failed=1
else
	echo "crypto-lake-audit: the value check could not start" >&2
	values_failed=1
fi
rm -rf "$files"

sli_failed=
"$UV" run --no-sync python -m quant_data.crypto sli --lake "$LAKE" --venue "$venue" --state "$STATE_DIRECTORY/sli-$venue.json" --values-state "$STATE_DIRECTORY/values-$venue.json" --vm-url http://127.0.0.1:8428 || sli_failed=1

[ "$status" -eq 0 ] || exit "$status"
if [ -n "$verify_failed" ]; then
	exit 5
fi
if [ -n "$values_failed" ]; then
	exit 6
fi
if [ -n "$sli_failed" ]; then
	exit 7
fi
exit 0
