#!/usr/bin/env bash
# Prints the body of one version's `## [<version>]` section from a
# changelog, up to the next level-two heading.
#
# Usage: changelog-section.sh <CHANGELOG.md> <version>
# Exits 1 when the changelog has no section for <version>.
set -euo pipefail

changelog=$1
version=$2

awk -v heading="## [${version}]" -v version="$version" -v changelog="$changelog" '
    /^## / {
        if (found) exit
        if (index($0, heading) == 1) { found = 1; next }
    }
    found { print }
    END {
        if (!found) {
            print "No changelog section for " version " in " changelog > "/dev/stderr"
            exit 1
        }
    }
' "$changelog"
