import csv
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
TRACEABILITY = ROOT / "checklists" / "requirements-traceability.csv"


class TraceabilityTests(unittest.TestCase):
    def setUp(self):
        with TRACEABILITY.open(newline="") as source:
            self.rows = list(csv.DictReader(source))
        self.by_id = {row["id"]: row for row in self.rows}

    def test_original_requirement_security_and_story_ids_are_present(self):
        expected = {
            *(f"FR-{number:03}" for number in range(1, 29)),
            *(f"NFR-{number:03}" for number in range(1, 15)),
            *(f"SEC-T{number:02}" for number in range(1, 11)),
        }
        self.assertTrue(expected.issubset(self.by_id))

        stories = {
            story
            for row in self.rows
            for story in row["story_ids"].split(";")
            if story
        }
        self.assertTrue({f"US-{number:03}" for number in range(1, 24)}.issubset(stories))

        tests = {
            test
            for row in self.rows
            for test in row["test_ids"].split(";")
            if test
        }
        self.assertTrue({f"TC-{number:03}" for number in range(1, 25)}.issubset(tests))

    def test_source_priorities_are_kept_separate_from_implementation_scope(self):
        import_export = self.by_id["FR-014"]
        self.assertEqual(import_export["source_priority"], "MUST")
        self.assertEqual(import_export["implementation_scope"], "P1")
        self.assertEqual(import_export["status"], "deferred")

        self.assertEqual(self.by_id["FR-016"]["implementation_scope"], "P1")
        self.assertEqual(self.by_id["FR-021"]["implementation_scope"], "P2")
        self.assertEqual(self.by_id["FR-016"]["status"], "deferred")
        self.assertEqual(self.by_id["FR-021"]["status"], "deferred")


if __name__ == "__main__":
    unittest.main()
