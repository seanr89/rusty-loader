#!/usr/bin/env python3
"""Shared changelog generator, Unreleased promoter, and SemVer calculator for rusty-loader."""

from __future__ import annotations

import argparse
import datetime
import json
import os
import pathlib
import re
import subprocess
import sys
from typing import Dict, List, Optional, Sequence, Set, Tuple

CANONICAL_CATEGORIES: List[str] = [
    "Highlights",
    "Breaking Changes",
    "Features",
    "Bug Fixes",
    "Performance",
    "Documentation",
    "Maintenance",
]

CATEGORY_ALIASES: Dict[str, str] = {
    "highlight": "Highlights",
    "highlights": "Highlights",
    "breaking": "Breaking Changes",
    "breaking change": "Breaking Changes",
    "breaking changes": "Breaking Changes",
    "feat": "Features",
    "feature": "Features",
    "features": "Features",
    "added": "Features",
    "fix": "Bug Fixes",
    "bug": "Bug Fixes",
    "bug fix": "Bug Fixes",
    "bug fixes": "Bug Fixes",
    "fixed": "Bug Fixes",
    "perf": "Performance",
    "performance": "Performance",
    "docs": "Documentation",
    "doc": "Documentation",
    "documentation": "Documentation",
    "chore": "Maintenance",
    "maintenance": "Maintenance",
    "changed": "Maintenance",
    "refactor": "Maintenance",
    "ci": "Maintenance",
    "test": "Maintenance",
    "tests": "Maintenance",
}

UNRELEASED_TEMPLATE = (
    "## [Unreleased]\n\n"
    "<!-- Add user-facing release notes for upcoming changes here. "
    "Optionally add an HTML comment line with next-version: X.Y.Z. -->\n\n"
)

CHANGELOG_HEADER = (
    "# Changelog\n\n"
    "All notable changes to `rusty-loader` are documented in this file.\n\n"
    "The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),\n"
    "and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).\n\n"
)

CONVENTIONAL_RE = re.compile(r"^([a-zA-Z]+)(?:\(([^)]+)\))?(!)?:\s*(.+)$")
SEMVER_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")
REF_RE = re.compile(r"(?<!\w)#(\d+)\b")
NEXT_VERSION_RE = re.compile(r"<!--\s*next-version:\s*v?(\d+\.\d+\.\d+)\s*-->", re.IGNORECASE)
HTML_COMMENT_RE = re.compile(r"<!--.*?-->", re.DOTALL)
UNRELEASED_HEADING_RE = re.compile(r"(?m)^##\s+\[?Unreleased\]?\s*$")
NEXT_H2_RE = re.compile(r"(?m)^##\s+")
CARGO_VERSION_RE = re.compile(r'(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"')


def parse_semver(raw: str) -> Tuple[int, int, int]:
    match = SEMVER_RE.match(raw.strip())
    if not match:
        raise ValueError(f"Invalid semantic version '{raw}'; expected MAJOR.MINOR.PATCH")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def format_semver(ver: Tuple[int, int, int]) -> str:
    return f"{ver[0]}.{ver[1]}.{ver[2]}"


def read_cargo_version(cargo_text: str) -> Tuple[int, int, int]:
    pkg_match = re.search(r"(?ms)^\[package\]\s*(.*?)(?=^\[|\Z)", cargo_text)
    if not pkg_match:
        raise ValueError("Could not locate [package] table in Cargo.toml")
    ver_match = CARGO_VERSION_RE.search(pkg_match.group(1))
    if not ver_match:
        raise ValueError("Could not locate semantic version in Cargo.toml [package]")
    return int(ver_match.group(1)), int(ver_match.group(2)), int(ver_match.group(3))


