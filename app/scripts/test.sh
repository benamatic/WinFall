#!/bin/sh
# Run the Swift test suite.
#
# With full Xcode, plain `swift test` works. With Command Line Tools only,
# SwiftPM cannot locate swift-testing's Testing.framework for the test runner
# it synthesises, so plain `swift test` builds but runs zero tests. Passing the
# framework path to every target fixes that. Extra arguments go to swift test
# (for example: scripts/test.sh --filter ParserTests).
set -eu
cd "$(dirname "$0")/.."
CLT_FW=/Library/Developer/CommandLineTools/Library/Developer/Frameworks
if [ -d "$CLT_FW/Testing.framework" ] && ! xcrun --show-sdk-platform-path >/dev/null 2>&1; then
  exec swift test \
    -Xswiftc -F -Xswiftc "$CLT_FW" \
    -Xlinker -rpath -Xlinker "$CLT_FW" \
    "$@"
fi
exec swift test "$@"
