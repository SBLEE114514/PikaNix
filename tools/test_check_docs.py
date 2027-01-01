"""Negative cases for the checks run before publishing the repository docs."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_docs


class DocumentationChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        (self.root / "docs/reference").mkdir(parents=True)
        self.enterContext(patch.object(check_docs, "ROOT", self.root))

    def test_broken_links_and_fragments_report_the_source_line(self):
        page = self.root / "docs/reference/nested.md"
        (self.root / "README.md").write_text(
            '# Hello\n`<a id="missing">`\n```md\n## missing\n```\n', encoding="utf-8"
        )
        for link in (
            "[typo](../../missing.md)",
            "[typo]( ../../missing.md )",
            "[typo](../../README.md#missing)",
            "[typo](#missing)",
            "[ref]: ../../missing.md",
            "[ref]: ../../README.md#missing",
            "<a href='../../README.md#missing'>typo</a>",
        ):
            with self.subTest(link=link):
                page.write_text("# Header\n" + link, encoding="utf-8")
                with self.assertRaisesRegex(SystemExit, "nested.md:2 broken local link"):
                    check_docs.check_links()

    def test_local_anchors_and_code_examples(self):
        (self.root / "README.md").write_text(
            "# 快速 上手\n[go](#快速-上手)\n<a id='demo'></a>\n[ref]: #demo\n"
            "`[example](missing.md)`\n```md\n[example](missing.md)\n```\n",
            encoding="utf-8",
        )
        check_docs.check_links()

    def test_count_every_registry_row_and_compare_pins_and_scopes(self):
        page = self.root / "docs/reference/capabilities.md"
        header = "| 能力与版本 | 任务范围 | 效果 |\n| --- | --- | --- |\n"
        row = "| `some.check@1` | `some:check` | reads |\n"
        admin = "\n| 入口 | 作用 |\n| --- | --- |\n| admin | test |\n"
        registry = [("some.check@1", "some:check")]
        page.write_text(header + row + admin, encoding="utf-8")
        check_docs.check_capabilities(registry)
        page.write_text(header.replace("---", "...") + row, encoding="utf-8")
        with self.assertRaisesRegex(SystemExit, "capabilities.md"):
            check_docs.check_capabilities(registry)
        for rows in (
            "",
            row * 2,
            row + "| extra@1 | extra:check | reads |\n",
            row + "|`extra@1`|`extra:check`|reads|\n",
            row.replace("@1", "@2"),
            row.replace("some:check", "other:scope"),
            row.replace("`some.check@1`", "some.check@1"),
            "\n```md\n" + row + "```\n",
        ):
            with self.subTest(rows=rows):
                page.write_text(header + rows + admin, encoding="utf-8")
                with self.assertRaisesRegex(SystemExit, "capabilities.md"):
                    check_docs.check_capabilities(registry)


if __name__ == "__main__":
    unittest.main()