def bump_cargo_toml(cargo_text: str, next_version: str) -> str:
    pkg_match = re.search(r"(?ms)^\[package\]\s*(.*?)(?=^\[|\Z)", cargo_text)
    if not pkg_match:
        raise ValueError("Could not locate [package] table in Cargo.toml")
    pkg_body = pkg_match.group(1)
    updated_body, count = CARGO_VERSION_RE.subn(
        f'version = "{next_version}"', pkg_body, count=1
    )
    if count != 1:
        raise ValueError("Failed to replace version inside Cargo.toml [package]")
    return cargo_text[: pkg_match.start(1)] + updated_body + cargo_text[pkg_match.end(1) :]


def canonicalize_category(raw: str) -> str:
    key = raw.strip().lower()
    return CATEGORY_ALIASES.get(key, raw.strip())


def extract_refs(text: str) -> Set[str]:
    return {f"#{m.group(1)}" for m in REF_RE.finditer(text)}


def normalize_bullet_text(bullet: str) -> str:
    text = bullet.strip()
    if text.startswith(("- ", "* ")):
        text = text[2:].strip()
    text = re.sub(r"^\*\*[^*]+\*\*:\s*", "", text)
    text = re.sub(r"\s*\(`?[0-9a-fA-F]{7,40}`?\)\s*$", "", text)
    text = re.sub(r"\s*\(#\d+(?:\s*,\s*#\d+)*\)\s*$", "", text)
    text = re.sub(r"[^a-z0-9]+", " ", text.lower()).strip()
    return text


def parse_unreleased_section(
    changelog_text: str,
) -> Tuple[Optional[str], str, Dict[str, List[str]], Optional[Tuple[int, int]]]:
    match = UNRELEASED_HEADING_RE.search(changelog_text)
    if not match:
        return None, "", {}, None

    body_start = match.end()
    next_h2 = NEXT_H2_RE.search(changelog_text, pos=body_start)
    section_end = next_h2.start() if next_h2 else len(changelog_text)
    raw_body = changelog_text[body_start:section_end]

    hint_match = NEXT_VERSION_RE.search(raw_body)
    target_version = hint_match.group(1) if hint_match else None

    cleaned_body = HTML_COMMENT_RE.sub("", raw_body)
    summary_lines: List[str] = []
    categories: Dict[str, List[str]] = {}
    current_cat: Optional[str] = None

    for line in cleaned_body.splitlines():
        stripped = line.strip()
        if stripped.startswith("### "):
            current_cat = canonicalize_category(stripped[4:])
            categories.setdefault(current_cat, [])
        elif current_cat is None:
            if stripped.startswith(("- ", "* ")):
                current_cat = "Highlights"
                categories.setdefault(current_cat, []).append(f"- {stripped[2:].strip()}")
            elif stripped:
                summary_lines.append(stripped)
            elif summary_lines and summary_lines[-1] != "":
                summary_lines.append("")
        else:
            if stripped.startswith(("- ", "* ")):
                categories[current_cat].append(f"- {stripped[2:].strip()}")

    summary = "\n".join(summary_lines).strip()
    non_empty_cats = {k: v for k, v in categories.items() if v}
    return target_version, summary, non_empty_cats, (match.start(), section_end)


def format_commit_description(desc: str) -> str:
    cleaned = desc.strip()
    if not cleaned:
        return cleaned
    if cleaned[0].isalpha() and cleaned[0].islower():
        return cleaned[0].upper() + cleaned[1:]
    return cleaned


def parse_git_records(raw_log: str) -> List[Tuple[str, str, str]]:
    commits: List[Tuple[str, str, str]] = []
    for record in raw_log.split("\x1e"):
        record = record.strip()
        if not record:
            continue
        parts = record.split("\x1f")
        if len(parts) < 2:
            continue
        sha = parts[0].strip()
        subject = parts[1].strip()
        body = parts[2].strip() if len(parts) > 2 else ""
        if subject.startswith("chore(release):") or "[skip ci]" in subject:
            continue
        commits.append((sha, subject, body))
    return commits


