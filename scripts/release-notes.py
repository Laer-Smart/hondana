#!/usr/bin/env python3
"""Write the notes for a release: what changed, then a download table.

  scripts/release-notes.py <version> <dist folder> <owner/repo>

Changes come from commit subjects since the previous release. "Area: what changed" is listed
under Area; other subjects under "Changes". Areas about the project itself are left out.
"""
import pathlib
import subprocess
import sys

HIDDEN = {"ci", "claude.md", "docs", "test", "tests", "release"}
ICONS = "https://cdn.jsdelivr.net/gh/devicons/devicon/icons/%s/%s-original.svg"
# (file name ending, system, icon, processor)
DOWNLOADS = [
    ("linux-x86_64.tar.gz", "Linux", "linux", "x86_64"),
    ("linux-arm64.tar.gz", "Linux", "linux", "arm64"),
    ("macos-arm64.tar.gz", "macOS", "apple", "Apple silicon"),
    ("macos-x86_64.tar.gz", "macOS", "apple", "Intel"),
    ("windows-x86_64.zip", "Windows", "windows8", "x86_64"),
]


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout.strip()


def changes():
    tags = git("tag", "--merged", "HEAD", "--sort=-creatordate", "--list", "v*").split()
    span = ["%s..HEAD" % tags[0]] if tags else ["HEAD"]
    areas = {}
    for subject in git("log", "--no-merges", "--reverse", "--format=%s", *span).splitlines():
        area, colon, rest = subject.partition(": ")
        if not colon or len(area) > 30:
            area, rest = "Changes", subject
        if area.lower() not in HIDDEN:
            areas.setdefault(area, []).append(rest[:1].upper() + rest[1:])
    return areas


def notes(version, dist, repo, areas):
    out = ["## Release v%s" % version, ""]
    for area, lines in areas.items():
        out += ["### %s" % area, ""] + ["* %s" % line for line in lines] + [""]
    if not areas:
        out += ["Maintenance release.", ""]

    base = "https://github.com/%s/releases/download/v%s/" % (repo, version)
    files = {p.name for p in dist.iterdir()}
    out += ["### Downloads", "", "| System | Processor | Download |", "|:---:|:---:|:---|"]
    for ending, system, icon, processor in DOWNLOADS:
        name = "hondana-%s-%s" % (version, ending)
        if name in files:
            image = '<img src="%s" width="40" alt="%s"/>' % (ICONS % (icon, icon), system)
            out.append("| %s | %s | [%s](%s%s) |" % (image, processor, name, base, name))
    out += [
        "| Docker | amd64, arm64 | `docker pull ghcr.io/%s:%s` |" % (repo.lower(), version),
        "",
        "- hondana is a server you use from a web browser, including on a phone.",
        "- The binaries are not signed. On macOS run `xattr -d com.apple.quarantine hondana` once; Windows may warn the first time.",
        "- Checksums: [Checksums.sha256](%sChecksums.sha256)" % base,
    ]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    version, dist, repo = sys.argv[1:]
    print(notes(version, pathlib.Path(dist), repo, changes()), end="")
