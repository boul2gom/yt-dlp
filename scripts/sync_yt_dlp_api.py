# /// script
# requires-python = ">=3.10"
# dependencies = ["yt-dlp"]
# ///
"""Writes what the latest yt-dlp offers to tests/fixtures/json/yt-dlp-api.json, and prints its version.

Run it with: uv run --refresh scripts/sync_yt_dlp_api.py
The tests of tests/unit/yt_dlp_api.rs compare this file with the code of the crate.
"""

import inspect
import json
import re
from pathlib import Path

from yt_dlp.extractor.common import InfoExtractor
from yt_dlp.extractor.youtube._base import INNERTUBE_CLIENTS
from yt_dlp.options import create_parser
from yt_dlp.version import __version__

OUTPUT = Path(__file__).parent.parent / "tests/fixtures/json/yt-dlp-api.json"

# One known name per list: if it is missing, yt-dlp changed and this script reads it wrong
EXPECTED = {
    "options": "--dump-single-json",
    "youtube_clients": "web",
    "video": "title",
    "formats": "format_id",
    "formats.fragments": "url",
    "formats.hls_aes": "key",
    "formats.downloader_options": "http_chunk_size",
    "thumbnails": "url",
    "subtitles": "url",
    "comments": "author",
    "chapters": "start_time",
    "heatmap": "value",
}


def read_options():
    parser = create_parser()
    groups = [parser, *parser.option_groups]
    return {name for group in groups for option in group.option_list for name in option._long_opts}


def read_fields(doc):
    """Reads the "name:  description" lines, and the "* name  description" lists below some of them.

    A deeper list describes a field of a field: it is named "formats.fragments", for example.
    """
    fields = {"video": set()}
    section = owner = None
    for line in doc.splitlines():
        if name := re.match(r"([a-z]\w*):\s", line):
            section, owner, indent = name[1], None, None
            fields["video"].add(section)
        elif bullet := re.match(r'( +)\* "?([a-z]\w*)(?:"|  |$| (?=[A-Z(]))', line):
            if section is None:
                continue
            indent = indent or len(bullet[1])
            if len(bullet[1]) == indent:
                owner = bullet[2]
                fields.setdefault(section, set()).add(owner)
            else:
                fields.setdefault(f"{section}.{owner}" if owner else section, set()).add(bullet[2])
        elif line and not line[0].isspace():
            section = None
        elif section and indent and line.strip() and len(line) - len(line.lstrip()) <= indent:
            # A sentence between two lists, e.g. "RTMP formats can also have these additional fields"
            owner = None
    return fields


def main():
    fields = read_fields(inspect.cleandoc(InfoExtractor.__doc__))
    lists = {"options": read_options(), "youtube_clients": set(INNERTUBE_CLIENTS), **fields}
    for name, expected in EXPECTED.items():
        if expected not in lists.get(name, ()):
            raise SystemExit(f"'{expected}' not found in '{name}': yt-dlp {__version__} changed, fix this script")

    api = {
        "options": sorted(lists["options"]),
        "youtube_clients": sorted(lists["youtube_clients"]),
        "fields": {name: sorted(names) for name, names in sorted(fields.items())},
    }
    OUTPUT.write_text(json.dumps(api, indent=2) + "\n", encoding="utf-8")
    print(__version__)


if __name__ == "__main__":
    main()