def fetch_gh_pr_metadata(pr_numbers: Sequence[str]) -> Dict[str, str]:
    """Best-effort PR title lookup via `gh` when running with network + auth."""
    titles: Dict[str, str] = {}
    for pr in pr_numbers[:20]:
        num = pr.lstrip("#")
        try:
            proc = subprocess.run(
                ["gh", "pr", "view", num, "--json", "title"],
                capture_output=True,
                text=True,
                timeout=4,
                check=False,
            )
            if proc.returncode == 0 and proc.stdout.strip():
                data = json.loads(proc.stdout)
                title = str(data.get("title", "")).strip()
                if title:
                    titles[f"#{num}"] = title
        except (OSError, subprocess.SubprocessError, ValueError):
            break
    return titles


def parse_commits(
    commits: Sequence[Tuple[str, str, str]],
    enrich_gh: bool = False,
) -> Tuple[Dict[str, List[str]], int]:
    categories: Dict[str, List[str]] = {cat: [] for cat in CANONICAL_CATEGORIES}
    bump_level = 0  # 0 = none, 1 = patch, 2 = minor, 3 = major

    pr_refs: List[str] = []
    if enrich_gh:
        for _, subject, _ in commits:
            pr_refs.extend(sorted(extract_refs(subject)))
    pr_titles = fetch_gh_pr_metadata(pr_refs) if (enrich_gh and pr_refs) else {}

    for sha, subject, body in commits:
        short_sha = sha[:7]
        if (
            subject.startswith("Merge pull request")
            or subject.startswith("Merge branch ")
            or subject.startswith("Merge remote-tracking branch")
        ):
            continue

        bump_level = max(bump_level, 1)
        m = CONVENTIONAL_RE.match(subject)
        is_breaking = "BREAKING CHANGE:" in body or "BREAKING-CHANGE:" in body

        if m:
            ctype, scope, bang, desc = m.groups()
            ctype_lower = ctype.lower()
            if bang == "!":
                is_breaking = True
            formatted_desc = format_commit_description(desc)
            if not extract_refs(formatted_desc):
                body_refs = sorted(extract_refs(body))
                if body_refs:
                    formatted_desc = f"{formatted_desc} ({', '.join(body_refs)})"
            prefix = f"**{scope.strip()}**: " if scope and scope.strip() else ""
            entry = f"- {prefix}{formatted_desc} (`{short_sha}`)"

            if is_breaking:
                bump_level = max(bump_level, 3)
                categories["Breaking Changes"].append(entry)
            elif ctype_lower == "feat":
                bump_level = max(bump_level, 2)
                categories["Features"].append(entry)
            elif ctype_lower == "fix":
                bump_level = max(bump_level, 1)
                categories["Bug Fixes"].append(entry)
            elif ctype_lower == "perf":
                bump_level = max(bump_level, 1)
                categories["Performance"].append(entry)
            elif ctype_lower == "docs":
                categories["Documentation"].append(entry)
            else:
                categories["Maintenance"].append(entry)
        else:
            formatted = format_commit_description(subject)
            if not extract_refs(formatted):
                for ref in sorted(extract_refs(body)):
                    if ref in pr_titles and formatted.lower().startswith("merge"):
                        formatted = pr_titles[ref]
                        break
            entry = f"- {formatted} (`{short_sha}`)"
            if is_breaking:
                bump_level = max(bump_level, 3)
                categories["Breaking Changes"].append(entry)
            else:
                categories["Maintenance"].append(entry)

    return {k: v for k, v in categories.items() if v}, bump_level


