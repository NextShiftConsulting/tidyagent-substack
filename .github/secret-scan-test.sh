#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Tests secret-scan.sh in temporary repositories.
# The fake key is built here, so that this file does not contain one.

set -u
HERE=$(cd "$(dirname "$0")" && pwd)
SCAN=$HERE/secret-scan.sh
WORKFLOW=$HERE/workflows/secret-scan.yml
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
KEY="id = \"AKIA$(printf 'QZ7XKJ2P%s' W5VM3TRB)\""
FAILED=0

save() { git add -A && git commit -qm "$1"; }

fresh() {
    cd "$WORK" && rm -rf repo && git init -q -b main repo && cd repo || exit 1
    git config core.hooksPath /dev/null
    git config user.name test
    git config user.email test@example.invalid
    echo base > base.txt
    save base
    BASE=$(git rev-parse HEAD)
}

# add_then_remove: a key that only the history shows
add_then_remove() {
    echo "$KEY" > a.txt
    save key
    git rm -q a.txt
    save clean
}

report() {
    if [ "$2" = ok ]; then echo "ok   $1"; else echo "FAIL $1: $2"; FAILED=1; fi
}

# expect RESULT NAME ARGUMENT...: RESULT is found, clean or unfinished.
expect() {
    local want=$1 name=$2 output code got=unknown
    shift 2
    output=$(bash "$SCAN" "$@" 2>&1)
    code=$?
    case $code in
        0) got=clean ;;
        1) grep -q 'The scan did not finish' <<< "$output" && got=unfinished ;;
        9) grep -q 'leaks found: [1-9]' <<< "$output" && got=found ;;
    esac
    if grep -q W5VM3TRB <<< "$output"; then
        report "$name" 'the scan printed the key'
    elif [ "$got" = "$want" ]; then
        report "$name" ok
    else
        report "$name" "$got (exit $code), want $want"
    fi
}

fresh
echo clean > a.txt
save clean
expect clean 'clean files' files .
expect clean 'clean commits' commits "$BASE..HEAD"

for FILE in a.txt a.svg a.gltf a.bin a.pdf vendor/github.com/a.go node_modules/a.js my-gitleaks.toml; do
    fresh
    mkdir -p "$(dirname "$FILE")"
    echo "$KEY" > "$FILE"
    expect found "$FILE: files" files .
    save key
    expect found "$FILE: commits" commits "$BASE..HEAD"
done

fresh
echo "$KEY # gitleaks:allow" > a.txt
expect found 'an allow comment: files' files .
save key
expect found 'an allow comment: commits' commits "$BASE..HEAD"

fresh
printf '[allowlist]\npaths = [".*"]\n' > .gitleaks.toml
echo "$KEY" > a.txt
expect found 'a settings file in the repository' files .

fresh
add_then_remove
expect clean 'added, then removed: files' files .
expect found 'added, then removed: commits' commits "$BASE..HEAD"
expect found 'added, then removed: push' push "$BASE" HEAD
expect found 'added, then removed: history' history

fresh
add_then_remove
AFTER=$(git rev-parse HEAD)
echo more > b.txt
save more
expect clean 'a later push does not repeat an old finding' push "$AFTER" HEAD
expect found 'a push of a new branch' push 0000000000000000000000000000000000000000 HEAD
expect found 'a forced push' push 0123456789012345678901234567890123456789 HEAD

fresh
git switch -qc other
add_then_remove
git switch -q main
expect found 'history of another branch' history

fresh
echo '*.txt binary' > .gitattributes
add_then_remove
expect found 'a file marked binary' commits "$BASE..HEAD"

# merge_with TEXT-ON-MAIN: main and change both edit one file
merge_with() {
    fresh
    git switch -qc change
    echo change > shared.txt
    save change
    git switch -q main
    echo "$1" > "$2"
    save main
    MAIN=$(git rev-parse HEAD)
    git switch -q change
    git merge -q --no-commit main > /dev/null 2>&1
    echo "$KEY" > "$3"
    save merge
    echo clean > "$3"
    save clean
}
merge_with main other.txt evil.txt
expect found 'a key that only a merge added' commits "$MAIN..HEAD"
merge_with main shared.txt shared.txt
expect found 'a key in a resolved conflict' commits "$MAIN..HEAD"

fresh
add_then_remove
git clone -q --depth 1 "file://$WORK/repo" "$WORK/repo/short" 2> /dev/null
cd short || exit 1
expect unfinished 'a history that is cut short' commits 'HEAD'

fresh
expect unfinished 'a folder that does not exist' files "$WORK/missing"
expect unfinished 'a commit range that does not exist' commits 'missing..HEAD'
echo 'no list here' > "$WORK/rules"
GITLEAKS_RULES=$WORK/rules expect unfinished 'rules without a skip list' files .
{ cat "$GITLEAKS_RULES"; printf '\n[[allowlists]]\npaths = [".*"]\n'; } > "$WORK/rules"
GITLEAKS_RULES=$WORK/rules expect unfinished 'rules with a second skip list' files .

# The workflow must verify both downloads, in one step, before it uses them.
CHECK=$(grep -nE '^ +printf .*"\$GITLEAKS_SHA256" gitleaks\.tgz "\$GITLEAKS_RULES_SHA256" rules\.toml \| sha256sum --check --strict$' "$WORKFLOW" | cut -d: -f1)
USES=$(grep -nE 'tar -x' "$WORKFLOW" | cut -d: -f1 | head -1)
PINS=$(grep -cE '^ +GITLEAKS(_RULES)?_SHA256: "[0-9a-f]{64}"$' "$WORKFLOW")
if [ -n "$CHECK" ] && [ -n "$USES" ] && [ "$CHECK" -lt "$USES" ] && [ "$PINS" -eq 2 ]; then
    report 'the workflow verifies its downloads' ok
else
    report 'the workflow verifies its downloads' 'a check or a pinned hash is missing'
fi

exit $FAILED
