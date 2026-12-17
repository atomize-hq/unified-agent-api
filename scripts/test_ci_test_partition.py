import unittest

from ci_test_partition import partition_filter


class TestPartitionFilter(unittest.TestCase):
    def setUp(self):
        matches = {"filter-match": {"status": "matches"}}
        self.assignments = [[["library", f"tests::case_{index}"]] for index in range(5)]
        self.inventory = {"rust-suites": {
            "library": {"testcases": {f"tests::case_{index}": matches for index in range(5)}},
            "library::integration": {"testcases": {"tests::case_0": matches}},
        }}

    def test_exact_binary_and_name_selection_with_complement(self):
        filters = [partition_filter(number, self.assignments, self.inventory)
                   for number in range(1, 6)]
        self.assertEqual(filters[0], "(binary_id(=library) & test(=tests::case_0))")
        self.assertEqual(partition_filter(6, self.assignments, self.inventory),
                         f"not ({' | '.join(filters)})")

    def test_missing_or_ignored_assignment_fails_even_in_another_cell(self):
        tests = self.inventory["rust-suites"]["library"]["testcases"]
        tests["tests::case_4"] = {"filter-match": {"status": "mismatch", "reason": "ignored"}}
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition_filter(1, self.assignments, self.inventory)
        del tests["tests::case_4"]
        with self.assertRaisesRegex(ValueError, "assigned test missing or not runnable"):
            partition_filter(6, self.assignments, self.inventory)

    def test_duplicate_assignments_fail_within_and_across_partitions(self):
        for number in (0, 1):
            with self.subTest(number=number):
                pair = self.assignments[0][0]
                self.assignments[number].append(pair)
                with self.assertRaisesRegex(ValueError, "test assigned twice"):
                    partition_filter(6, self.assignments, self.inventory)
                self.assignments[number].pop()

    def test_empty_explicit_partition_and_empty_complement_fail(self):
        del self.inventory["rust-suites"]["library::integration"]
        with self.assertRaisesRegex(ValueError, "partition 6 has no runnable tests"):
            partition_filter(6, self.assignments, self.inventory)
        self.assignments[0].clear()
        with self.assertRaisesRegex(ValueError, "partition 1 has no runnable tests"):
            partition_filter(1, self.assignments, self.inventory)