def merge_and_deduplicate(
    unreleased_categories: Dict[str, List[str]],
    commit_categories: Dict[str, List[str]],
) -> Dict[str, List[str]]:
    merged: Dict[str, List[str]] = {}
    seen_refs: Set[str] = set()
    seen_norm: Set[str] = set()

    all_keys = list(CANONICAL_CATEGORIES)
    for k in list(unreleased_categories.keys()) + list(commit_categories.keys()):
        if k not in all_keys:
            all_keys.append(k)

    for cat in all_keys:
        curated = unreleased_categories.get(cat, [])
        if curated:
            out = merged.setdefault(cat, [])
            for bullet in curated:
                norm = normalize_bullet_text(bullet)
                refs = extract_refs(bullet)
                if norm and norm in seen_norm:
                    continue
                out.append(bullet)
                if norm:
                    seen_norm.add(norm)
                seen_refs.update(refs)

    for cat in all_keys:
        raw_bullets = commit_categories.get(cat, [])
        if not raw_bullets:
            continue
        for bullet in raw_bullets:
            refs = extract_refs(bullet)
            norm = normalize_bullet_text(bullet)
            if refs and refs.intersection(seen_refs):
                continue
            if norm and norm in seen_norm:
                continue
            merged.setdefault(cat, []).append(bullet)
            if norm:
                seen_norm.add(norm)
            seen_refs.update(refs)

    return {k: v for k, v in merged.items() if v}


def extract_release_section(changelog_text: str, version: str) -> Optional[str]:
    clean_ver = version.strip().lstrip("v")
    escaped = re.escape(clean_ver)
    heading_re = re.compile(rf"(?m)^##\s+\[?v?{escaped}\]?(?:\s|\(|$)")
    match = heading_re.search(changelog_text)
    if not match:
        return None
    next_h2 = NEXT_H2_RE.search(changelog_text, pos=match.end())
    section_end = next_h2.start() if next_h2 else len(changelog_text)
    return changelog_text[match.start() : section_end].strip() + "\n"


def compute_next_version(
    current_ver: Tuple[int, int, int],
    unreleased_target: Optional[str],
    merged_categories: Dict[str, List[str]],
    commit_bump_level: int,
    explicit_version: Optional[str] = None,
    explicit_bump: Optional[str] = None,
) -> Tuple[int, int, int]:
    if explicit_version:
        return parse_semver(explicit_version)

    if explicit_bump and explicit_bump != "auto":
        major, minor, patch = current_ver
        if explicit_bump == "major":
            return (major + 1, 0, 0)
        if explicit_bump == "minor":
            return (major, minor + 1, 0)
        if explicit_bump == "patch":
            return (major, minor, patch + 1)
        raise ValueError(
            f"Invalid bump level '{explicit_bump}'; expected auto, patch, minor, or major"
        )

    if unreleased_target:
        target_tuple = parse_semver(unreleased_target)
        if target_tuple > current_ver:
            return target_tuple

    bump_level = commit_bump_level
    if merged_categories.get("Breaking Changes"):
        bump_level = max(bump_level, 3)
    elif merged_categories.get("Features") or merged_categories.get("Highlights"):
        bump_level = max(bump_level, 2)
    elif any(merged_categories.values()):
        bump_level = max(bump_level, 1)

    major, minor, patch = current_ver
    if bump_level >= 3:
        if major == 0:
            return (0, minor + 1, 0)
        return (major + 1, 0, 0)
    if bump_level == 2:
        return (major, minor + 1, 0)
    return (major, minor, patch + 1)


def generate_summary(categories: Dict[str, List[str]]) -> str:
    parts: List[str] = []
    feat_count = len(categories.get("Features", [])) + len(categories.get("Highlights", []))
    fix_count = len(categories.get("Bug Fixes", []))
    break_count = len(categories.get("Breaking Changes", []))
    perf_count = len(categories.get("Performance", []))

    if break_count:
        parts.append(f"{break_count} breaking change{'s' if break_count != 1 else ''}")
    if feat_count:
        parts.append(f"{feat_count} feature update{'s' if feat_count != 1 else ''}")
    if fix_count:
        parts.append(f"{fix_count} bug fix{'es' if fix_count != 1 else ''}")
    if perf_count:
        parts.append(f"{perf_count} performance improvement{'s' if perf_count != 1 else ''}")

    if not parts:
        total = sum(len(v) for v in categories.values())
        return f"Maintenance and documentation updates ({total} change{'s' if total != 1 else ''})."
    return "Release highlights: " + ", ".join(parts) + "."


