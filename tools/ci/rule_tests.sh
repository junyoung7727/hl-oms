#!/usr/bin/env bash
# rule_tests.sh <dir with vmalert-prod and vmalert-tool-prod>: every metric
# rule file parses, has a test file of its name, and passes it. The files
# run at the same time.
set -euo pipefail
bin="$(realpath "$1")"
cd "$(dirname "$0")/../../deploy/observability/vmalert"

pids=()
for rules in metrics/*.rules.json; do
	test="tests/$(basename "$rules" .rules.json).test.json"
	if [ ! -f "$test" ]; then
		echo "$rules has no $test" >&2
		exit 1
	fi
	if ! out="$("$bin/vmalert-prod" -dryRun -rule="$rules" 2>&1)"; then
		echo "$out" >&2
		exit 1
	fi
	"$bin/vmalert-tool-prod" unittest --files "$test" &
	pids+=($!)
done
status=0
for p in "${pids[@]}"; do
	wait "$p" || status=1
done
exit "$status"
