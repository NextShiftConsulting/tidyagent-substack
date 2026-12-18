#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Searches for secrets with gitleaks. Never prints a secret.
#
#   secret-scan.sh files FOLDER        the files as they are now
#   secret-scan.sh commits RANGE       every commit in the range
#   secret-scan.sh push BEFORE AFTER   the commits of a push to a branch
#   secret-scan.sh history             every commit of every branch and tag
#
# Exit code 9 means that it found one. Any other code but 0 is an error.
# GITLEAKS is the program, and GITLEAKS_RULES is its default rules file.
#
# It does not find a secret that is split into parts, in a Git LFS object, or
# inside an archive, a PDF or another binary format in "files" mode.

set -u
GITLEAKS=${GITLEAKS:-gitleaks}
WORK=$(mktemp -d) || exit 1
trap 'rm -rf "$WORK"' EXIT

fail() {
    echo "The scan did not finish: $1"
    exit 1
}

# The default rules skip many files without a message, for example .svg, .pdf,
# .gltf, vendor/ and node_modules/. Skip only lock files, which hold hashes,
# and .git, which is Git's own data, not a file of the project. Stop if the rules have a
# second list, so that a later version cannot bring the old one back.
LOCK_FILES="    '''(?:^|/)(?:\\.git/|(?:Cargo\\.lock|go\\.sum|yarn\\.lock|package-lock\\.json|pnpm-lock\\.yaml)$)''',"
LOCK_FILES=$LOCK_FILES awk '
    /^\[/ { table = $1; if (table == "[[allowlists]]" || (table == "[allowlist]" && seen++)) extra = 1 }
    table == "[allowlist]" && !done && /^paths = \[$/ { print; print ENVIRON["LOCK_FILES"]; skip = 1; next }
    skip && /^\]$/ { skip = 0; done = 1 }
    !skip { print }
    END { if (!done || extra) exit 1 }
' "${GITLEAKS_RULES:?is not set}" > "$WORK/rules.toml" || fail 'cannot read the rules'

# A comment in a file must not switch the search off for a line.
OPTIONS=(--redact --no-banner --no-color --exit-code 9 --ignore-gitleaks-allow --config "$WORK/rules.toml")

# run ARGUMENT...: gitleaks can report an error and still exit with 0, for
# example if git fails. So an error in its output is a failure too.
run() {
    local output code
    output=$("$GITLEAKS" "$@" "${OPTIONS[@]}" 2>&1)
    code=$?
    printf '%s\n' "$output"
    if [ "$code" -eq 0 ] && grep -qE '(^| )(ERR|FTL) ' <<< "$output"; then
        fail 'gitleaks reported an error'
    fi
    return "$code"
}

# -m compares a merge with each parent, because gitleaks cannot read a
# combined comparison. --text also searches files that are marked binary.
commits() {
    local messages found=0
    [ "$(git rev-parse --is-shallow-repository)" = false ] || fail 'some commits are not here'
    # $1 can be several options, so it is not quoted.
    # shellcheck disable=SC2086
    messages=$(git log --format='%H%n%B' $1) || fail 'cannot read the commit messages'
    run git . --log-opts="-m --text $1" || found=$?
    [ "$found" -eq 0 ] || [ "$found" -eq 9 ] || return "$found"
    # A commit message can hold a secret too.
    run stdin <<< "$messages" || { [ $? -eq 9 ] && found=9 || return 1; }
    return "$found"
}

case "${1:-} $#" in
    'files 2')
        [ -d "$2" ] || fail 'there is no such folder'
        run dir "$2"
        ;;
    'commits 2') commits "$2" ;;
    'push 3')
        # A new branch has no "before". After a forced push, "before" is not
        # part of the branch. Search everything in both cases.
        if git merge-base --is-ancestor "$2" "$3" 2> /dev/null; then
            commits "$2..$3"
        else
            commits '--all --full-history'
        fi
        ;;
    'history 1') commits '--all --full-history' ;;
    *) echo 'usage: secret-scan.sh files FOLDER | commits RANGE | push BEFORE AFTER | history'; exit 2 ;;
esac