def render_release_section(
    version: str,
    date_str: str,
    summary: str,
    categories: Dict[str, List[str]],
) -> str:
    lines: List[str] = [f"## [{version}] - {date_str}", ""]
    effective_summary = summary.strip() if summary.strip() else generate_summary(categories)
    if effective_summary:
        lines.append(effective_summary)
        lines.append("")

    ordered = [cat for cat in CANONICAL_CATEGORIES if categories.get(cat)]
    for cat in categories:
        if cat not in ordered and categories[cat]:
            ordered.append(cat)

    for cat in ordered:
        lines.append(f"### {cat}")
        lines.extend(categories[cat])
        lines.append("")

    return "\n".join(lines).rstrip() + "\n\n"


def update_changelog_text(existing_text: str, new_section: str) -> str:
    if not existing_text.strip():
        return CHANGELOG_HEADER + UNRELEASED_TEMPLATE + new_section

    unreleased_match = UNRELEASED_HEADING_RE.search(existing_text)
    if unreleased_match:
        header_part = existing_text[: unreleased_match.start()]
        next_h2 = NEXT_H2_RE.search(existing_text, pos=unreleased_match.end())
        rest_part = existing_text[next_h2.start() :] if next_h2 else ""
        if header_part and not header_part.endswith("\n\n"):
            header_part = header_part.rstrip() + "\n\n"
        return f"{header_part}{UNRELEASED_TEMPLATE}{new_section}{rest_part}"

    first_h2 = NEXT_H2_RE.search(existing_text)
    if first_h2:
        header_part = existing_text[: first_h2.start()].rstrip() + "\n\n"
        rest_part = existing_text[first_h2.start() :]
        return f"{header_part}{UNRELEASED_TEMPLATE}{new_section}{rest_part}"

    return existing_text.rstrip() + "\n\n" + UNRELEASED_TEMPLATE + new_section


def run_git(repo_root: pathlib.Path, *args: str) -> str:
    return subprocess.check_output(
        ["git", *args],
        cwd=str(repo_root),
        text=True,
    ).strip()


