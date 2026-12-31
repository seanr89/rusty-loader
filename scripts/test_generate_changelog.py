#!/usr/bin/env python3
"""Unit tests for scripts/generate_changelog.py."""

from __future__ import annotations

import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import generate_changelog as gc  # noqa: E402


class GenerateChangelogTests(unittest.TestCase):
    def test_semver_bumps_and_overrides(self) -> None:
        # 0.x breaking -> minor bump; 1.x breaking -> major bump
        self.assertEqual(
            gc.compute_next_version((0, 2, 0), None, {"Bug Fixes": ["- a"]}, 1),
            (0, 2, 1),
        )
        self.assertEqual(
            gc.compute_next_version((0, 2, 0), None, {"Features": ["- a"]}, 2),
            (0, 3, 0),
        )
        self.assertEqual(
            gc.compute_next_version((0, 2, 0), None, {"Breaking Changes": ["- a"]}, 3),
            (0, 3, 0),
        )
        self.assertEqual(
            gc.compute_next_version((1, 2, 3), None, {"Breaking Changes": ["- a"]}, 3),
            (2, 0, 0),
        )
        # Unreleased next-version directive promotes 0.2.0 -> 1.0.0
        self.assertEqual(
            gc.compute_next_version((0, 2, 0), "1.0.0", {"Features": ["- a"]}, 2),
            (1, 0, 0),
        )
        # Explicit override takes highest priority
        self.assertEqual(
            gc.compute_next_version(
                (0, 2, 0), "1.0.0", {"Features": ["- a"]}, 2, explicit_version="2.1.0"
            ),
            (2, 1, 0),
        )

    def test_unreleased_parsing_deduplication_and_noise_filtering(self) -> None:
        changelog = (
            "# Changelog\n\n"
            "## [Unreleased]\n\n"
            "<!-- next-version: 1.0.0 -->\n"
            "<!-- comment ignored -->\n"
            "Milestone 1.0 release summary.\n\n"
            "### Features\n"
            "- **gui**: Add History & Configurations screen (#22)\n"
            "- **scenario**: Add ordered API sequences (#15)\n\n"
            "## [0.2.0] - 2026-11-21\n"
        )
        target, summary, cats, span = gc.parse_unreleased_section(changelog)
        self.assertEqual(target, "1.0.0")
        self.assertEqual(summary, "Milestone 1.0 release summary.")
        self.assertIsNotNone(span)
        self.assertEqual(len(cats["Features"]), 2)

        raw_log = (
            "1111111aaaa\x1ffeat(gui): add History & Configurations (#22)\x1f\x1e"
            "2222222bbbb\x1fMerge pull request #23 from seanr89/feat/history\x1f\x1e"
            "3333333cccc\x1fchore(release): v0.2.0 [skip ci]\x1f\x1e"
            "4444444dddd\x1ffix(ci): unblock automated release checks (#21)\x1f\x1e"
        )
        commits = gc.parse_git_records(raw_log)
        self.assertEqual(len(commits), 3)  # chore(release) skipped
        commit_cats, bump = gc.parse_commits(commits)
        self.assertEqual(bump, 2)

        merged = gc.merge_and_deduplicate(cats, commit_cats)
        # #22 commit was deduplicated against curated Unreleased entry; #21 fix kept
        self.assertEqual(len(merged["Features"]), 2)
        self.assertEqual(len(merged["Bug Fixes"]), 1)
        self.assertIn("#21", merged["Bug Fixes"][0])
        self.assertIn("4444444", merged["Bug Fixes"][0])

    def test_cli_preview_and_apply_end_to_end(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            subprocess.run(["git", "init"], cwd=repo, check=True, capture_output=True)
            subprocess.run(
                ["git", "config", "user.email", "test@example.com"],
                cwd=repo,
                check=True,
            )
            subprocess.run(
                ["git", "config", "user.name", "Test User"],
                cwd=repo,
                check=True,
            )

            cargo_file = repo / "Cargo.toml"
            cargo_file.write_text(
                '[package]\nname = "rusty-loader"\nversion = "0.2.0"\n\n[dependencies]\nanyhow = "1.0"\n',
                encoding="utf-8",
            )
            changelog_file = repo / "CHANGELOG.md"
            changelog_file.write_text(
                "# Changelog\n\n"
                "## [Unreleased]\n\n"
                "<!-- next-version: 1.0.0 -->\n"
                "Major milestone release.\n\n"
                "### Features\n"
                "- **gui**: Add History & Configurations screen (#22)\n\n"
                "## [0.2.0] - 2026-11-21\n\n"
                "### Features\n"
                "- Initial release\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(
                ["git", "commit", "-m", "chore(release): v0.2.0 [skip ci]"],
                cwd=repo,
                check=True,
                capture_output=True,
            )
            subprocess.run(["git", "tag", "v0.2.0"], cwd=repo, check=True)

            (repo / "feature.txt").write_text("hello\n", encoding="utf-8")
            subprocess.run(["git", "add", "feature.txt"], cwd=repo, check=True)
            subprocess.run(
                ["git", "commit", "-m", "feat(gui): add History & Configurations (#22)"],
                cwd=repo,
                check=True,
                capture_output=True,
            )
            (repo / "fix.txt").write_text("fix\n", encoding="utf-8")
            subprocess.run(["git", "add", "fix.txt"], cwd=repo, check=True)
            subprocess.run(
                ["git", "commit", "-m", "fix(about): render changelog markdown properly (#21)"],
                cwd=repo,
                check=True,
                capture_output=True,
            )

            # Preview does not mutate files
            rc_preview = gc.main(["--preview", "--repo-root", str(repo), "--date", "2026-12-05"])
            self.assertEqual(rc_preview, 0)
            self.assertIn('version = "0.2.0"', cargo_file.read_text(encoding="utf-8"))

            notes_out = repo / "release_notes.md"
            gh_out = repo / "gh_output.txt"
            rc_apply = gc.main(
                [
                    "--apply",
                    "--repo-root",
                    str(repo),
                    "--date",
                    "2026-12-05",
                    "--release-notes-out",
                    str(notes_out),
                    "--github-output",
                    str(gh_out),
                ]
            )
            self.assertEqual(rc_apply, 0)

            updated_cargo = cargo_file.read_text(encoding="utf-8")
            self.assertIn('version = "1.0.0"', updated_cargo)
            self.assertIn('anyhow = "1.0"', updated_cargo)

            updated_changelog = changelog_file.read_text(encoding="utf-8")
            self.assertIn("## [Unreleased]", updated_changelog)
            self.assertNotIn("next-version: 1.0.0", updated_changelog)
            self.assertIn("## [1.0.0] - 2026-12-05", updated_changelog)
            self.assertIn("Major milestone release.", updated_changelog)
            self.assertIn("## [0.2.0] - 2026-11-21", updated_changelog)
            self.assertEqual(updated_changelog.count("#22"), 1)
            self.assertIn("#21", updated_changelog)

            gh_text = gh_out.read_text(encoding="utf-8")
            self.assertIn("should_release=true", gh_text)
            self.assertIn("next_version=1.0.0", gh_text)
            self.assertIn("tag=v1.0.0", gh_text)
            self.assertIn("## [1.0.0] - 2026-12-05", notes_out.read_text(encoding="utf-8"))

    def test_unreleased_template_has_no_leaked_comment_fragment(self) -> None:
        sample = gc.CHANGELOG_HEADER + gc.UNRELEASED_TEMPLATE + "## [1.9.0] - 2026-12-29\n"
        target, summary, cats, span = gc.parse_unreleased_section(sample)
        self.assertIsNone(target)
        self.assertEqual(summary, "")
        self.assertEqual(cats, {})
        self.assertIsNotNone(span)

    def test_explicit_bump_overrides_and_empty_manual_release(self) -> None:
        self.assertEqual(
            gc.compute_next_version((1, 2, 3), "1.5.0", {"Features": ["- a"]}, 2, explicit_bump="patch"),
            (1, 2, 4),
        )
        self.assertEqual(
            gc.compute_next_version((1, 2, 3), None, {"Bug Fixes": ["- a"]}, 1, explicit_bump="minor"),
            (1, 3, 0),
        )
        self.assertEqual(
            gc.compute_next_version((1, 2, 3), None, {}, 0, explicit_bump="major"),
            (2, 0, 0),
        )
        # explicit_version still takes precedence over explicit_bump
        self.assertEqual(
            gc.compute_next_version(
                (1, 2, 3), None, {}, 0, explicit_version="3.0.0", explicit_bump="patch"
            ),
            (3, 0, 0),
        )

        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            subprocess.run(["git", "init"], cwd=repo, check=True, capture_output=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.name", "Test User"], cwd=repo, check=True)
            (repo / "Cargo.toml").write_text(
                '[package]\nname = "rusty-loader"\nversion = "1.9.0"\n', encoding="utf-8"
            )
            (repo / "CHANGELOG.md").write_text(
                gc.CHANGELOG_HEADER + gc.UNRELEASED_TEMPLATE + "## [1.9.0] - 2026-12-29\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(
                ["git", "commit", "-m", "chore(release): v1.9.0 [skip ci]"],
                cwd=repo,
                check=True,
                capture_output=True,
            )
            subprocess.run(["git", "tag", "v1.9.0"], cwd=repo, check=True)

            gh_out = repo / "gh_output.txt"
            rc = gc.main(
                [
                    "--apply",
                    "--bump",
                    "minor",
                    "--repo-root",
                    str(repo),
                    "--date",
                    "2026-12-31",
                    "--github-output",
                    str(gh_out),
                ]
            )
            self.assertEqual(rc, 0)
            self.assertIn('version = "1.10.0"', (repo / "Cargo.toml").read_text(encoding="utf-8"))
            self.assertIn("tag=v1.10.0", gh_out.read_text(encoding="utf-8"))

    def test_extract_release_section_and_cli_flag(self) -> None:
        changelog = (
            gc.CHANGELOG_HEADER
            + gc.UNRELEASED_TEMPLATE
            + "## [1.9.0] - 2026-12-29\n\n"
            + "### Features\n- **branding**: Standardize display name (#44)\n\n"
            + "## [1.8.0] - 2026-12-29\n\n"
            + "### Features\n- **gui**: Grid cleanup (#41)\n"
        )
        extracted = gc.extract_release_section(changelog, "1.9.0")
        self.assertIsNotNone(extracted)
        assert extracted is not None
        self.assertIn("## [1.9.0] - 2026-12-29", extracted)
        self.assertIn("#44", extracted)
        self.assertNotIn("## [1.8.0]", extracted)
        self.assertIsNone(gc.extract_release_section(changelog, "9.9.9"))

        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            (repo / "CHANGELOG.md").write_text(changelog, encoding="utf-8")
            notes_out = repo / "notes.md"
            rc_ok = gc.main(
                [
                    "--extract-version",
                    "v1.9.0",
                    "--repo-root",
                    str(repo),
                    "--release-notes-out",
                    str(notes_out),
                ]
            )
            self.assertEqual(rc_ok, 0)
            self.assertEqual(notes_out.read_text(encoding="utf-8"), extracted)

            rc_missing = gc.main(["--extract-version", "9.9.9", "--repo-root", str(repo)])
            self.assertEqual(rc_missing, 1)

    def test_skip_ci_and_remote_tracking_merge_filtered(self) -> None:
        raw_log = (
            "aaaaaaa1111\x1fdocs: update readme [skip ci]\x1f\x1e"
            "bbbbbbb2222\x1fMerge remote-tracking branch 'origin/main' into feat/x\x1f\x1e"
            "ccccccc3333\x1ffeat(macos): add dmg packager\x1f\x1e"
        )
        commits = gc.parse_git_records(raw_log)
        self.assertEqual(len(commits), 2)  # [skip ci] filtered at record level
        cats, bump = gc.parse_commits(commits)
        self.assertEqual(bump, 2)
        self.assertNotIn("Maintenance", cats)
        self.assertEqual(len(cats["Features"]), 1)


if __name__ == "__main__":
    unittest.main()
