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
    """Reads the "name:  description" lines, and the "* name  description" lists below some of them."""
    fields = {"video": set()}
    # The text before and after each field name of the first column
    _, *parts = re.split(r"^([a-z]\w*):\s", doc, flags=re.MULTILINE)
    for name, text in zip(parts[::2], parts[1::2]):
        fields["video"].add(name)
        # A field ends at the next line of the first column
        text = re.split(r"^\S", text, maxsplit=1, flags=re.MULTILINE)[0]
        bullets = re.findall(r'^( +)\* "?([a-z]\w*)', text, flags=re.MULTILINE)
        if bullets:
            # Deeper lists describe a field of a field
            indent = min(len(spaces) for spaces, _ in bullets)
            fields[name] = {bullet for spaces, bullet in bullets if len(spaces) == indent}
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