def write_github_output(output_path: Optional[str], values: Dict[str, str]) -> None:
    if not output_path:
        return
    with open(output_path, "a", encoding="utf-8") as fh:
        for key, val in values.items():
            fh.write(f"{key}={val}\n")


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate enriched Keep a Changelog entries and compute SemVer bumps."
    )
    parser.add_argument(
        "--preview",
        action="store_true",
        help="Preview next version and release notes without modifying repository files (default).",
    )
    parser.add_argument(
        "--apply",
        action="store_true",
        help="Promote Unreleased notes into CHANGELOG.md and bump Cargo.toml.",
    )
    parser.add_argument(
        "--no-bump-cargo",
        action="store_true",
        help="With --apply, update CHANGELOG.md without modifying Cargo.toml.",
    )
    parser.add_argument(
        "--version",
        dest="explicit_version",
        default=None,
        help="Explicit release SemVer version (e.g., 1.0.0).",
    )
    parser.add_argument(
        "--bump",
        choices=["auto", "patch", "minor", "major"],
        default="auto",
        help="SemVer bump level override (defaults to auto-detection from commits and notes).",
    )
    parser.add_argument(
        "--extract-version",
        default=None,
        help="Extract a single version section from CHANGELOG.md and exit.",
    )
    parser.add_argument(
        "--since",
        default=None,
        help="Git ref/tag start boundary (defaults to latest v*.*.* tag).",
    )
    parser.add_argument(
        "--date",
        default=None,
        help="Release date YYYY-MM-DD (defaults to today UTC/local date).",
    )
    parser.add_argument(
        "--enrich-gh",
        action="store_true",
        help="Best-effort enrichment using GitHub CLI PR metadata when available.",
    )
    parser.add_argument(
        "--release-notes-out",
        default=None,
        help="Optional path to write the standalone release notes markdown.",
    )
    parser.add_argument(
        "--github-output",
        default=os.environ.get("GITHUB_OUTPUT"),
        help="Optional GitHub Actions output file path.",
    )
    parser.add_argument(
        "--repo-root",
        default=".",
        help="Repository root directory (defaults to current working directory).",
    )

    args = parser.parse_args(argv)
    repo_root = pathlib.Path(args.repo_root).resolve()

    changelog_path = repo_root / "CHANGELOG.md"
    existing_changelog = (
        changelog_path.read_text(encoding="utf-8") if changelog_path.exists() else ""
    )

    if args.extract_version:
        section = extract_release_section(existing_changelog, args.extract_version)
        if section is None:
            print(
                f"Error: Version '{args.extract_version}' not found in {changelog_path}",
                file=sys.stderr,
            )
            return 1
        if args.release_notes_out:
            pathlib.Path(args.release_notes_out).write_text(section, encoding="utf-8")
        print(section, end="")
        return 0

    cargo_path = repo_root / "Cargo.toml"
    if not cargo_path.exists():
        print(f"Error: Cargo.toml not found at {cargo_path}", file=sys.stderr)
        return 1

    cargo_text = cargo_path.read_text(encoding="utf-8")
    current_ver = read_cargo_version(cargo_text)
    current_version_str = format_semver(current_ver)

    unreleased_target, unreleased_summary, unreleased_cats, _ = parse_unreleased_section(
        existing_changelog
    )

    if args.since:
        latest_tag = args.since
    else:
        tags_raw = run_git(
            repo_root, "tag", "--list", "v[0-9]*.[0-9]*.[0-9]*", "--sort=-v:refname"
        )
        latest_tag = tags_raw.splitlines()[0].strip() if tags_raw else ""

    rev_range = f"{latest_tag}..HEAD" if latest_tag else "HEAD"
    raw_log = run_git(repo_root, "log", rev_range, "--pretty=format:%H%x1f%s%x1f%b%x1e")
    commits = parse_git_records(raw_log)
    commit_cats, commit_bump_level = parse_commits(commits, enrich_gh=args.enrich_gh)

    merged_cats = merge_and_deduplicate(unreleased_cats, commit_cats)

    has_manual_override = bool(args.explicit_version) or (args.bump != "auto")
    if not commits and not merged_cats and not unreleased_summary and not has_manual_override:
        print("No releasable commits or Unreleased notes since last tag.")
        write_github_output(args.github_output, {"should_release": "false"})
        return 0

    next_ver_tuple = compute_next_version(
        current_ver=current_ver,
        unreleased_target=unreleased_target,
        merged_categories=merged_cats,
        commit_bump_level=commit_bump_level,
        explicit_version=args.explicit_version,
        explicit_bump=args.bump,
    )
    next_version = format_semver(next_ver_tuple)
    date_str = args.date or datetime.date.today().isoformat()

    new_section = render_release_section(
        version=next_version,
        date_str=date_str,
        summary=unreleased_summary,
        categories=merged_cats,
    )

    if args.apply:
        if not args.no_bump_cargo:
            updated_cargo = bump_cargo_toml(cargo_text, next_version)
            cargo_path.write_text(updated_cargo, encoding="utf-8")
        updated_changelog = update_changelog_text(existing_changelog, new_section)
        changelog_path.write_text(updated_changelog, encoding="utf-8")
        if args.release_notes_out:
            pathlib.Path(args.release_notes_out).write_text(
                new_section.strip() + "\n", encoding="utf-8"
            )
        write_github_output(
            args.github_output,
            {
                "should_release": "true",
                "previous_version": current_version_str,
                "next_version": next_version,
                "tag": f"v{next_version}",
            },
        )
        print(f"Applied release {current_version_str} -> {next_version} ({date_str})")
    else:
        since_label = latest_tag or "root"
        print(f"Preview release: {current_version_str} -> {next_version} (since {since_label})\n")
        print(new_section.rstrip())

    return 0


if __name__ == "__main__":
    sys.exit(main())
