"""The part of the npm package that finds the native library for a system.

NAPI-RS writes `bindings/node/native.js` for every system it knows, also for
those this project publishes nothing for: on FreeBSD, say, it asks for the
package `document-svg-freebsd-x64`. That name is free on npm, so anybody could
publish a package there and have it loaded wherever it gets installed. The released loader therefore asks only for the packages
of this project; the other names become files that are never there, so the
error on such a system stays an error.
"""
import re

NAMES = re.compile(r"""(['"])document-svg-([a-z0-9-]+)((?:/package\.json)?\1)""")


def published_only(source, tags):
    """`source` without the names of packages that are not published."""
    return NAMES.sub(lambda match: match[0] if match[2] in tags
                     else f'{match[1]}./no-build-for/{match[2]}{match[3]}', source)


def unpublished_names(source, tags):
    """Names outside this project that a loader would ask for."""
    return sorted({'document-svg-' + match[2] for match in NAMES.finditer(source) if match[2] not in tags})
