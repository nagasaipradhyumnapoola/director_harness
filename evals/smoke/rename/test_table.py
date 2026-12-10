import unittest

from src import table


class TableTest(unittest.TestCase):
    def test_renamed(self):
        self.assertTrue(hasattr(table, "format_row"))
        self.assertFalse(hasattr(table, "fmt_row"))
        self.assertEqual(table.render([[1, 2]]), "1 | 2")


if __name__ == "__main__":
    unittest.main()
