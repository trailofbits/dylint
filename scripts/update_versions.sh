#! /bin/bash

# set -x
set -euo pipefail

if [[ $# -ne 1 ]]; then
    echo "$0: expect one argument: version" >&2
    exit 1
fi

VERSION="version = \"$1\""

SCRIPTS="$(dirname "$(realpath "$0")")"
WORKSPACE="$(realpath "$SCRIPTS"/..)"

cd "$WORKSPACE"

if ! scripts/check_changelog.sh refs/tags/v"$1"; then
    echo "$0: Please update CHANGELOG.md." >&2
    exit 1
fi

find . -path ./submodules -prune -o -name Cargo.toml -print |
grep -vw fixtures |
grep -vw template |
xargs -n 1 sed -i "{
s/^version = \"[^\"]*\"$/$VERSION/
}"

REQ="${VERSION/\"/\"=}"

find . -path ./submodules -prune -o -name Cargo.toml -exec sed -i "/^dylint/{
s/^\(.*\)\<version = \"[^\"]*\"\(.*\)$/\1$REQ\2/
}" {} \;

# smoelius: `template` must be handled specially because it does not use the `version = "..."`
# syntax.
# smoelius: Disable updating the `template` for now. It's `dylint_linting` and `dylint_testing`
# versions no longer include a patch version. The next `sed` command breaks that.
# sed -i "s/^\(dylint_[^ ]*\) = \"[^\"]*\"$/\1 = \"$1\"/" internal/template/Cargo.toml

scripts/update_lockfiles.sh
