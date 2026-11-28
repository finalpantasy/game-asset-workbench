import tempfile
import unittest
from pathlib import Path
from xml.etree import ElementTree

from profile import profile, write_profile


class ProfileTests(unittest.TestCase):
    def test_distance_follows_each_segment(self):
        self.assertEqual(profile([(0, 0, 0), (3, 4, 0), (3, 4, 2)]), [0, 5, 7])

    def test_rejects_duplicate_points(self):
        with self.assertRaises(ValueError):
            profile([(0, 0, 0)] * 2)

    def test_output_and_input_protection(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, output = (Path(tmp) / name for name in ("line.csv", "line.svg"))
            source.write_text("x,y,z\n0,0,0\n0,3,4\n", encoding="utf-8")
            write_profile(source, output)
            image = ElementTree.parse(output)
            self.assertEqual(len(image.findall(".//{*}polyline")), 2)
            self.assertIn("16.4 ft", output.read_text())
            with self.assertRaises(FileExistsError):
                write_profile(source, output)
